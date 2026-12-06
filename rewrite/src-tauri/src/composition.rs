use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use async_trait::async_trait;
use flclash_config_data::{
    ImportIdentity, ImportOptions, LegacyAgeMigration, LegacyArchive, LocalProxy, ProfileCodec, ProfileStore,
    RefreshOutcome, RuleProviderFileRequest, SourceAccessError, SubscriptionIdentityChange,
    SubscriptionRepair, merge_snippet_backups,
};
use flclash_contracts::{
    backup::{BackupLocation, CloudAccountId, ConflictPolicy, ExportReceipt, RestoreScope, SnippetAuthorization, SnippetProvider, SnippetUploadReceipt},
    config::{
        ApplicationRules, ApplyEffect, ApplyReceipt, ConfigFormat, ConfigSource,
        ConnectionShortcutStatus, ImportItem, ProfileInputs, ProfilePreview,
    },
    model::{AppError, CredentialRef, ErrorCode, FileGrant, GroupRef, ProfileId, ProfileRevision, RequestId},
    ports::{CorePort, TakeoverRequirements},
    records::{FeedCompleteness, RecordFeed, RecordRange, RecordsPage},
    runtime::{
        AppEvent, AppSnapshot, Capabilities, CoreReply, CoreStatus, IntentDisposition,
        RuntimeDetail, RuntimePhase, TakeoverStatus,
    },
    wire::{
        BackupAction, BackupReply, NativeAction, NativeReply, ProfileAction, ProfileQuery,
        ProfileReadReply, ProfileWriteReply, ReadReply, ReadRequest, RecordAction, RecordQuery,
        RecordReadReply, RecordWriteReply, RuntimeAction, RuntimeWriteReply, ScriptPreviewContent,
        SettingsAction, SettingsQuery, SettingsWriteReply, SubscriptionIdentityEdit, WriteAction,
        WriteReply, WriteRequest,
    },
};
use flclash_core_adapter::{
    RustCoreClient, validate_application_rules,
    nodes::CoreNodes,
    records::{CoreRecords, RecordSnapshot},
};
use flclash_desktop_host::{
    AppliedProfileSource, AttachmentCredential, BackgroundHost, BootConfig, DesktopHost,
    HostIntent, HostStateEvent, LeaseIdentity, LiveCore, ProcessTiming, ProfileApply,
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use tokio::sync::{Semaphore, broadcast, watch};
use zeroize::Zeroizing;

use crate::{
    AppCommandService,
    diagnostics::{Diagnostic, Diagnostics, LOG_ID_PREFIX, RecordOperation},
    legacy_restore::{LegacyRestores, validate_restore_scope},
    login_launch,
    profile_io::{MAX_AGE_IDENTITY_BYTES, NativeProfileIo, ProfileDialogs, SystemProfileDialogs},
    sidecar::{LeaseRpc, Sidecar, require_authored_sources},
    snippet_backup::{SnippetClient, error as snippet_error},
    snippet_oauth::{DeviceConfig, DeviceGrant, PollResult, StoredSession},
    subscription_proxy::{SubscriptionProxy, local_proxy_endpoint},
    subscription_scheduler::SubscriptionScheduler,
    webdav::WebDav,
};

const MAX_PROFILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CAPTURES_PER_FEED: usize = 4;
const REPLAY_LIMIT: usize = 512;
const BACKGROUND_WINDOW_SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));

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
    backup_export: Mutex<()>,
    startup_connection: AtomicBool,
    keep_running_on_close: AtomicBool,
    start_hidden: bool,
    native_login: bool,
    webdav_ops: Arc<tokio::sync::Mutex<()>>,
    snippet_ops: Arc<tokio::sync::Mutex<()>>,
    snippet_authorization: Mutex<Option<Arc<BrowserAuthorization>>>,
    private_replay_key: [u8; 16],
    writes: Mutex<VecDeque<WriteEntry>>,
    probes: Semaphore,
    profile_previews: Arc<Semaphore>,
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

struct BrowserAuthorization {
    id: RequestId,
    provider: SnippetProvider,
    expected: Option<CloudAccountId>,
    viewer: Option<AttachmentCredential>,
    browser: url::Url,
    grant: tokio::sync::Mutex<DeviceGrant>,
}

impl BrowserAuthorization {
    fn challenge(&self, grant: &DeviceGrant) -> Result<WriteReply, AppError> {
        let wait = grant.wait(tokio::time::Instant::now())?;
        Ok(WriteReply::Backup { reply: BackupReply::SnippetAuthorization {
            challenge: SnippetAuthorization {
                id: self.id.clone(), provider: self.provider, user_code: grant.user_code().to_owned(),
                retry_after_ms: (wait.as_millis() as u32).max(1),
            },
        } })
    }
}

enum ScriptSource {
    File(FileGrant),
    Saved(ProfileRevision),
}

#[async_trait]
impl AppliedProfileSource for StoredProfiles {
    async fn applied_inputs(&self) -> Result<Option<ProfileInputs>, AppError> {
        let store = self.0.clone();
        blocking(move || store.applied_inputs(Default::default())).await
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
        action: ReplayAction,
        result: watch::Receiver<Option<WriteResult>>,
    },
}

enum ReplayAction {
    Plain(WriteAction),
    Private([u8; 32]),
}

impl ReplayAction {
    fn matches(&self, action: &WriteAction, fingerprint: Option<[u8; 32]>) -> bool {
        match self {
            Self::Plain(previous) => fingerprint.is_none() && previous == action,
            Self::Private(previous) => fingerprint.as_ref() == Some(previous),
        }
    }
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
                    executable, owner, safe_mode, dialogs, false,
                    #[cfg(windows)]
                    None,
                    #[cfg(windows)]
                    None,
                )
            }
            HomeAdmission::Busy(_) => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    pub fn open_owned(executable: PathBuf, owner: LockedHome, safe_mode: bool) -> io::Result<Self> {
        Self::open_owned_with_dialogs(
            executable, owner, safe_mode, Arc::new(SystemProfileDialogs), false,
            #[cfg(windows)]
            None,
            #[cfg(windows)]
            None,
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
        let windows_tun = if safe_mode {
            None
        } else if windows_proxy.is_none() {
            Some(Err(flclash_contracts::runtime::TunUnavailable::SystemIntegrationUnavailable))
        } else {
            Some(flclash_platform_windows::WindowsHelper.check_tun_package(&executable).await
                .map_err(|error| {
                    eprintln!("Cannot enable Windows TUN: {:?}, field {:?}", error.code, error.field);
                    flclash_contracts::runtime::TunUnavailable::SignedPackageRequired
                }))
        };
        Self::open_owned_with_dialogs(
            executable, owner, safe_mode, Arc::new(SystemProfileDialogs), true,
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
        native_login: bool,
        #[cfg(windows)] windows_proxy: Option<crate::sidecar::WindowsProxy>,
        #[cfg(windows)] windows_tun: Option<Result<(), flclash_contracts::runtime::TunUnavailable>>,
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
        let desktop = profiles.as_ref().map(|store| store.settings().map(|settings| settings.desktop))
            .transpose().map_err(|_| io::Error::other("Cannot load desktop settings"))?
            .unwrap_or_default();
        let startup_connection = desktop.auto_connect == Some(true) && (has_applied || !primary.sources.is_empty());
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
                    desktop_app_routes: !safe_mode
                        && cfg!(any(windows, target_os = "macos", target_os = "linux")),
                    system_proxy: core.supports_system_proxy(),
                    #[cfg(windows)]
                    tun: windows_tun.is_some_and(|result| result.is_ok()),
                    #[cfg(not(windows))]
                    tun: false,
                    #[cfg(windows)]
                    tun_unavailable: windows_tun.and_then(Result::err),
                    #[cfg(not(windows))]
                    tun_unavailable: None,
                    managed_per_app_vpn: false,
                    android_package_lists: false,
                    qr_image_import: cfg!(windows),
                    qr_camera_import: false,
                    subscription_link_copy: cfg!(windows),
                    subscription_qr_share: cfg!(windows),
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
            backup_export: Mutex::default(),
            startup_connection: AtomicBool::new(startup_connection),
            keep_running_on_close: AtomicBool::new(desktop.run_in_background.unwrap_or(true)),
            start_hidden: desktop.silent_start.unwrap_or(false),
            native_login,
            webdav_ops: Arc::default(),
            snippet_ops: Arc::default(),
            snippet_authorization: Mutex::default(),
            private_replay_key: uuid::Uuid::new_v4().into_bytes(),
            writes: Mutex::default(),
            probes: Semaphore::new(4),
            profile_previews: Arc::new(Semaphore::new(1)),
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
            let mut invalidated_apply = false;
            let updates_selection = matches!(
                action,
                ProfileAction::SetEnabled { .. }
                    | ProfileAction::Reorder { .. }
                    | ProfileAction::Delete { .. }
                    | ProfileAction::Refresh { .. }
                    | ProfileAction::RepairSubscription { .. }
                    | ProfileAction::SaveDraft { .. }
                    | ProfileAction::SaveRuleProviderFile { .. }
            );
            let reply = match action {
                ProfileAction::Import { items, label, age_identity } => {
                    let identity = age_identity.map(|identity| identity.into_secret());
                    if identity.as_ref().is_some_and(|secret| {
                        items.len() != 1
                            || secret.len() > MAX_AGE_IDENTITY_BYTES
                            || secret.trim().is_empty()
                    }) {
                        return Err(AppError {
                            field: Some("ageIdentity".into()),
                            ..AppError::new(ErrorCode::ValidationFailed)
                        });
                    }
                    let has_identity = identity.is_some();
                    let identity = RefCell::new(identity);
                    let outcomes = store.import_selecting_identity(id, items, label, &|index| {
                        if has_identity {
                            identity
                                .borrow_mut()
                                .take()
                                .map(ImportIdentity::New)
                                .ok_or(SourceAccessError::Invalid)
                        } else {
                            dialogs.select_identity(index)
                        }
                    })?;
                    ProfileWriteReply::Import {
                        results: outcomes.into_iter().map(Into::into).collect(),
                    }
                }
                ProfileAction::ImportLocalProxy { label, address, username, password } => {
                    let mut proxy = LocalProxy::from_address(label, &address, username)?;
                    proxy.password = password.map(|password| std::mem::take(&mut *password.into_secret()));
                    ProfileWriteReply::Import {
                        results: vec![store.import_local_proxy(id, proxy)?.into()],
                    }
                }
                ProfileAction::Refresh { ids } => {
                    RefreshOutcome::wire_reply(store.refresh_request_selecting_identity(
                        id,
                        ids,
                        Some(&|index| dialogs.select_identity(index)),
                    )?)
                }
                ProfileAction::RepairSubscription { id: profile, expected, url, identity } => {
                    let url = url.map(|value| value.into_secret());
                    let (pasted, use_file) = match identity {
                        Some(SubscriptionIdentityEdit::Paste { value }) => (Some(value.into_secret()), false),
                        Some(SubscriptionIdentityEdit::File {}) => (None, true),
                        None => (None, false),
                    };
                    if pasted.as_ref().is_some_and(|secret| secret.len() > MAX_AGE_IDENTITY_BYTES || secret.trim().is_empty()) {
                        return Err(AppError { field: Some("ageIdentity".into()), ..AppError::new(ErrorCode::ValidationFailed) });
                    }
                    let open_identity = || dialogs.select_identity(0);
                    let identity = if use_file {
                        Some(SubscriptionIdentityChange::File(&open_identity))
                    } else {
                        pasted.as_ref().map(|secret| SubscriptionIdentityChange::Paste(secret.trim()))
                    };
                    let repair = SubscriptionRepair {
                        id: &profile, expected: &expected, url: url.as_ref().map(|value| value.as_str()), identity,
                    };
                    ProfileWriteReply::RepairSubscription {
                        profile: store.repair_subscription(id, repair, || service.authorize_backup(viewer))?,
                    }
                }
                ProfileAction::SaveSubscriptionSchedule { expected, auto_update, interval_seconds } => {
                    ProfileWriteReply::SaveSubscriptionSchedule {
                        schedule: store.save_subscription_schedule(id, &expected, auto_update, interval_seconds)?,
                    }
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
                ProfileAction::Reorder { expected, ids } => store.reorder_request(id, &expected, &ids)?,
                ProfileAction::Delete { id: profile, expected } => {
                    let (reply, invalidated) = store.delete_request(id, profile, &expected)?;
                    invalidated_apply = invalidated && store.profile_boot_state()?.1.is_none();
                    reply
                }
                ProfileAction::Apply { expected, revision } => ProfileWriteReply::Apply {
                    receipt: apply_profile(&service, &store, id, &expected, &revision)?,
                },
                ProfileAction::PreviewScript { .. } | ProfileAction::PreviewSavedScript { .. } => {
                    unreachable!("preview has no draft transaction")
                }
            };
            if updates_selection {
                let (saved, _) = store.profile_config_revisions()?;
                if invalidated_apply {
                    service.host.invalidate_applied_profile_revision(saved);
                } else {
                    service.host.publish_saved_profile_revision(saved);
                }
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

    pub fn keeps_running_on_close(&self) -> bool {
        BACKGROUND_WINDOW_SUPPORTED && self.0.keep_running_on_close.load(Ordering::Acquire)
    }

    pub fn starts_hidden(&self) -> bool {
        BACKGROUND_WINDOW_SUPPORTED && self.0.start_hidden
    }

    pub fn admit_startup_connection(
        &self,
    ) -> Result<Option<impl Future<Output = Result<(), AppError>> + Send + 'static + use<>>, AppError> {
        if !self.0.startup_connection.swap(false, Ordering::AcqRel) {
            return Ok(None);
        }
        let start = self.0.host.admit_startup()?;
        Ok(Some(async move { start.await.map(|_| ()) }))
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
            .profile_previews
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
                application_rules: ApplicationRules::default(),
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

    #[cfg(windows)]
    pub fn windows_power_notifications(
        &self,
    ) -> std::io::Result<flclash_platform_windows::PowerNotifications> {
        let host = self.0.host.clone();
        let session_id = host.snapshot().cursor.session_id;
        flclash_platform_windows::PowerNotifications::register(move |sleeping| {
            host.observe(HostStateEvent::SleepChanged {
                session_id: session_id.clone(),
                sleeping,
            });
        })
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
    let (inputs, authored, needs_provider_payloads) =
        store.apply_candidate(revision, Default::default(), pending.live().is_some())?;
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

fn application_groups(store: &ProfileStore) -> Result<Vec<GroupRef>, AppError> {
    let mut result = Vec::new();
    for id in store.profile_list()?.enabled_ids {
        let draft = store.detail(&id)?.draft;
        if draft.format != ConfigFormat::Yaml {
            continue;
        }
        let document = if !draft.content.is_empty() {
            flclash_profile_codec::parse(&draft.content).ok()
        } else {
            store.config_source(&id).ok().flatten()
                .and_then(|source| flclash_profile_codec::parse(&source.content).ok())
        };
        if let Some(document) = document
            && let Some(groups) = document["proxy-groups"].as_array()
        {
            let mut names = HashSet::new();
            result.extend(groups.iter().filter_map(|group| {
                let name = group["name"].as_str()?;
                (!name.trim().is_empty() && names.insert(name))
                    .then(|| GroupRef { source_id: id.clone(), name: name.to_owned() })
            }));
        }
    }
    Ok(result)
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
        application_rules: ApplicationRules::default(),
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
                let _permit = self.0.profile_previews.try_acquire().map_err(|_| AppError {
                    field: Some("previewBusy".into()),
                    retryable: true,
                    ..AppError::new(ErrorCode::NetworkUnavailable)
                })?;
                let store = self.profiles()?;
                let inputs = blocking({
                    let id = id.clone();
                    let revision = revision.clone();
                    move || store.preview_candidate(&id, &revision)
                }).await?;
                let candidate = self.0.core.preview_profile(inputs).await?;
                require_authored_sources(&candidate, std::slice::from_ref(&id))?;
                let redacted_yaml = blocking(move || crate::profile_preview::redacted_yaml(candidate.compiled_content)).await?;
                self.0.require_regular_host()?;
                Ok(ReadReply::Profiles { reply: ProfileReadReply::Preview {
                    preview: ProfilePreview { id, revision, redacted_yaml, issues: candidate.issues },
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
                        ProfileQuery::Resources { id } => ProfileReadReply::Resources {
                            resources: store.profile_resources(&id)?,
                        },
                        _ => return Err(AppError::new(ErrorCode::UnsupportedConfig)),
                    };
                    Ok(ReadReply::Profiles { reply })
                })
                .await
            }
            ReadRequest::Settings { query: SettingsQuery::Get {} } => {
                let store = self.profiles()?;
                let service = self.0.clone();
                let permit = service.settings_write.clone().lock_owned().await;
                blocking(move || {
                    let _permit = permit;
                    service.require_regular_host()?;
                    let mut settings = store.settings()?;
                    if !BACKGROUND_WINDOW_SUPPORTED {
                        settings.desktop.run_in_background = None;
                        settings.desktop.silent_start = None;
                    }
                    if service.native_login {
                        settings.login_launch_status = login_launch::status();
                    }
                    settings.connection_shortcut_status = service
                        .connection_shortcut
                        .get()
                        .and_then(Weak::upgrade)
                        .map(|controller| controller.status());
                    Ok(ReadReply::Settings { settings })
                })
                .await
            }
            ReadRequest::Settings { query: SettingsQuery::ApplicationGroups {} } => {
                let store = self.profiles()?;
                if !self.0.host.snapshot().capabilities.desktop_app_routes {
                    return Err(AppError::new(ErrorCode::UnsupportedConfig));
                }
                let permit = self.0.profile_writes.clone().lock_owned().await;
                blocking(move || {
                    let _permit = permit;
                    Ok(ReadReply::ApplicationGroups { groups: application_groups(&store)? })
                })
                .await
            }
            ReadRequest::Settings { query: SettingsQuery::WebDav {} } => {
                let store = self.profiles()?;
                blocking(move || Ok(ReadReply::WebDav { account: store.webdav_account()? })).await
            }
            ReadRequest::Settings { query: SettingsQuery::SnippetAccount { provider } } => {
                let store = self.profiles()?;
                blocking(move || Ok(ReadReply::SnippetAccount {
                    provider, account: store.snippet_account(provider)?,
                    browser_authorization: DeviceConfig::configured(provider).is_some(),
                })).await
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

fn snippet_authorization_cancelled() -> AppError {
    snippet_error(ErrorCode::StaleSession, "snippetAuthorizationCancelled")
}

impl DesktopService {
    async fn write_for(
        &self,
        request: WriteRequest,
        viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        check_viewer(&self.0.host, viewer)?;
        #[cfg(windows)]
        if let WriteAction::Native { action: NativeAction::ShowSubscriptionQr { id } } = &request.action {
            let id = id.clone();
            let service = self.0.clone();
            return blocking(move || {
                service.authorize_backup(viewer)?;
                let link = service.subscription_share_link(&id)?;
                let png = crate::qr_image::encode_link(&link)?;
                service.authorize_backup(viewer)?;
                Ok(WriteReply::Native { reply: NativeReply::SubscriptionQr { id, png } })
            }).await;
        }
        #[cfg(windows)]
        if matches!(request.action, WriteAction::Native { action: NativeAction::ScanQrImage {} }) {
            self.0.require_regular_host()?;
            let service = self.0.clone();
            return blocking(move || {
                let path = service.dialogs.select_qr_image();
                check_viewer(&service.host, viewer)?;
                service.require_regular_host()?;
                let content = path.as_deref().map(crate::qr_image::read).transpose()?;
                check_viewer(&service.host, viewer)?;
                service.require_regular_host()?;
                Ok(WriteReply::Native { reply: NativeReply::Qr { content } })
            }).await;
        }
        if matches!(&request.action, WriteAction::Backup {
            action: BackupAction::SaveWebDav { .. } | BackupAction::RemoveWebDav { .. },
        }) {
            let WriteAction::Backup { action } = request.action else { unreachable!() };
            return self.0.clone().configure_webdav(request.request_id, action, viewer).await;
        }
        let oauth_action = matches!(&request.action, WriteAction::Backup {
            action: BackupAction::BeginSnippetAuthorization { .. } | BackupAction::OpenSnippetAuthorization { .. }
                | BackupAction::PollSnippetAuthorization { .. } | BackupAction::CancelSnippetAuthorization { .. },
        });
        let needs_regular_host = oauth_action || matches!(
            request.action,
            WriteAction::Backup {
                action: BackupAction::Preview { .. } | BackupAction::ExportLocal {}
                    | BackupAction::InspectWebDav { .. } | BackupAction::Export { .. }
                    | BackupAction::ConnectSnippet { .. } | BackupAction::DisconnectSnippet { .. }
                    | BackupAction::ListSnippets { .. } | BackupAction::UploadSnippet { .. }
                    | BackupAction::PreviewSnippet { .. }
            } | WriteAction::Settings {
                action: SettingsAction::SetLaunchAtLogin { .. } | SettingsAction::ConfirmReconnect { .. },
            } | WriteAction::Native {
                action: NativeAction::SelectFile {} | NativeAction::SelectScriptFile { .. }
                    | NativeAction::SelectRuleProviderFile { .. } | NativeAction::SelectApplication {}
                    | NativeAction::ExportProfile { .. } | NativeAction::CopySubscriptionLink { .. }
                    | NativeAction::CheckTunPackage {} | NativeAction::InstallTunPackage {}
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
            let changes_profile = patch.application_rules.is_some()
                || patch.network.as_ref().is_some_and(|network| network.overrides.is_some());
            let profile_write = if changes_profile {
                Some(service.profile_writes.clone().lock_owned().await)
            } else {
                None
            };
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
                if let Some(rules) = &patch.application_rules {
                    if !service.host.snapshot().capabilities.desktop_app_routes {
                        return Err(AppError::new(ErrorCode::UnsupportedConfig));
                    }
                    validate_application_rules(rules)?;
                }
                let desktop = patch.desktop.as_ref();
                let changes_close_policy = desktop.is_some_and(|settings| settings.run_in_background.is_some());
                let changes_startup_visibility = desktop.is_some_and(|settings| settings.silent_start.is_some());
                if !BACKGROUND_WINDOW_SUPPORTED && (changes_close_policy || changes_startup_visibility) {
                    return Err(AppError::new(ErrorCode::UnsupportedConfig));
                }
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
                if changes_close_policy {
                    let running = store.settings()?.desktop.run_in_background.unwrap_or(true);
                    service.keep_running_on_close.store(running, Ordering::Release);
                }
                if changes_profile {
                    service
                        .host
                        .publish_saved_profile_revision(store.profile_config_revisions()?.0);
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
        if !oauth_action && !matches!(
            action,
            WriteAction::Runtime {
                action: RuntimeAction::SetConnection { .. }
                    | RuntimeAction::StartWithSystemProxy {}
                    | RuntimeAction::RetryWithPort { .. }
                    | RuntimeAction::SetMode { .. }
                    | RuntimeAction::SelectNode { .. }
                    | RuntimeAction::TestDelay { .. }
            } | WriteAction::Backup {
                action: BackupAction::Preview { .. } | BackupAction::ExportLocal {}
                    | BackupAction::InspectWebDav { .. }
                    | BackupAction::Export { destination: BackupLocation::CloudAccount { .. }, .. }
                    | BackupAction::ConnectSnippet { .. } | BackupAction::DisconnectSnippet { .. }
                    | BackupAction::ListSnippets { .. } | BackupAction::UploadSnippet { .. }
                    | BackupAction::PreviewSnippet { .. }
            } | WriteAction::Settings {
                action: SettingsAction::SetLaunchAtLogin { .. } | SettingsAction::ConfirmReconnect { .. },
            } | WriteAction::Native {
                action: NativeAction::Exit {}
                    | NativeAction::SelectApplication {}
                    | NativeAction::SelectFile {}
                    | NativeAction::SelectScriptFile { .. }
                    | NativeAction::SelectRuleProviderFile { .. }
                    | NativeAction::ExportProfile { .. }
                    | NativeAction::CopySubscriptionLink { .. }
            } | WriteAction::Records {
                action: RecordAction::Close { .. }
                    | RecordAction::CloseAll {}
                    | RecordAction::ClearDns {}
                    | RecordAction::ExportLogs { .. }
            }
        ) {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        let fingerprint = if matches!(action, WriteAction::Backup {
            action: BackupAction::ConnectSnippet { .. } | BackupAction::UploadSnippet { .. } | BackupAction::PreviewSnippet { .. },
        }) {
            let bytes = Zeroizing::new(serde_json::to_vec(action)
                .map_err(|_| AppError::new(ErrorCode::ValidationFailed))?);
            let mut key = Hmac::<Sha256>::new_from_slice(&self.0.private_replay_key).expect("valid HMAC key");
            key.update(&bytes);
            Some(key.finalize().into_bytes().into())
        } else {
            None
        };
        let mut reply = {
            let mut writes = self.0.writes.lock().unwrap();
            if let Some(entry) = writes.iter().find(|entry| entry.id == request.request_id) {
                match &entry.replay {
                    WriteReplay::Action {
                        action: previous,
                        result,
                    } if previous.matches(action, fingerprint) => result.clone(),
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
                let id = request.request_id.clone();
                writes.push_back(WriteEntry {
                    id: request.request_id,
                    replay: WriteReplay::Action {
                        action: fingerprint.map(ReplayAction::Private)
                            .unwrap_or_else(|| ReplayAction::Plain(action.clone())),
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
                        None if matches!(
                            request.action,
                            WriteAction::Backup { action: BackupAction::Preview { .. } }
                        ) => {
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
                            service.clone().preview_backup(source, scope, policy, viewer).await
                        }
                        None => match request.action {
                            WriteAction::Native { action: NativeAction::SelectApplication {} } => {
                                service.select_application(viewer).await
                            }
                            WriteAction::Native { action: NativeAction::ExportProfile { id, expected } } => {
                                service.clone().export_profile(id, expected, viewer).await
                            }
                            #[cfg(windows)]
                            WriteAction::Native { action: NativeAction::CopySubscriptionLink { id } } => {
                                service.clone().copy_subscription_link(id, viewer).await
                            }
                            #[cfg(windows)]
                            WriteAction::Native { action: action @ (
                                NativeAction::CheckTunPackage {} | NativeAction::InstallTunPackage {}
                            ) } => service.tun_package(action, viewer).await,
                            WriteAction::Settings {
                                action: SettingsAction::SetLaunchAtLogin { enabled },
                            } => service.clone().set_launch_at_login(viewer, enabled).await,
                            WriteAction::Settings {
                                action: SettingsAction::ConfirmReconnect { revision },
                            } => service.confirm_tun_reconnect(id, revision, viewer, live).await,
                            WriteAction::Backup { action: BackupAction::ExportLocal {} } => {
                                service.clone().export_local_backup(viewer).await
                            }
                            WriteAction::Backup { action: BackupAction::InspectWebDav { account } } => {
                                service.clone().inspect_webdav(account, viewer).await
                            }
                            WriteAction::Backup { action: BackupAction::Export {
                                destination: BackupLocation::CloudAccount { account_id }, expected_etag,
                            } } => service.clone().export_webdav(account_id, expected_etag, viewer).await,
                            WriteAction::Backup { action: action @ (
                                BackupAction::ConnectSnippet { .. } | BackupAction::DisconnectSnippet { .. }
                                | BackupAction::ListSnippets { .. } | BackupAction::UploadSnippet { .. }
                                | BackupAction::PreviewSnippet { .. }
                            ) } => service.clone().write_snippet(id, action, viewer).await,
                            WriteAction::Backup { action } if oauth_action => {
                                service.clone().write_snippet_authorization(id, action, viewer).await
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
    async fn select_application(self: Arc<Self>, viewer: Option<AttachmentCredential>) -> WriteResult {
        blocking(move || {
            check_viewer(&self.host, viewer)?;
            self.require_regular_host()?;
            if !self.host.snapshot().capabilities.desktop_app_routes {
                return Err(AppError::new(ErrorCode::UnsupportedConfig));
            }
            let selection = self.dialogs.select_application();
            check_viewer(&self.host, viewer)?;
            self.require_regular_host()?;
            let application_id = selection
                .map(|path| {
                    path.to_str()
                        .filter(|id| {
                            path.is_absolute()
                                && path.is_file()
                                && id.len() <= 1024
                                && id.trim() == *id
                                && !id.chars().any(char::is_control)
                        })
                        .map(str::to_owned)
                        .ok_or_else(|| AppError {
                            field: Some("applicationRules.application".into()),
                            ..AppError::new(ErrorCode::ValidationFailed)
                        })
                })
                .transpose()?;
            Ok(WriteReply::Native { reply: NativeReply::Application { application_id } })
        })
        .await
    }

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

    async fn set_launch_at_login(
        self: Arc<Self>,
        viewer: Option<AttachmentCredential>,
        enabled: bool,
    ) -> WriteResult {
        if !self.native_login {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        let permit = self.settings_write.clone().lock_owned().await;
        blocking(move || {
            let _permit = permit;
            check_viewer(&self.host, viewer)?;
            self.require_regular_host()?;
            if !self.host.allows_background_refresh() {
                return Err(AppError::new(ErrorCode::StaleSession));
            }
            let status = login_launch::set_enabled(enabled)?;
            Ok(WriteReply::Settings {
                reply: SettingsWriteReply::SetLaunchAtLogin { status },
            })
        })
        .await
    }

    fn stop_scheduler(&self) {
        if let Some(scheduler) = &self.scheduler {
            scheduler.stop();
        }
    }

    #[cfg(windows)]
    async fn tun_package(
        self: Arc<Self>,
        action: NativeAction,
        viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        use flclash_contracts::runtime::TunUnavailable;

        let authorize = move || {
            check_viewer(&self.host, viewer)?;
            self.require_regular_host()?;
            if self.host.snapshot().capabilities.tun_unavailable != Some(TunUnavailable::SignedPackageRequired) {
                return Err(AppError::new(ErrorCode::UnsupportedConfig));
            }
            Ok(())
        };
        authorize()?;
        let status = if matches!(action, NativeAction::InstallTunPackage {}) {
            crate::windows_tun::setup::install(authorize).await?
        } else {
            let status = crate::windows_tun::setup::status().await?;
            authorize()?;
            status
        };
        Ok(WriteReply::Native { reply: NativeReply::TunPackage { status } })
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

    async fn configure_webdav(
        self: Arc<Self>, request: RequestId, action: BackupAction, viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        let operation = self.webdav_ops.clone().lock_owned().await;
        blocking(move || {
            let _operation = operation;
            self.authorize_backup(viewer)?;
            let store = self.profiles.as_ref().ok_or_else(diagnostic_mode_error)?;
            let account = match action {
                BackupAction::SaveWebDav { input } => Some(store.save_webdav(request, &input)?),
                BackupAction::RemoveWebDav { account } => {
                    store.remove_webdav(request, &account)?;
                    None
                }
                _ => unreachable!(),
            };
            Ok(WriteReply::Backup { reply: BackupReply::WebDavAccount { account } })
        }).await
    }

    fn authorize_backup(&self, viewer: Option<AttachmentCredential>) -> Result<(), AppError> {
        check_viewer(&self.host, viewer)?;
        self.require_regular_host()?;
        if self.host.is_closed() {
            return Err(AppError::new(ErrorCode::StaleSession));
        }
        Ok(())
    }

    async fn write_snippet(
        self: Arc<Self>, id: RequestId, action: BackupAction, viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        let _operation = self.snippet_ops.lock().await;
        self.authorize_backup(viewer)?;
        let store = self.profiles.clone().ok_or_else(diagnostic_mode_error)?;
        let reply = match action {
            BackupAction::ConnectSnippet { provider, expected, token } => {
                let raw_token = Zeroizing::new(token.0);
                let token = Zeroizing::new(raw_token.trim().to_owned());
                let client = SnippetClient::new(provider, token.clone())?;
                let user = client.identity().await?;
                self.authorize_backup(viewer)?;
                let account = blocking(move || {
                    store.save_snippet_account(id, provider, expected, user.id, user.login, &token)
                }).await?;
                BackupReply::SnippetAccount { provider, account: Some(account) }
            }
            BackupAction::DisconnectSnippet { provider, account } => {
                blocking(move || store.remove_snippet_account(id, provider, &account)).await?;
                BackupReply::SnippetAccount { provider, account: None }
            }
            BackupAction::ListSnippets { account } => {
                let (client, owner) = self.open_snippet(&account, viewer).await?;
                let backups = client.list(owner).await?;
                self.authorize_backup(viewer)?;
                BackupReply::Snippets { account, backups }
            }
            BackupAction::UploadSnippet { account, target, password, merge } => {
                let password = Zeroizing::new(password.0);
                if !(12..=1024).contains(&password.chars().count()) {
                    return Err(snippet_error(ErrorCode::ValidationFailed, "snippetPassword"));
                }
                if merge && target.is_none() {
                    return Err(snippet_error(ErrorCode::ValidationFailed, "snippetBackupMissing"));
                }
                let (client, owner) = self.open_snippet(&account, viewer).await?;
                let (archive, written_profiles, issues) = blocking(move || {
                    let mut archive = Vec::new();
                    let (count, issues) = store.write_snippet_backup(&mut archive)?;
                    Ok((archive, count, issues))
                }).await?;
                let (archive, written_profiles, expected) = if let Some(selected) = target.as_ref().filter(|_| merge) {
                    let (remote, expected) = client.download(owner, selected, password.clone()).await?;
                    let (merged, count) = blocking(move || {
                        let local = Zeroizing::new(archive);
                        let remote = Zeroizing::new(remote);
                        let mut merged = Vec::new();
                        let count = merge_snippet_backups(local.as_slice(), remote.as_slice(), &mut merged)?;
                        Ok((merged, count))
                    }).await?;
                    (merged, count, Some(expected))
                } else {
                    (archive, written_profiles, None)
                };
                self.authorize_backup(viewer)?;
                let backup = client.upload(owner, target.as_ref(), archive, password, expected.as_ref()).await?;
                BackupReply::SnippetUploaded { receipt: SnippetUploadReceipt { account, backup, written_profiles, issues } }
            }
            BackupAction::PreviewSnippet { account, backup, password, scope, policy } => {
                let password = Zeroizing::new(password.0);
                validate_restore_scope(&scope, policy)?;
                if !(1..=1024).contains(&password.chars().count()) {
                    return Err(snippet_error(ErrorCode::ValidationFailed, "snippetPassword"));
                }
                let (client, owner) = self.open_snippet(&account, viewer).await?;
                let (bytes, _) = client.download(owner, &backup, password).await?;
                return self.clone().preview_archive(bytes, scope, policy, viewer).await;
            }
            _ => unreachable!(),
        };
        Ok(WriteReply::Backup { reply })
    }

    fn read_snippet_authorization(
        &self, id: &RequestId, provider: SnippetProvider, viewer: Option<AttachmentCredential>,
    ) -> Result<Arc<BrowserAuthorization>, AppError> {
        self.authorize_backup(viewer)?;
        self.snippet_authorization.lock().unwrap().as_ref()
            .filter(|active| &active.id == id && active.provider == provider && active.viewer == viewer)
            .cloned().ok_or_else(snippet_authorization_cancelled)
    }

    fn clear_snippet_authorization(
        &self, id: &RequestId, provider: SnippetProvider, viewer: Option<AttachmentCredential>,
    ) {
        let mut current = self.snippet_authorization.lock().unwrap();
        if current.as_ref().is_some_and(|active| &active.id == id && active.provider == provider && active.viewer == viewer) {
            current.take();
        }
    }

    async fn write_snippet_authorization(
        self: Arc<Self>, request: RequestId, action: BackupAction, viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        self.authorize_backup(viewer)?;
        match action {
            BackupAction::BeginSnippetAuthorization { provider, expected } => {
                let _begin = self.snippet_ops.lock().await;
                let config = DeviceConfig::configured(provider)
                    .ok_or_else(|| snippet_error(ErrorCode::UnsupportedConfig, "snippetAuthorizationConfiguration"))?;
                let grant = config.begin().await?;
                self.authorize_backup(viewer)?;
                let active = BrowserAuthorization {
                    id: request, provider, expected, viewer,
                    browser: grant.browser_url().clone(), grant: tokio::sync::Mutex::new(grant),
                };
                let challenge = active.challenge(&active.grant.try_lock().expect("unshared authorization"))?;
                *self.snippet_authorization.lock().unwrap() = Some(Arc::new(active));
                Ok(challenge)
            }
            BackupAction::OpenSnippetAuthorization { provider, authorization } => {
                let active = self.read_snippet_authorization(&authorization, provider, viewer)?;
                blocking(move || {
                    self.read_snippet_authorization(&authorization, provider, viewer)?;
                    open::that_detached(active.browser.as_str())
                        .map_err(|_| snippet_error(ErrorCode::PermissionDenied, "snippetAuthorizationBrowser"))?;
                    Ok(WriteReply::Backup { reply: BackupReply::SnippetAuthorizationAck { authorization } })
                }).await
            }
            BackupAction::CancelSnippetAuthorization { provider, authorization } => {
                self.clear_snippet_authorization(&authorization, provider, viewer);
                Ok(WriteReply::Backup { reply: BackupReply::SnippetAuthorizationAck { authorization } })
            }
            BackupAction::PollSnippetAuthorization { provider, authorization } => {
                let active = self.read_snippet_authorization(&authorization, provider, viewer)?;
                let mut grant = active.grant.lock().await;
                self.read_snippet_authorization(&authorization, provider, viewer)?;
                match grant.poll().await {
                    Ok(PollResult::Pending) => {
                        self.read_snippet_authorization(&authorization, provider, viewer)?;
                        active.challenge(&grant)
                    }
                    Ok(PollResult::Authorized(session)) => {
                        let result = self.clone().finish_snippet_authorization(request, &active, session).await;
                        if result.is_err() {
                            self.clear_snippet_authorization(&authorization, provider, viewer);
                        }
                        result
                    }
                    Err(error) => {
                        self.clear_snippet_authorization(&authorization, provider, viewer);
                        Err(error)
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    async fn finish_snippet_authorization(
        self: Arc<Self>, request: RequestId, active: &BrowserAuthorization, session: StoredSession,
    ) -> WriteResult {
        let provider = active.provider;
        let viewer = active.viewer;
        let id = active.id.clone();
        let expected = active.expected.clone();
        self.read_snippet_authorization(&id, provider, viewer)?;
        let client = SnippetClient::new(provider, Zeroizing::new(session.access_token().to_owned()))?;
        let user = client.identity().await?;
        let token = session.encode()?;
        let operation = self.snippet_ops.clone().lock_owned().await;
        blocking(move || {
            let _operation = operation;
            self.authorize_backup(viewer)?;
            let mut current = self.snippet_authorization.lock().unwrap();
            if !current.as_ref().is_some_and(|active| active.id == id && active.provider == provider && active.viewer == viewer) {
                return Err(snippet_authorization_cancelled());
            }
            let store = self.profiles.as_ref().ok_or_else(diagnostic_mode_error)?;
            let account = store.save_snippet_account(request, provider, expected, user.id, user.login, &token)?;
            current.take();
            Ok(WriteReply::Backup { reply: BackupReply::SnippetAccount { provider, account: Some(account) } })
        }).await
    }

    async fn open_snippet(&self, account: &CloudAccountId, viewer: Option<AttachmentCredential>) -> Result<(SnippetClient, u64), AppError> {
        let store = self.profiles.clone().ok_or_else(diagnostic_mode_error)?;
        let store_for_read = store.clone();
        let id = account.clone();
        let (account, owner, token) = blocking(move || store_for_read.snippet_connection(&id)).await?;
        let session = StoredSession::decode(token)?;
        if !session.needs_refresh() {
            return Ok((SnippetClient::new(account.provider, Zeroizing::new(session.access_token().to_owned()))?, owner));
        }
        let config = DeviceConfig::configured(account.provider).ok_or_else(crate::snippet_oauth::expired)?;
        let refreshed = config.refresh(&session).await?;
        let client = SnippetClient::new(account.provider, Zeroizing::new(refreshed.access_token().to_owned()))?;
        if client.identity().await?.id != owner {
            return Err(snippet_error(ErrorCode::PermissionDenied, "snippetAccount"));
        }
        self.authorize_backup(viewer)?;
        let encoded = refreshed.encode()?;
        blocking(move || store.update_snippet_token(&account.id, &encoded)).await?;
        Ok((client, owner))
    }

    async fn open_webdav(&self, account: CloudAccountId, viewer: Option<AttachmentCredential>) -> Result<WebDav, AppError> {
        self.authorize_backup(viewer)?;
        let store = self.profiles.clone().ok_or_else(diagnostic_mode_error)?;
        blocking(move || {
            let (binding, password) = store.webdav_connection(&account)?;
            WebDav::new(binding, password)
        }).await
    }

    async fn inspect_webdav(self: Arc<Self>, account: CloudAccountId, viewer: Option<AttachmentCredential>) -> WriteResult {
        let _operation = self.webdav_ops.lock().await;
        let webdav = self.open_webdav(account.clone(), viewer).await?;
        let file = webdav.inspect().await?;
        self.authorize_backup(viewer)?;
        Ok(WriteReply::Backup { reply: BackupReply::WebDavStatus { account, file } })
    }

    async fn export_webdav(
        self: Arc<Self>, account: CloudAccountId, etag: Option<String>, viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        let _operation = self.webdav_ops.lock().await;
        let webdav = self.open_webdav(account.clone(), viewer).await?;
        let store = self.profiles.clone().ok_or_else(diagnostic_mode_error)?;
        let (bytes, written_profiles, issues) = blocking(move || {
            let mut output = Cursor::new(Vec::new());
            let (count, issues) = store.write_local_backup(&mut output)?;
            Ok((output.into_inner(), count, issues))
        }).await?;
        self.authorize_backup(viewer)?;
        webdav.upload(bytes, etag.as_deref()).await?;
        Ok(WriteReply::Backup { reply: BackupReply::Export { receipt: ExportReceipt {
            destination: BackupLocation::CloudAccount { account_id: account }, written_profiles, issues,
        } } })
    }

    async fn preview_backup(
        self: Arc<Self>, source: BackupLocation, scope: RestoreScope, policy: ConflictPolicy, viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        self.authorize_backup(viewer)?;
        validate_restore_scope(&scope, policy)?;
        match source {
            BackupLocation::LocalFile { grant } => self.preview_from(scope, policy, viewer, move |service, profiles| {
                service.profile_io.stage_legacy(&grant, profile_codec(), profiles)
            }).await,
            BackupLocation::CloudAccount { account_id } => {
                let _operation = self.webdav_ops.clone().lock_owned().await;
                let webdav = self.open_webdav(account_id, viewer).await?;
                let bytes = webdav.download().await?;
                self.preview_archive(bytes, scope, policy, viewer).await
            }
        }
    }

    async fn preview_archive(
        self: Arc<Self>, bytes: Vec<u8>, scope: RestoreScope, policy: ConflictPolicy,
        viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        let bytes = Zeroizing::new(bytes);
        self.preview_from(scope, policy, viewer, move |_, profiles| {
            let archive = LegacyArchive::read_selected(Cursor::new(bytes.as_slice()), profiles)?;
            if profiles {
                LegacyAgeMigration::stage_archive(&archive, profile_codec())
            } else {
                LegacyAgeMigration::stage_archive_settings(&archive)
            }
        }).await
    }

    async fn preview_from(
        self: Arc<Self>, scope: RestoreScope, policy: ConflictPolicy, viewer: Option<AttachmentCredential>,
        stage: impl FnOnce(&Service, bool) -> Result<LegacyAgeMigration, AppError> + Send + 'static,
    ) -> WriteResult {
        let permit = self.profile_writes.clone().lock_owned().await;
        blocking(move || {
            let _permit = permit;
            self.authorize_backup(viewer)?;
            let store = self.profiles.as_ref().ok_or_else(diagnostic_mode_error)?;
            let include_profiles = scope.profiles;
            let preview = self.restores.preview(store, scope, policy, || stage(&self, include_profiles))?;
            Ok(WriteReply::Backup { reply: BackupReply::Preview { preview } })
        }).await
    }

    #[cfg(windows)]
    fn subscription_share_link(&self, id: &ProfileId) -> Result<Zeroizing<String>, AppError> {
        let store = self.profiles.as_ref().ok_or_else(diagnostic_mode_error)?;
        store.share_url(id)?.map(Zeroizing::new)
            .ok_or_else(|| AppError::new(ErrorCode::ValidationFailed))
    }

    #[cfg(windows)]
    async fn copy_subscription_link(
        self: Arc<Self>, id: ProfileId, viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        blocking(move || {
            self.authorize_backup(viewer)?;
            let link = self.subscription_share_link(&id)?;
            self.authorize_backup(viewer)?;
            self.dialogs.copy_subscription_link(&link)?;
            Ok(WriteReply::Native { reply: NativeReply::SubscriptionLinkCopied { id } })
        }).await
    }

    async fn export_profile(
        self: Arc<Self>, id: ProfileId, expected: ProfileRevision, viewer: Option<AttachmentCredential>,
    ) -> WriteResult {
        blocking(move || {
            let authorize = || self.authorize_backup(viewer);
            authorize()?;
            let store = self.profiles.as_ref().ok_or_else(diagnostic_mode_error)?;
            let (label, extension, bytes) = store.export_profile(&id, &expected)?;
            let safe_label: String = label.chars().take(64).map(|ch| match ch {
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
                _ => ch,
            }).collect();
            let label = safe_label.trim_end_matches([' ', '.']);
            let name = format!("FlClashX-{label}.{extension}");
            let destination = self.dialogs.select_profile_export(&name, extension);
            authorize()?;
            let Some(destination) = destination else {
                return Ok(WriteReply::Native { reply: NativeReply::ProfileExported { id, saved: false } });
            };
            let destination_error = || AppError {
                field: Some("profileExportDestination".into()),
                ..AppError::new(ErrorCode::PermissionDenied)
            };
            let parent = destination.parent()
                .filter(|_| destination.is_absolute() && destination.extension().and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(extension)))
                .ok_or_else(destination_error)?;
            let mut output = tempfile::NamedTempFile::new_in(parent).map_err(|_| destination_error())?;
            output.write_all(&bytes).map_err(|_| destination_error())?;
            output.as_file().sync_all().map_err(|_| destination_error())?;
            authorize()?;
            output.persist(destination).map_err(|_| destination_error())?;
            Ok(WriteReply::Native { reply: NativeReply::ProfileExported { id, saved: true } })
        }).await
    }

    async fn export_local_backup(self: Arc<Self>, viewer: Option<AttachmentCredential>) -> WriteResult {
        blocking(move || {
            let _export = self.backup_export.try_lock()
                .map_err(|_| AppError::new(ErrorCode::PermissionDenied))?;
            let authorize = || self.authorize_backup(viewer);
            authorize()?;
            let store = self.profiles.as_ref().ok_or_else(diagnostic_mode_error)?;
            let path = self.dialogs.select_backup_export();
            authorize()?;
            let Some(path) = path else {
                return Ok(WriteReply::Backup { reply: BackupReply::ExportCancelled {} });
            };
            let destination_error = || AppError {
                field: Some("backupDestination".into()),
                ..AppError::new(ErrorCode::PermissionDenied)
            };
            let parent = path
                .parent()
                .filter(|_| path.is_absolute() && path.extension().and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("zip")))
                .ok_or_else(destination_error)?;
            let mut output = tempfile::NamedTempFile::new_in(parent).map_err(|_| destination_error())?;
            let (written_profiles, issues) = store.write_local_backup(output.as_file_mut())?;
            output.as_file().sync_all().map_err(|_| destination_error())?;
            authorize()?;
            output.persist(path).map_err(|_| destination_error())?;
            Ok(WriteReply::Backup {
                reply: BackupReply::Export { receipt: ExportReceipt {
                    destination: BackupLocation::LocalFile { grant: FileGrant(uuid::Uuid::new_v4()) },
                    written_profiles,
                    issues,
                } },
            })
        })
        .await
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
