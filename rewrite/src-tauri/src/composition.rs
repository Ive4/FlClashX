use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};

use async_trait::async_trait;
use flclash_config_data::{
    ImportOptions, ProfileCodec, ProfileStore, RefreshOutcome, RuleProviderFileRequest,
};
use flclash_contracts::{
    config::{
        ApplicationRoute, ApplicationRules, ApplyReceipt, ConfigFormat, ConfigSource,
        ConnectionShortcutStatus, ImportItem, ProfileInputs, ApplyEffect,
    },
    model::{AppError, CredentialRef, ErrorCode, FileGrant, ProfileId, ProfileRevision, RequestId},
    ports::{CorePort, TakeoverRequirements},
    records::{FeedCompleteness, RecordFeed, RecordRange, RecordsPage},
    runtime::{AppEvent, AppSnapshot, Capabilities, CoreReply, CoreStatus, IntentDisposition, RuntimeDetail, RuntimePhase, TakeoverStatus},
    wire::{
        BackupAction, BackupReply, NativeAction, NativeReply, ProfileAction, ProfileQuery,
        ProfileReadReply, ProfileWriteReply, ReadReply, ReadRequest, RecordAction, RecordQuery,
        RecordReadReply, RecordWriteReply, RuntimeAction, RuntimeWriteReply, ScriptPreviewContent,
        SettingsAction, SettingsWriteReply, WriteAction, WriteReply, WriteRequest,
    },
};
use flclash_core_adapter::{
    RustCoreClient,
    nodes::CoreNodes,
    records::{CoreRecords, RecordSnapshot},
};
use flclash_desktop_host::{
    AppliedProfileSource, AttachmentCredential, BackgroundHost, BootConfig, DesktopHost,
    HostIntent, HostStateEvent, LeaseIdentity, LiveCore, ProcessTiming, ProfileApply,
};
use tokio::sync::{Semaphore, broadcast, watch};

use crate::{
    AppCommandService,
    diagnostics::{Diagnostic, Diagnostics, LOG_ID_PREFIX, RecordOperation},
    legacy_restore::LegacyRestores,
    profile_io::{NativeProfileIo, ProfileDialogs, SystemProfileDialogs},
    sidecar::{LeaseRpc, Sidecar, require_authored_sources},
    subscription_proxy::{SubscriptionProxy, local_proxy_endpoint},
    subscription_scheduler::SubscriptionScheduler,
};

const MAX_PROFILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CAPTURES_PER_FEED: usize = 4;
const REPLAY_LIMIT: usize = 512;

#[derive(Clone)]
pub struct DesktopService(Arc<Service>);

pub type CompleteConnectionShortcut = Box<dyn FnOnce(bool) + Send>;

pub trait ConnectionShortcut: Send + Sync + 'static {
    fn prepare(
        &self,
        viewer: Option<AttachmentCredential>,
        accelerator: Option<&str>,
    ) -> Result<CompleteConnectionShortcut, AppError>;

    fn status(&self) -> ConnectionShortcutStatus;
}

struct Service {
    host: DesktopHost,
    core: Arc<Sidecar>,
    captures: Mutex<VecDeque<Capture>>,
    diagnostics: Diagnostics,
    log_export: Mutex<()>,
    writes: Mutex<VecDeque<WriteEntry>>,
    probes: Semaphore,
    script_previews: Arc<Semaphore>,
    profiles: Option<Arc<ProfileStore>>,
    scheduler: Option<SubscriptionScheduler>,
    profile_io: Arc<NativeProfileIo>,
    _subscription_proxy: Option<Arc<SubscriptionProxy>>,
    dialogs: Arc<dyn ProfileDialogs>,
    profile_writes: Arc<tokio::sync::Mutex<()>>,
    connection_shortcut: OnceLock<Weak<dyn ConnectionShortcut>>,
    settings_write: Arc<tokio::sync::Mutex<()>>,
    restores: Arc<LegacyRestores>,
    _home_lock: File,
}

struct StoredProfiles(Arc<ProfileStore>);

enum ScriptSource {
    File(FileGrant),
    Saved(ProfileRevision),
}

#[async_trait]
impl AppliedProfileSource for StoredProfiles {
    async fn applied_inputs(&self) -> Result<Option<ProfileInputs>, AppError> {
        let store = self.0.clone();
        blocking(move || store.applied_inputs(Default::default(), profile_rules())).await
    }

    async fn saved_tun(&self) -> Result<Option<bool>, AppError> {
        let store = self.0.clone();
        blocking(move || store.settings().map(|settings| settings.network.tun)).await
    }
}

struct Capture {
    lease: LeaseIdentity,
    snapshot: RecordSnapshot,
}

type WriteResult = Result<WriteReply, AppError>;

struct WriteEntry {
    id: RequestId,
    replay: WriteReplay,
}

enum WriteReplay {
    Profile(Arc<tokio::sync::Mutex<()>>),
    Action {
        action: WriteAction,
        result: watch::Receiver<Option<WriteResult>>,
    },
}

fn reserve_write(writes: &mut VecDeque<WriteEntry>) -> Result<(), AppError> {
    if writes.len() >= REPLAY_LIMIT {
        let finished = writes
            .iter()
            .position(|entry| match &entry.replay {
                WriteReplay::Profile(guard) => Arc::strong_count(guard) == 1,
                WriteReplay::Action { result, .. } => result.borrow().is_some(),
            })
            .ok_or_else(|| AppError::from(flclash_core_adapter::RpcError::Transport))?;
        writes.remove(finished);
    }
    Ok(())
}

pub struct LockedHome {
    path: PathBuf,
    lock: File,
}

pub enum HomeAdmission {
    Owned(LockedHome),
    Busy(PathBuf),
}

impl LockedHome {
    pub fn acquire(home: &Path) -> io::Result<HomeAdmission> {
        fs::create_dir_all(home)?;
        let home = home.canonicalize()?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(home.join("host.lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(HomeAdmission::Owned(Self { path: home, lock })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(HomeAdmission::Busy(home)),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl DesktopService {
    pub fn open(executable: PathBuf, home: PathBuf, safe_mode: bool) -> io::Result<Self> {
        Self::open_with_dialogs(executable, home, safe_mode, Arc::new(SystemProfileDialogs))
    }

    pub fn open_with_dialogs(
        executable: PathBuf,
        home: PathBuf,
        safe_mode: bool,
        dialogs: Arc<dyn ProfileDialogs>,
    ) -> io::Result<Self> {
        match LockedHome::acquire(&home)? {
            HomeAdmission::Owned(owner) => {
                Self::open_owned_with_dialogs(
                    executable, owner, safe_mode, dialogs,
                    #[cfg(windows)]
                    None,
                    #[cfg(windows)]
                    false,
                )
            }
            HomeAdmission::Busy(_) => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    pub fn open_owned(executable: PathBuf, owner: LockedHome, safe_mode: bool) -> io::Result<Self> {
        Self::open_owned_with_dialogs(
            executable, owner, safe_mode, Arc::new(SystemProfileDialogs),
            #[cfg(windows)]
            None,
            #[cfg(windows)]
            false,
        )
    }

    pub async fn open_native(executable: PathBuf, owner: LockedHome, safe_mode: bool) -> io::Result<Self> {
        #[cfg(windows)]
        let windows_proxy = if safe_mode {
            None
        } else {
            match crate::sidecar::WindowsProxy::open_for_current_user().await {
                Ok(proxy) => Some(proxy),
                Err(error) => {
                    eprintln!("Cannot recover Windows system proxy: {:?}", error.code);
                    None
                }
            }
        };
        #[cfg(windows)]
        let windows_tun = windows_proxy.is_some()
            && flclash_platform_windows::WindowsHelper.check_tun_package(&executable).await.is_ok();
        Self::open_owned_with_dialogs(
            executable, owner, safe_mode, Arc::new(SystemProfileDialogs),
            #[cfg(windows)]
            windows_proxy,
            #[cfg(windows)]
            windows_tun,
        )
    }

    fn open_owned_with_dialogs(
        executable: PathBuf,
        owner: LockedHome,
        safe_mode: bool,
        dialogs: Arc<dyn ProfileDialogs>,
        #[cfg(windows)] windows_proxy: Option<crate::sidecar::WindowsProxy>,
        #[cfg(windows)] windows_tun: bool,
    ) -> io::Result<Self> {
        let LockedHome {
            path: home,
            lock: home_lock,
        } = owner;
        let profile_io = Arc::new(NativeProfileIo::default());
        let profiles = if safe_mode {
            None
        } else {
            Some(Arc::new(
                ProfileStore::open(
                    &home.join("profiles.sqlite3"),
                    profile_io.clone(),
                    profile_codec(),
                )
                .map_err(|_| io::Error::other("Cannot open profile database"))?,
            ))
        };
        if let Some(store) = &profiles {
            profile_io.attach_settings(store);
        }
        let profile_state = profiles
            .as_ref()
            .map(|store| store.profile_boot_state())
            .transpose()
            .map_err(|_| io::Error::other("Cannot load profile revisions"))?;
        let has_applied = profile_state
            .as_ref()
            .is_some_and(|(_, applied)| applied.is_some());
        let primary = profile_inputs(&home, safe_mode || has_applied)?;
        let source = profiles
            .clone()
            .map(|store| Arc::new(StoredProfiles(store)) as Arc<dyn AppliedProfileSource>);
        let runtime_home = home.join("core");
        fs::create_dir_all(&runtime_home)?;
        let core = Arc::new(Sidecar::new(
            executable, runtime_home, profiles.clone(),
            #[cfg(windows)]
            windows_proxy,
        ));
        let host = DesktopHost::new_with_profile_source(
            BootConfig {
                primary,
                last_known_good: None,
                safe_mode,
                takeover: TakeoverRequirements {
                    local_listener: true,
                    ..Default::default()
                },
                capabilities: Capabilities {
                    desktop_app_routes: false,
                    system_proxy: core.supports_system_proxy(),
                    #[cfg(windows)]
                    tun: windows_tun,
                    #[cfg(not(windows))]
                    tun: false,
                    managed_per_app_vpn: false,
                    android_package_lists: false,
                    qr_image_import: false,
                    qr_camera_import: false,
                    background_controls: false,
                },
            },
            core.clone(),
            core.clone(),
            core.clone(),
            core.clone(),
            ProcessTiming::default(),
            source,
        );
        if let Some((saved, applied)) = profile_state {
            host.restore_profile_state(saved, applied);
        }
        let subscription_proxy = profiles.as_ref().map(|_| {
            let proxy = Arc::new(SubscriptionProxy {
                host: host.clone(),
                core: core.clone(),
            });
            profile_io.attach_subscription_proxy(&proxy);
            proxy
        });
        let diagnostics = Diagnostics::default();
        diagnostics.record(Diagnostic::HostOpened { safe_mode });
        let subscription = host.subscribe();
        diagnostics.observe_phases(subscription.events, subscription.snapshot.state.phase);
        let scheduler = profiles
            .as_ref()
            .map(|store| SubscriptionScheduler::start(store.clone(), host.clone()));
        Ok(Self(Arc::new(Service {
            host,
            core,
            captures: Mutex::default(),
            diagnostics,
            log_export: Mutex::default(),
            writes: Mutex::default(),
            probes: Semaphore::new(4),
            script_previews: Arc::new(Semaphore::new(1)),
            profiles,
            scheduler,
            profile_io,
            _subscription_proxy: subscription_proxy,
            dialogs,
            profile_writes: Arc::default(),
            connection_shortcut: OnceLock::new(),
            settings_write: Arc::default(),
            restores: Arc::default(),
            _home_lock: home_lock,
        })))
    }

    fn profiles(&self) -> Result<Arc<ProfileStore>, AppError> {
        self.0.profiles.clone().ok_or_else(diagnostic_mode_error)
    }

    fn admit_profile_write(&self, id: &RequestId) -> Result<Arc<tokio::sync::Mutex<()>>, AppError> {
        let mut writes = self.0.writes.lock().unwrap();
        if let Some(entry) = writes.iter().find(|entry| &entry.id == id) {
            return match &entry.replay {
                WriteReplay::Profile(guard) => Ok(guard.clone()),
                WriteReplay::Action { .. } => Err(AppError::new(ErrorCode::ValidationFailed)),
            };
        }
        reserve_write(&mut writes)?;
        let guard = Arc::new(tokio::sync::Mutex::new(()));
        writes.push_back(WriteEntry {
            id: id.clone(),
            replay: WriteReplay::Profile(guard.clone()),
        });
        Ok(guard)
    }

    pub async fn import_profiles_with_credentials(
        &self,
        request: RequestId,
        items: Vec<ImportItem>,
        credentials: Vec<Option<CredentialRef>>,
    ) -> Result<ProfileWriteReply, AppError> {
        let store = self.profiles()?;
        let admission = self.admit_profile_write(&request)?.lock_owned().await;
        let permit = self.0.profile_writes.clone().lock_owned().await;
        blocking(move || {
            let _guards = (admission, permit);
            let options = credentials
                .into_iter()
                .map(|age_credential| ImportOptions {
                    age_credential,
                    label: None,
                })
                .collect();
            Ok(ProfileWriteReply::Import {
                results: store
                    .import_with_options(request, items, options)?
                    .into_iter()
                    .map(Into::into)
                    .collect(),
            })
        })
        .await
    }

    async fn profile_write(
        &self,
        id: RequestId,
        action: ProfileAction,
        viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        let action = match action {
            ProfileAction::PreviewScript {
                id,
                expected,
                grant,
                content,
            } => {
                return self
                    .preview_script(id, expected, ScriptSource::File(grant), content, viewer)
                    .await;
            }
            ProfileAction::PreviewSavedScript {
                id,
                expected,
                script_revision,
                content,
            } => {
                return self
                    .preview_script(
                        id,
                        expected,
                        ScriptSource::Saved(script_revision),
                        content,
                        viewer,
                    )
                    .await;
            }
            action => action,
        };
        let store = self.profiles()?;
        let dialogs = self.0.dialogs.clone();
        let service = self.0.clone();
        let admission = self.admit_profile_write(&id)?.lock_owned().await;
        let permit = self.0.profile_writes.clone().lock_owned().await;
        blocking(move || {
            let _admission = admission;
            let mut permit = permit;
            check_viewer(&service.host, viewer)?;
            let updates_selection = matches!(
                action,
                ProfileAction::SetEnabled { .. }
                    | ProfileAction::Refresh { .. }
                    | ProfileAction::SaveDraft { .. }
                    | ProfileAction::SaveRuleProviderFile { .. }
            );
            let reply = match action {
                ProfileAction::Import { items } => {
                    let outcomes = store.import_selecting_identity(id, items, &|index| {
                        dialogs.select_identity(index)
                    })?;
                    ProfileWriteReply::Import {
                        results: outcomes.into_iter().map(Into::into).collect(),
                    }
                }
                ProfileAction::Refresh { ids } => {
                    RefreshOutcome::wire_reply(store.refresh_request_selecting_identity(
                        id,
                        ids,
                        Some(&|index| dialogs.select_identity(index)),
                    )?)
                }
                ProfileAction::SaveDraft {
                    id: profile_id,
                    expected,
                    draft,
                } => store.save_draft_request(id, profile_id, expected, draft)?,
                ProfileAction::SaveRuleProviderFile { target, grant } => {
                    let owner = viewer.ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
                    service.require_regular_host()?;
                    let approval = RuleProviderFileRequest {
                        target: &target,
                        grant: &grant,
                        viewer: owner.as_bytes(),
                    };
                    let profile = if let Some(profile) = store.rule_provider_file_receipt(&id, &approval)? {
                        profile
                    } else {
                        let file = service.profile_io.rule_provider_file(&grant, owner, &target)?;
                        store.check_rule_provider_file_target(&target)?;
                        let bytes = NativeProfileIo::read_rule_provider_file(file)?;
                        check_viewer(&service.host, viewer)?;
                        service.require_regular_host()?;
                        let identity = if flclash_profile_codec::is_age_payload(&bytes) {
                            service.profile_io.release_file_grant(&grant);
                            drop(permit);
                            let selected = dialogs.select_rule_provider_identity();
                            permit = service.profile_writes.clone().blocking_lock_owned();
                            check_viewer(&service.host, viewer)?;
                            service.require_regular_host()?;
                            let identity = selected.map_err(|_| {
                                AppError {
                                    field: Some("ageCredential".into()),
                                    profile_id: Some(target.id.clone()),
                                    ..AppError::new(ErrorCode::PermissionDenied)
                                }
                            })?;
                            Some((CredentialRef(uuid::Uuid::new_v4()), identity))
                        } else {
                            None
                        };
                        let identity = identity.as_ref().map(|(reference, key)| (reference, key.as_str()));
                        let saved = store.save_rule_provider_file(id, &approval, bytes, identity)?;
                        service.profile_io.release_file_grant(&grant);
                        saved
                    };
                    ProfileWriteReply::SaveDraft { profile }
                }
                ProfileAction::SaveScript {
                    id: profile_id,
                    expected,
                    script_revision,
                    grant,
                } => {
                    service.require_regular_host()?;
                    let previous = script_revision.as_ref();
                    let script_revision = match store.saved_script_receipt(
                        &id,
                        &profile_id,
                        &expected,
                        previous,
                        &grant,
                    )? {
                        Some(revision) => revision,
                        None => {
                            let script = service.profile_io.take_script(
                                &grant,
                                viewer,
                                Some(&profile_id),
                            )?;
                            check_viewer(&service.host, viewer)?;
                            service.require_regular_host()?;
                            store.save_script_request(
                                id,
                                &profile_id,
                                &expected,
                                previous,
                                &grant,
                                &script,
                            )?
                        }
                    };
                    ProfileWriteReply::SaveScript {
                        id: profile_id,
                        expected,
                        script_revision,
                    }
                }
                ProfileAction::SetEnabled { ids } => store.set_enabled_request(id, &ids)?,
                ProfileAction::Apply { expected, revision } => ProfileWriteReply::Apply {
                    receipt: apply_profile(&service, &store, id, &expected, &revision)?,
                },
                ProfileAction::PreviewScript { .. } | ProfileAction::PreviewSavedScript { .. } => {
                    unreachable!("preview has no draft transaction")
                }
            };
            if updates_selection {
                let (saved, _) = store.profile_config_revisions()?;
                service.host.publish_saved_profile_revision(saved);
            }
            drop(permit);
            Ok(WriteReply::Profiles { reply })
        })
        .await
    }

    pub fn saved_connection_shortcut(&self) -> Result<Option<String>, AppError> {
        Ok(self
            .profiles()?
            .settings()?
            .desktop
            .toggle_connection_shortcut)
    }

    pub fn install_connection_shortcut(&self, controller: Weak<dyn ConnectionShortcut>) {
        assert!(self.0.connection_shortcut.set(controller).is_ok());
    }

    pub fn is_safe_mode(&self) -> bool {
        self.0.host.is_safe_mode()
    }

    async fn preview_script(
        &self,
        id: ProfileId,
        expected: ProfileRevision,
        script_source: ScriptSource,
        content: String,
        viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        self.0.require_regular_host()?;
        let store = self.profiles()?;
        let permit = self
            .0
            .script_previews
            .clone()
            .try_acquire_owned()
            .map_err(|_| AppError {
                field: Some("scriptBusy".into()),
                retryable: true,
                ..AppError::new(ErrorCode::NetworkUnavailable)
            })?;
        let service = self.0.clone();
        blocking(move || {
            let _permit = permit;
            check_viewer(&service.host, viewer)?;
            service.require_regular_host()?;
            let script = match &script_source {
                ScriptSource::File(grant) => service.profile_io.take_script(grant, viewer, None)?,
                ScriptSource::Saved(revision) => store.saved_script(&id, revision)?,
            };
            let source =
                store.transform_script_draft(id.clone(), expected.clone(), &content, &script)?;
            check_viewer(&service.host, viewer)?;
            service.require_regular_host()?;
            let content = ScriptPreviewContent(source.content.clone());
            let inputs = ProfileInputs {
                base_revision: expected.clone(),
                enabled_ids: vec![id.clone()],
                sources: vec![source],
                overrides: Default::default(),
                application_rules: profile_rules(),
            };
            tokio::runtime::Handle::current()
                .block_on(
                    service
                        .core
                        .validate_stopped_profile(inputs, std::slice::from_ref(&id)),
                )
                .map_err(|error| {
                    if matches!(
                        error.code,
                        ErrorCode::UnsupportedConfig | ErrorCode::ValidationFailed
                    ) {
                        return AppError {
                            field: Some("scriptOutput".into()),
                            profile_id: Some(id.clone()),
                            ..AppError::new(error.code)
                        };
                    }
                    error
                })?;
            check_viewer(&service.host, viewer)?;
            service.require_regular_host()?;
            store.ensure_script_draft(&id, &expected)?;
            let reply = match script_source {
                ScriptSource::File(_) => ProfileWriteReply::PreviewScript {
                    id,
                    expected,
                    content,
                },
                ScriptSource::Saved(script_revision) => ProfileWriteReply::PreviewSavedScript {
                    id,
                    expected,
                    script_revision,
                    content,
                },
            };
            Ok(WriteReply::Profiles { reply })
        })
        .await
    }

    pub fn background(&self) -> BackgroundHost {
        BackgroundHost::new(self.0.host.clone())
    }

    pub fn events(&self) -> broadcast::Receiver<AppEvent> {
        self.0.host.subscribe().events
    }

    pub async fn shutdown(&self) -> Result<(), AppError> {
        self.0.stop_scheduler();
        let mut events = self.events();
        match self.0.host.request_new(HostIntent::Exit).await {
            Ok(_) => Ok(()),
            Err(error) => tokio::time::timeout(Duration::from_secs(8), async {
                while !self.0.host.is_closed() {
                    let _ = events.recv().await;
                }
            })
            .await
            .map_err(|_| error),
        }
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| AppError::new(ErrorCode::StaleSession))?
}

fn apply_profile(
    service: &Service,
    store: &ProfileStore,
    id: RequestId,
    expected: &ProfileRevision,
    revision: &ProfileRevision,
) -> Result<ApplyReceipt, AppError> {
    if let Some(receipt) = store.profile_apply_receipt(&id, expected, revision)? {
        return Ok(receipt);
    }
    let result =
        apply_profile_candidate(&service.host, store, &service.core, id, expected, revision);
    service.diagnostics.record(Diagnostic::ProfileApply(
        result
            .as_ref()
            .map(|receipt| receipt.effect)
            .map_err(|error| error.code),
    ));
    result
}

fn apply_profile_candidate(
    host: &DesktopHost,
    store: &ProfileStore,
    core: &Sidecar,
    id: RequestId,
    expected: &ProfileRevision,
    revision: &ProfileRevision,
) -> Result<ApplyReceipt, AppError> {
    let pending = host.reserve_profile_apply(expected, revision)?;
    let (inputs, authored, needs_provider_payloads) = store.apply_candidate(
        revision,
        Default::default(),
        profile_rules(),
        pending.live().is_some(),
    )?;
    let primary = inputs
        .enabled_ids
        .first()
        .cloned()
        .ok_or_else(|| AppError {
            field: Some("enabledIds".into()),
            ..AppError::new(ErrorCode::ValidationFailed)
        })?;
    if inputs.sources.is_empty() {
        return Err(AppError {
            field: Some("sources".into()),
            profile_id: Some(primary),
            ..AppError::new(ErrorCode::ValidationFailed)
        });
    }
    if pending.live().is_some() {
        return tokio::runtime::Handle::current().block_on(apply_running_profile(
            host,
            store,
            core,
            pending,
            primary,
            id,
            expected,
            inputs,
            &authored,
            needs_provider_payloads,
        ));
    }
    if !authored.is_empty() || inputs.overrides != Default::default() {
        tokio::runtime::Handle::current()
            .block_on(core.validate_stopped_profile(inputs, &authored))?;
    }
    let receipt = store.apply_enabled_request(id, expected, pending.receipt())?;
    pending.commit(primary, receipt.clone(), None);
    Ok(receipt)
}

async fn apply_running_profile(
    host: &DesktopHost,
    store: &ProfileStore,
    core: &Sidecar,
    pending: ProfileApply,
    primary: ProfileId,
    id: RequestId,
    expected: &ProfileRevision,
    inputs: ProfileInputs,
    authored: &[ProfileId],
    needs_provider_payloads: bool,
) -> Result<ApplyReceipt, AppError> {
    if !authored.is_empty() && !needs_provider_payloads {
        core.validate_stopped_profile(inputs.clone(), authored)
            .await?;
    }
    let _mutation = core.mutations.lock().await;
    let live = pending.live().expect("running apply has a live lease");
    host.confirm_core(live, None)?;
    let rpc = core.rpc(Some(live.lease.pid)).await?;
    let client = RustCoreClient::new(rpc.clone());
    let fault = || host.observe(HostStateEvent::CoreDisconnected(live.lease.clone()));
    let candidate = match core.prepare_loopback(rpc.clone(), inputs).await {
        Ok(candidate) => candidate,
        Err(error) => {
            if rpc.disconnected() {
                fault();
            }
            return Err(error);
        }
    };
    require_authored_sources(&candidate, authored)?;
    let system_proxy = if live.snapshot.state.takeover.system_proxy == TakeoverStatus::On {
        Some(local_proxy_endpoint(&rpc, expected).await?.0)
    } else {
        None
    };
    host.confirm_core(live, None)?;
    let receipt = match client
        .activate_provisionally(expected.clone(), candidate)
        .await
    {
        Ok(receipt) => receipt,
        Err(error) => {
            if rpc.disconnected()
                || !client.snapshot().await.is_ok_and(|snapshot| {
                    snapshot.running_revision.as_ref() == Some(expected)
                        && snapshot.observation.status == CoreStatus::Ready
                })
            {
                fault();
            }
            return Err(error);
        }
    };
    let result = async {
        let observed = client.snapshot().await?;
        if observed.observation.status != CoreStatus::Ready
            || observed.running_revision.as_ref() != Some(&receipt.saved_revision)
        {
            return Err(AppError::new(ErrorCode::VersionConflict));
        }
        if let Some(address) = system_proxy
            && !local_proxy_endpoint(&rpc, &receipt.saved_revision).await
                .is_ok_and(|endpoint| endpoint == (address, false))
        {
            return Err(AppError {
                field: Some("systemProxyListenerChanged".into()),
                ..AppError::new(ErrorCode::UnsupportedConfig)
            });
        }
        host.confirm_core(live, None)?;
        let saved = store.apply_enabled_request(id, expected, &receipt)?;
        Ok((saved, observed))
    }
    .await;
    match result {
        Ok((saved, observed)) => {
            pending.commit(primary, saved.clone(), Some(observed.observation));
            Ok(saved)
        }
        Err(error) => {
            if client
                .rollback_activation(&receipt.saved_revision)
                .await
                .is_err()
                || rpc.disconnected()
            {
                fault();
            }
            Err(error)
        }
    }
}

pub(crate) fn profile_codec() -> ProfileCodec {
    ProfileCodec::new(
        flclash_profile_codec::parse,
        flclash_profile_codec::decrypt_bytes,
        flclash_profile_codec::links::decode_many,
    )
}

fn profile_rules() -> ApplicationRules {
    ApplicationRules {
        default_route: ApplicationRoute::Profile {},
        rules: Vec::new(),
    }
}

fn profile_inputs(home: &Path, skip_local_file: bool) -> io::Result<ProfileInputs> {
    let revision = ProfileRevision("1".into());
    let mut sources = Vec::new();
    let file = (!skip_local_file).then(|| File::open(home.join("profile.yaml")));
    match file {
        Some(Ok(file)) => {
            let mut content = String::new();
            file.take(MAX_PROFILE_BYTES + 1)
                .read_to_string(&mut content)?;
            if content.len() as u64 > MAX_PROFILE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "profile.yaml exceeds 16 MiB",
                ));
            }
            sources.push(ConfigSource {
                id: ProfileId("1".into()),
                revision: revision.clone(),
                format: ConfigFormat::Yaml,
                content,
            });
        }
        Some(Err(error)) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    Ok(ProfileInputs {
        base_revision: revision,
        enabled_ids: sources.iter().map(|source| source.id.clone()).collect(),
        sources,
        overrides: Default::default(),
        application_rules: profile_rules(),
    })
}

#[async_trait]
impl AppCommandService for DesktopService {
    async fn snapshot(&self) -> Result<AppSnapshot, AppError> {
        Ok(self.0.host.snapshot())
    }

    async fn read(&self, request: ReadRequest) -> Result<ReadReply, AppError> {
        match request {
            ReadRequest::Profiles { query: ProfileQuery::Preview { id, revision } } => {
                self.0.require_regular_host()?;
                let _permit = self.0.script_previews.try_acquire().map_err(|_| AppError {
                    field: Some("previewBusy".into()),
                    retryable: true,
                    ..AppError::new(ErrorCode::NetworkUnavailable)
                })?;
                let store = self.profiles()?;
                let inputs = blocking({
                    let id = id.clone();
                    let revision = revision.clone();
                    move || store.preview_candidate(&id, &revision, profile_rules())
                }).await?;
                let candidate = self.0.core.preview_profile(inputs).await?;
                require_authored_sources(&candidate, std::slice::from_ref(&id))?;
                let redacted_yaml = blocking(move || crate::profile_preview::redacted_yaml(candidate.compiled_content)).await?;
                self.0.require_regular_host()?;
                Ok(ReadReply::Profiles { reply: ProfileReadReply::Preview {
                    preview: flclash_contracts::config::ProfilePreview { id, revision, redacted_yaml, issues: candidate.issues },
                } })
            }
            ReadRequest::Profiles { query } => {
                let store = self.profiles()?;
                blocking(move || {
                    let reply = match query {
                        ProfileQuery::List {} => ProfileReadReply::List {
                            list: store.profile_list()?,
                        },
                        ProfileQuery::Detail { id } => ProfileReadReply::Detail {
                            detail: store.detail(&id)?,
                        },
                        _ => return Err(AppError::new(ErrorCode::UnsupportedConfig)),
                    };
                    Ok(ReadReply::Profiles { reply })
                })
                .await
            }
            ReadRequest::Settings { .. } => {
                let store = self.profiles()?;
                let service = self.0.clone();
                let permit = service.settings_write.clone().lock_owned().await;
                blocking(move || {
                    let _permit = permit;
                    service.require_regular_host()?;
                    let mut settings = store.settings()?;
                    settings.connection_shortcut_status = service
                        .connection_shortcut
                        .get()
                        .and_then(Weak::upgrade)
                        .map(|controller| controller.status());
                    Ok(ReadReply::Settings { settings })
                })
                .await
            }
            ReadRequest::Runtime { .. } => self.0.runtime().await,
            ReadRequest::Records { query } => self.0.records(query, false).await,
            ReadRequest::Editor { .. } => Err(AppError::new(ErrorCode::StaleSession)),
        }
    }

    async fn read_record_detail_with_network(&self, id: String) -> Result<ReadReply, AppError> {
        self.0.records(RecordQuery::Detail { id }, true).await
    }

    async fn write(&self, request: WriteRequest) -> WriteResult {
        self.write_for(request, None).await
    }

    async fn write_attached(
        &self,
        request: WriteRequest,
        viewer: AttachmentCredential,
    ) -> WriteResult {
        self.write_for(request, Some(viewer)).await
    }
}

fn check_viewer(host: &DesktopHost, viewer: Option<AttachmentCredential>) -> Result<(), AppError> {
    if viewer.is_some_and(|credential| !host.authorizes_viewer(credential)) {
        return Err(AppError::new(ErrorCode::StaleSession));
    }
    Ok(())
}

impl DesktopService {
    async fn write_for(
        &self,
        request: WriteRequest,
        viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        check_viewer(&self.0.host, viewer)?;
        let needs_regular_host = matches!(
            request.action,
            WriteAction::Backup {
                action: BackupAction::Preview { .. }
            } | WriteAction::Native {
                action: NativeAction::SelectFile {} | NativeAction::SelectScriptFile { .. }
                    | NativeAction::SelectRuleProviderFile { .. }
            }
        );
        if needs_regular_host {
            self.0.require_regular_host()?;
        }
        if let WriteAction::Settings {
            action: SettingsAction::Save { patch, expected },
        } = request.action
        {
            let store = self.profiles()?;
            let id = request.request_id;
            let admission = self.admit_profile_write(&id)?.lock_owned().await;
            let service = self.0.clone();
            let changes_profile = patch.network.as_ref().is_some_and(|settings| settings.overrides.is_some());
            let profile_write = if changes_profile {
                Some(service.profile_writes.clone().lock_owned().await)
            } else { None };
            let settings = service.settings_write.clone().lock_owned().await;
            if patch.network.as_ref().is_some_and(|network| network.tun == Some(true)) {
                check_viewer(&service.host, viewer)?;
                service.require_regular_host()?;
                if !service.host.snapshot().capabilities.tun {
                    return Err(AppError::new(ErrorCode::UnsupportedConfig));
                }
                #[cfg(windows)]
                service.core.register_tun().await?;
            }
            return blocking(move || {
                let _guards = (admission, profile_write, settings);
                check_viewer(&service.host, viewer)?;
                service.require_regular_host()?;
                let controller = service.connection_shortcut.get().and_then(Weak::upgrade);
                let mut prepared = None;
                let receipt = store.save_settings(
                    id,
                    &expected,
                    &patch,
                    service.host.snapshot().state.config,
                    |accelerator| {
                        let controller = controller
                            .as_ref()
                            .ok_or_else(|| AppError::new(ErrorCode::UnsupportedConfig))?;
                        prepared = Some(controller.prepare(viewer, accelerator)?);
                        check_viewer(&service.host, viewer)?;
                        service.require_regular_host()?;
                        if !service.host.allows_background_refresh() {
                            return Err(AppError::new(ErrorCode::StaleSession));
                        }
                        Ok(())
                    },
                );
                if let Some(complete) = prepared {
                    complete(receipt.is_ok());
                }
                let receipt = receipt?;
                if changes_profile {
                    service.host.publish_saved_profile_revision(store.profile_config_revisions()?.0);
                }
                Ok(WriteReply::Settings {
                    reply: SettingsWriteReply::Save { receipt },
                })
            })
            .await;
        }
        if let WriteAction::Profiles { action } = request.action {
            return self.profile_write(request.request_id, action, viewer).await;
        }
        if let WriteAction::Backup {
            action: BackupAction::Restore { request: restore },
        } = request.action
        {
            let store = self.profiles()?;
            let id = request.request_id;
            let admission = self.admit_profile_write(&id)?.lock_owned().await;
            let permit = self.0.profile_writes.clone().lock_owned().await;
            let service = self.0.clone();
            return blocking(move || {
                let _guards = (admission, permit);
                check_viewer(&service.host, viewer)?;
                let receipt = if let Some(receipt) = store.legacy_restore_receipt(&id, &restore)? {
                    receipt
                } else {
                    service.require_regular_host()?;
                    let receipt = service.restores.restore(&store, id, &restore)?;
                    if let Some(scheduler) = &service.scheduler {
                        scheduler.recover_migrated(&receipt.restored_profile_ids);
                    }
                    service
                        .host
                        .publish_saved_profile_revision(store.profile_config_revisions()?.0);
                    receipt
                };
                Ok(WriteReply::Backup {
                    reply: BackupReply::Restore { receipt },
                })
            })
            .await;
        }
        let action = &request.action;
        if !matches!(
            action,
            WriteAction::Runtime {
                action: RuntimeAction::SetConnection { .. }
                    | RuntimeAction::StartWithSystemProxy {}
                    | RuntimeAction::RetryWithPort { .. }
                    | RuntimeAction::SetMode { .. }
                    | RuntimeAction::SelectNode { .. }
                    | RuntimeAction::TestDelay { .. }
            } | WriteAction::Settings {
                action: SettingsAction::ConfirmReconnect { .. },
            } | WriteAction::Backup {
                action: BackupAction::Preview { .. }
            } | WriteAction::Native {
                action: NativeAction::Exit {}
                    | NativeAction::SelectFile {}
                    | NativeAction::SelectScriptFile { .. }
                    | NativeAction::SelectRuleProviderFile { .. }
            } | WriteAction::Records {
                action: RecordAction::Close { .. }
                    | RecordAction::CloseAll {}
                    | RecordAction::ClearDns {}
                    | RecordAction::ExportLogs { .. }
            }
        ) {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        let mut reply = {
            let mut writes = self.0.writes.lock().unwrap();
            if let Some(entry) = writes.iter().find(|entry| entry.id == request.request_id) {
                match &entry.replay {
                    WriteReplay::Action {
                        action: previous,
                        result,
                    } if previous == action => result.clone(),
                    _ => return Err(AppError::new(ErrorCode::ValidationFailed)),
                }
            } else {
                reserve_write(&mut writes)?;
                let service = self.0.clone();
                let intent = match action {
                    WriteAction::Runtime {
                        action: RuntimeAction::SetConnection { running: true },
                    } => Some(HostIntent::Start),
                    WriteAction::Runtime {
                        action: RuntimeAction::StartWithSystemProxy {},
                    } => Some(HostIntent::StartWithSystemProxy),
                    WriteAction::Runtime {
                        action: RuntimeAction::RetryWithPort { port, system_proxy },
                    } => Some(HostIntent::RetryWithPort { port: *port, system_proxy: *system_proxy }),
                    WriteAction::Runtime {
                        action: RuntimeAction::SetConnection { running: false },
                    } => Some(HostIntent::Stop),
                    WriteAction::Native {
                        action: NativeAction::Exit {},
                    } => Some(HostIntent::Exit),
                    _ => None,
                };
                let connection = intent
                    .map(|intent| {
                        service.host.admit_viewer_fenced(
                            &service.host.request_fence(),
                            request.request_id.clone(),
                            intent,
                            viewer,
                        )
                    })
                    .transpose()?;
                if intent == Some(HostIntent::Exit) {
                    service.stop_scheduler();
                }
                let (sender, receiver) = watch::channel(None);
                let request_id = request.request_id.clone();
                writes.push_back(WriteEntry {
                    id: request.request_id,
                    replay: WriteReplay::Action {
                        action: action.clone(),
                        result: receiver.clone(),
                    },
                });
                let live = service.host.live_core();
                tokio::spawn(async move {
                    let record_operation = match &request.action {
                        WriteAction::Records { action } => RecordOperation::from_action(action)
                            .map(|operation| (service.diagnostics.clone(), operation)),
                        _ => None,
                    };
                    let result = match connection {
                        Some(connection) => connection.await.map(|receipt| {
                            let receipt = receipt.into_bridge_receipt();
                            if intent == Some(HostIntent::Exit) {
                                WriteReply::Native {
                                    reply: NativeReply::Ack { receipt },
                                }
                            } else {
                                WriteReply::Runtime {
                                    reply: RuntimeWriteReply::Host { receipt },
                                }
                            }
                        }),
                        None if matches!(
                            request.action,
                            WriteAction::Native {
                                action: NativeAction::SelectFile {}
                                    | NativeAction::SelectScriptFile { .. }
                                    | NativeAction::SelectRuleProviderFile { .. }
                            }
                        ) =>
                        {
                            blocking(move || {
                                check_viewer(&service.host, viewer)?;
                                service.require_regular_host()?;
                                if let WriteAction::Native {
                                    action: NativeAction::SelectRuleProviderFile { target },
                                } = request.action
                                {
                                    let owner = viewer.ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
                                    let store = service.profiles.as_ref().ok_or_else(diagnostic_mode_error)?;
                                    store.check_rule_provider_file_target(&target)?;
                                    let selected = service.dialogs.select_rule_provider_file();
                                    check_viewer(&service.host, viewer)?;
                                    service.require_regular_host()?;
                                    store.check_rule_provider_file_target(&target)?;
                                    let grant = selected.map(|path| service.profile_io.grant_rule_provider(path, owner, target)).transpose()?;
                                    return Ok(WriteReply::Native { reply: NativeReply::File { grant } });
                                }
                                let script = if let WriteAction::Native {
                                    action: NativeAction::SelectScriptFile { save_for },
                                } = request.action
                                {
                                    Some(save_for)
                                } else {
                                    None
                                };
                                let selected = match &script {
                                    Some(save_for) => {
                                        service.dialogs.select_script_file(save_for.is_some())
                                    }
                                    None => service.dialogs.select_profile_file(),
                                };
                                check_viewer(&service.host, viewer)?;
                                service.require_regular_host()?;
                                let grant = selected
                                    .map(|path| {
                                        if let Some(save_for) = script {
                                            service.profile_io.grant_script(path, viewer, save_for)
                                        } else {
                                            service.profile_io.grant(path).map_err(|_| {
                                                AppError::new(ErrorCode::PermissionDenied)
                                            })
                                        }
                                    })
                                    .transpose()?;
                                Ok(WriteReply::Native {
                                    reply: NativeReply::File { grant },
                                })
                            })
                            .await
                        }
                        None if matches!(request.action, WriteAction::Backup { .. }) => {
                            let WriteAction::Backup {
                                action:
                                    BackupAction::Preview {
                                        source,
                                        scope,
                                        policy,
                                    },
                            } = request.action
                            else {
                                unreachable!()
                            };
                            if let Some(store) = service.profiles.clone() {
                                let permit = service.profile_writes.clone().lock_owned().await;
                                blocking(move || {
                                    let _permit = permit;
                                    check_viewer(&service.host, viewer)?;
                                    service.require_regular_host()?;
                                    let preview = service.restores.preview(
                                        &service.profile_io,
                                        &store,
                                        source,
                                        scope,
                                        policy,
                                    )?;
                                    Ok(WriteReply::Backup {
                                        reply: BackupReply::Preview { preview },
                                    })
                                })
                                .await
                            } else {
                                Err(AppError::new(ErrorCode::UnsupportedConfig))
                            }
                        }
                        None => match request.action {
                            WriteAction::Settings { action: SettingsAction::ConfirmReconnect { revision } } => {
                                service.confirm_tun_reconnect(request_id, revision, viewer, live).await
                            }
                            WriteAction::Records {
                                action: RecordAction::ExportLogs { range },
                            } => service.clone().export_logs(range, viewer).await,
                            action => match live {
                                Ok(live) => service.write_core(&live, action, viewer).await,
                                Err(error) => Err(error),
                            },
                        },
                    };
                    if let Some((diagnostics, operation)) = record_operation {
                        diagnostics.record(Diagnostic::RecordOperation(
                            operation,
                            result.as_ref().map(|_| ()).map_err(|error| error.code),
                        ));
                    }
                    let _ = sender.send(Some(result));
                });
                receiver
            }
        };
        let reply = reply
            .wait_for(Option::is_some)
            .await
            .map_err(|_| AppError::new(ErrorCode::StaleSession))?
            .clone()
            .expect("write result")?;
        if needs_regular_host {
            self.0.require_regular_host()?;
        }
        if let WriteReply::Backup {
            reply: BackupReply::Preview { preview },
        } = &reply
        {
            self.0.restores.ensure_current(&preview.preview_id)?;
        }
        Ok(reply)
    }
}

fn diagnostic_mode_error() -> AppError {
    AppError {
        field: Some("diagnosticMode".into()),
        ..AppError::new(ErrorCode::UnsupportedConfig)
    }
}

impl Service {
    async fn confirm_tun_reconnect(
        &self,
        id: RequestId,
        revision: ProfileRevision,
        viewer: Option<AttachmentCredential>,
        live: Result<LiveCore, AppError>,
    ) -> WriteResult {
        let _permit = self.settings_write.lock().await;
        check_viewer(&self.host, viewer)?;
        self.require_regular_host()?;
        if !self.host.snapshot().capabilities.tun {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        let store = self.profiles.clone().ok_or_else(diagnostic_mode_error)?;
        let saved = blocking(move || store.settings()).await?;
        if saved.revision != revision {
            return Err(AppError {
                field: Some("revision".into()),
                ..AppError::new(ErrorCode::VersionConflict)
            });
        }
        let tun = saved.network.tun.ok_or_else(|| AppError::new(ErrorCode::UnsupportedConfig))?;
        let live = live?;
        let (effect, snapshot) = if (live.snapshot.state.takeover.tun == TakeoverStatus::On) == tun {
            (ApplyEffect::LiveUpdate, self.host.confirm_core(&live, None)?)
        } else {
            let restart = self.host.restart_live(&live, id, viewer).await?;
            if restart.disposition == IntentDisposition::Superseded {
                return Err(AppError::new(ErrorCode::StaleSession));
            }
            (ApplyEffect::Reload, self.host.live_core()?.snapshot)
        };
        let config = &snapshot.state.config;
        Ok(WriteReply::Settings {
            reply: SettingsWriteReply::ConfirmReconnect {
                receipt: ApplyReceipt {
                    saved_revision: revision,
                    running_revision: config.running_revision.clone(),
                    active_source_ids: config.active_source_ids.clone(),
                    issues: config.latest_apply.as_ref()
                        .map_or_else(Vec::new, |receipt| receipt.issues.clone()),
                    effect,
                },
            },
        })
    }

    fn stop_scheduler(&self) {
        if let Some(scheduler) = &self.scheduler {
            scheduler.stop();
        }
    }

    fn require_regular_host(&self) -> Result<(), AppError> {
        if self.host.is_safe_mode() {
            return Err(diagnostic_mode_error());
        }
        Ok(())
    }

    async fn rpc(&self, live: &LiveCore) -> Result<LeaseRpc, AppError> {
        self.host.confirm_core(live, None)?;
        self.core.rpc(Some(live.lease.pid)).await
    }

    fn ensure_current(&self, live: &LiveCore, rpc: &LeaseRpc) -> Result<(), AppError> {
        if rpc.disconnected() {
            self.host
                .observe(HostStateEvent::CoreDisconnected(live.lease.clone()));
            return Err(AppError::new(ErrorCode::StaleSession));
        }
        self.host.confirm_core(live, None)?;
        Ok(())
    }

    async fn runtime(&self) -> Result<ReadReply, AppError> {
        let state = self.host.snapshot().state;
        if !matches!(state.phase, RuntimePhase::Running {}) {
            return Ok(ReadReply::Runtime {
                detail: RuntimeDetail {
                    state,
                    groups: Vec::new(),
                    local_proxy: None,
                },
            });
        }
        let live = self.host.live_core()?;
        let _guard = self.core.mutations.lock().await;
        let rpc = self.rpc(&live).await?;
        let groups = CoreNodes::new(&rpc, &live.snapshot.state.config)
            .read_groups()
            .await;
        let state = &live.snapshot.state;
        let local_proxy = if groups.is_ok()
            && let Some(revision) = state.config.running_revision.as_ref()
            && state.takeover.local_listener == TakeoverStatus::On
        {
            local_proxy_endpoint(&rpc, revision)
                .await
                .ok()
                .map(|(address, _)| address.to_string())
        } else {
            None
        };
        self.ensure_current(&live, &rpc)?;
        let groups = groups?;
        let current = self.host.confirm_core(&live, Some(&groups))?;
        Ok(ReadReply::Runtime {
            detail: RuntimeDetail {
                state: current.state.clone(),
                groups,
                local_proxy,
            },
        })
    }

    async fn export_logs(
        self: Arc<Self>,
        range: RecordRange,
        viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        blocking(move || {
            let _slot = self
                .log_export
                .try_lock()
                .map_err(|_| AppError::new(ErrorCode::PermissionDenied))?;
            let authorize = || {
                check_viewer(&self.host, viewer)?;
                if self.host.is_closed() {
                    return Err(AppError::new(ErrorCode::StaleSession));
                }
                Ok(())
            };
            authorize()?;
            let export = self.diagnostics.export(&range)?;
            let path = self.dialogs.select_log_export();
            authorize()?;
            let reply = match path {
                Some(path) => RecordWriteReply::ExportLogs {
                    rows: export.save(&path, authorize)?,
                    destination: FileGrant(uuid::Uuid::new_v4()),
                },
                None => RecordWriteReply::LogExportCancelled {},
            };
            Ok(WriteReply::Records { reply })
        })
        .await
    }

    async fn records(
        &self,
        request: RecordQuery,
        include_network: bool,
    ) -> Result<ReadReply, AppError> {
        let request = match request {
            RecordQuery::Page { query } if query.feed == RecordFeed::Logs => {
                return Ok(ReadReply::Records {
                    reply: RecordReadReply::Page {
                        page: self.diagnostics.page(query)?,
                    },
                });
            }
            RecordQuery::Detail { id } if id.starts_with(LOG_ID_PREFIX) => {
                return Ok(ReadReply::Records {
                    reply: RecordReadReply::Detail {
                        row: self.diagnostics.detail(&id)?,
                        network: None,
                    },
                });
            }
            request => request,
        };
        let running = matches!(self.host.snapshot().state.phase, RuntimePhase::Running {});
        let history = self.core.recent_history();
        if !running {
            let reply = match request {
                RecordQuery::Page { query } => {
                    let page = if query.feed == RecordFeed::Recent && let Some(history) = &history {
                        if query
                            .cursor
                            .as_ref()
                            .is_some_and(|cursor| !history.owns_cursor(cursor))
                        {
                            return Err(AppError::new(ErrorCode::StaleSession));
                        }
                        history.page(&query)?
                    } else {
                        if query.feed != RecordFeed::Dns && query.cursor.is_some() {
                            return Err(AppError::new(ErrorCode::StaleSession));
                        }
                        RecordsPage {
                            cursor: None,
                            rows: Vec::new(),
                            rule_options: (query.include_rule_options == Some(true)).then(Vec::new),
                            completeness: if query.feed == RecordFeed::Active {
                                FeedCompleteness::Complete
                            } else {
                                FeedCompleteness::Unavailable
                            },
                        }
                    };
                    RecordReadReply::Page { page }
                }
                RecordQuery::Detail { id } => {
                    let (row, network) = history
                        .as_ref()
                        .and_then(|history| history.detail_with_network(&id, include_network))
                        .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
                    RecordReadReply::Detail { row, network }
                }
            };
            return Ok(ReadReply::Records { reply });
        }
        let live = self.host.live_core()?;
        let _guard = self.core.mutations.lock().await;
        let rpc = self.rpc(&live).await?;
        let config = &live.snapshot.state.config;
        let revision = config.running_revision.as_ref().expect("running revision");
        let cached = {
            let mut captures = self.captures.lock().unwrap();
            captures.retain(|capture| {
                capture.lease == live.lease && capture.snapshot.revision() == revision
            });
            match &request {
                RecordQuery::Page { query } => query.cursor.as_ref().map(|cursor| {
                    captures
                        .iter()
                        .find(|capture| capture.snapshot.owns_cursor(cursor))
                        .ok_or_else(|| AppError {
                            field: Some("cursor".into()),
                            ..AppError::new(ErrorCode::ValidationFailed)
                        })?
                        .snapshot
                        .page(query)
                        .map(|page| RecordReadReply::Page { page })
                }),
                RecordQuery::Detail { id } => captures
                    .iter()
                    .rev()
                    .filter(|capture| {
                        matches!(
                            capture.snapshot.feed(),
                            RecordFeed::Recent | RecordFeed::Dns
                        )
                    })
                    .find_map(|capture| capture.snapshot.detail_with_network(id, include_network))
                    .or_else(|| history.as_ref()?.detail_with_network(id, include_network))
                    .map(|(row, network)| Ok(RecordReadReply::Detail { row, network })),
            }
        };
        let reply = match cached {
            Some(reply) => reply?,
            None => {
                let records = CoreRecords::new(&rpc, config);
                match request {
                    RecordQuery::Page { query } => {
                        let result = match query.feed {
                            RecordFeed::Active => records.capture_active().await,
                            RecordFeed::Recent => records.capture_recent().await,
                            RecordFeed::Dns => records.capture_dns().await,
                            RecordFeed::Logs => unreachable!("logs are handled before Core access"),
                        };
                        self.ensure_current(&live, &rpc)?;
                        let mut snapshot = result?;
                        if query.feed == RecordFeed::Recent && let Some(history) = &history {
                            snapshot.include_prior_recent(history);
                        }
                        let page = snapshot.page(&query)?;
                        let mut captures = self.captures.lock().unwrap();
                        let oldest = captures
                            .iter()
                            .enumerate()
                            .rev()
                            .filter(|(_, capture)| capture.snapshot.feed() == snapshot.feed())
                            .nth(MAX_CAPTURES_PER_FEED - 1)
                            .map(|(index, _)| index);
                        if let Some(index) = oldest {
                            captures.remove(index);
                        }
                        captures.push_back(Capture {
                            lease: live.lease.clone(),
                            snapshot,
                        });
                        RecordReadReply::Page { page }
                    }
                    RecordQuery::Detail { id } => {
                        if id.starts_with("dns:") {
                            return Err(AppError::new(ErrorCode::ValidationFailed));
                        }
                        let result = records.capture_active().await;
                        self.ensure_current(&live, &rpc)?;
                        let (row, network) = match result?.detail_with_network(&id, include_network)
                        {
                            Some(detail) => detail,
                            None => {
                                let recent = records.capture_recent().await;
                                self.ensure_current(&live, &rpc)?;
                                recent?
                                    .detail_with_network(&id, include_network)
                                    .ok_or_else(|| AppError::new(ErrorCode::ValidationFailed))?
                            }
                        };
                        RecordReadReply::Detail { row, network }
                    }
                }
            }
        };
        self.ensure_current(&live, &rpc)?;
        Ok(ReadReply::Records { reply })
    }

    async fn write_core(
        &self,
        live: &LiveCore,
        action: WriteAction,
        viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        // Delay probes observe their original lease without holding up stop for a whole group.
        let _guard = if matches!(
            &action,
            WriteAction::Runtime {
                action: RuntimeAction::TestDelay { .. }
            }
        ) {
            None
        } else {
            Some(self.core.mutations.lock().await)
        };
        let rpc = self.rpc(live).await?;
        check_viewer(&self.host, viewer)?;
        let config = &live.snapshot.state.config;
        let nodes = CoreNodes::new(&rpc, config);
        let reply = match action {
            WriteAction::Runtime {
                action: RuntimeAction::SetMode { mode },
            } => {
                let revision = config
                    .running_revision
                    .as_ref()
                    .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
                let result = RustCoreClient::new(rpc.clone())
                    .set_mode(revision, mode)
                    .await;
                self.ensure_current(live, &rpc)?;
                let mode = result?;
                self.host.confirm_core_mode(live, mode)?;
                Ok(WriteReply::Runtime {
                    reply: RuntimeWriteReply::Core {
                        reply: CoreReply::ModeSet { mode },
                    },
                })
            }
            WriteAction::Runtime {
                action: RuntimeAction::SelectNode { node },
            } => {
                let result = nodes.select_node(node).await;
                self.ensure_current(live, &rpc)?;
                let reply = result?;
                let groups = nodes.read_groups().await;
                self.ensure_current(live, &rpc)?;
                if let Ok(groups) = groups {
                    self.host.confirm_core(live, Some(&groups))?;
                }
                Ok(WriteReply::Runtime {
                    reply: RuntimeWriteReply::Core { reply },
                })
            }
            WriteAction::Runtime {
                action: RuntimeAction::TestDelay { target },
            } => {
                let _slot = self
                    .probes
                    .try_acquire()
                    .map_err(|_| AppError::from(flclash_core_adapter::RpcError::Transport))?;
                nodes
                    .test_delay(target)
                    .await
                    .map(|reply| WriteReply::Runtime {
                        reply: RuntimeWriteReply::Core { reply },
                    })
            }
            WriteAction::Records { action } => {
                let result = CoreRecords::new(&rpc, config).apply_action(action).await;
                self.ensure_current(live, &rpc)?;
                let reply = result?;
                if matches!(reply, RecordWriteReply::DnsCleared {}) {
                    self.captures
                        .lock()
                        .unwrap()
                        .retain(|capture| capture.snapshot.feed() != RecordFeed::Dns);
                }
                Ok(WriteReply::Records { reply })
            }
            _ => Err(AppError::new(ErrorCode::UnsupportedConfig)),
        };
        self.ensure_current(live, &rpc)?;
        reply
    }
}

#[cfg(test)]
mod viewer_tests {
    use super::*;
    use flclash_desktop_host::{AttachRequest, DetachDisposition};
    use std::{future::poll_fn, pin::pin, task::Poll};
    use uuid::Uuid;

    #[tokio::test]
    async fn queued_profile_write_revalidates_after_window_reopens() {
        let home = tempfile::tempdir().unwrap();
        let service =
            DesktopService::open(home.path().join("unused-core"), home.path().into(), false)
                .unwrap();
        let background = service.background();
        let attach = || {
            background
                .attach(AttachRequest {
                    expected: background.status().window,
                    client_id: Uuid::new_v4(),
                })
                .unwrap()
        };
        let first = attach();
        let request: WriteRequest = serde_json::from_value(serde_json::json!({
            "requestId": Uuid::new_v4(),
            "action": {"kind":"profiles","action":{"kind":"import","items":[{"kind":"text","content":"mode: rule"}]}}
        })).unwrap();
        let permit = service.0.profile_writes.lock().await;
        let mut old = pin!(service.write_attached(request.clone(), first.credential));
        poll_fn(|cx| {
            assert!(old.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        assert_eq!(
            background.detach(first.window, true).disposition,
            DetachDisposition::Detached
        );
        let current = attach();
        drop(permit);
        assert!(matches!(old.await, Err(error) if error.code == ErrorCode::StaleSession));
        assert!(service.profiles().unwrap().list().unwrap().is_empty());
        service
            .write_attached(request, current.credential)
            .await
            .unwrap();
        assert_eq!(service.profiles().unwrap().list().unwrap().len(), 1);
        service.shutdown().await.unwrap();
    }
}
