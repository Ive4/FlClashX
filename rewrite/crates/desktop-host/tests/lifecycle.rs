use async_trait::async_trait;
use flclash_contracts::{
    config::{ApplyEffect, ApplyReceipt, ProfileInputs},
    model::{AppError, ByteCount, ErrorCode, GroupRef, Mode, NodeRef, RequestId, Sequence, SessionId},
    ports::{
        CorePort, PreparedConfig, TakeoverIntent, TakeoverPort, TakeoverReport,
        TakeoverRequirements,
    },
    runtime::{
        Capabilities, CoreObservation, CoreSnapshot, CoreStatus, CursorDecision, IntentDisposition,
        RuntimePhase, TakeoverState, TakeoverStatus, TrafficSummary,
    },
};
use flclash_desktop_host::{
    AppliedProfileSource, BootConfig, CommandLauncher, DesktopHost, HostIntent, HostReceipt, HostStateEvent,
    PermissionPort, ProcessHandle, ProcessLauncher, ProcessTiming,
    ipc::{IpcReply, IpcRequest, IpcServer, LocalEndpoint, MAX_FRAME_BYTES},
};
use std::{
    future::Future,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::sync::{Notify, Semaphore};
use uuid::Uuid;

const TICK: Duration = Duration::from_millis(10);

#[derive(Default)]
struct Gate {
    entered: Notify,
    release: Notify,
}

impl Gate {
    async fn pause(&self) {
        self.entered.notify_one();
        self.release.notified().await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoreStep {
    BeforeSnapshot,
    Prepare,
    Activate,
    AfterSnapshot,
}

struct FixtureCore {
    revision: Mutex<Option<flclash_contracts::model::ProfileRevision>>,
    reject_primary: bool,
    deny_tun: AtomicBool,
    attempts: AtomicU32,
    stall_at: Mutex<Option<CoreStep>>,
    gate: Gate,
    selected_nodes: Mutex<Vec<NodeRef>>,
}

impl FixtureCore {
    async fn pause_at(&self, step: CoreStep) {
        let pause = {
            let mut next = self.stall_at.lock().unwrap();
            if *next == Some(step) {
                next.take();
                true
            } else {
                false
            }
        };
        if pause {
            self.gate.pause().await;
        }
    }
}

#[async_trait]
impl CorePort for FixtureCore {
    async fn prepare(&self, inputs: ProfileInputs) -> Result<PreparedConfig, AppError> {
        self.pause_at(CoreStep::Prepare).await;
        self.attempts.fetch_add(1, Relaxed);
        if self.deny_tun.load(Relaxed) {
            return Err(AppError {
                field: Some("tun".into()),
                ..AppError::new(ErrorCode::PermissionDenied)
            });
        }
        if self.reject_primary && inputs.base_revision.0 != "1" {
            return Err(AppError::new(ErrorCode::ValidationFailed));
        }
        Ok(PreparedConfig {
            revision: inputs.base_revision,
            primary_profile: inputs.enabled_ids[0].clone(),
            active_source_ids: inputs.enabled_ids,
            match_fallback_source: None,
            compiled_content: String::new(),
            issues: Vec::new(),
        })
    }

    async fn activate(
        &self,
        expected: Option<flclash_contracts::model::ProfileRevision>,
        candidate: PreparedConfig,
    ) -> Result<ApplyReceipt, AppError> {
        self.pause_at(CoreStep::Activate).await;
        let mut revision = self.revision.lock().unwrap();
        assert_eq!(*revision, expected);
        *revision = Some(candidate.revision.clone());
        Ok(ApplyReceipt {
            saved_revision: candidate.revision,
            running_revision: revision.clone(),
            active_source_ids: candidate.active_source_ids,
            issues: Vec::new(),
            effect: ApplyEffect::Reload,
        })
    }

    async fn snapshot(&self) -> Result<CoreSnapshot, AppError> {
        let revision = self.revision.lock().unwrap().clone();
        self.pause_at(if revision.is_some() {
            CoreStep::AfterSnapshot
        } else {
            CoreStep::BeforeSnapshot
        })
        .await;
        let selected_nodes = self.selected_nodes.lock().unwrap().clone();
        let zero = ByteCount("0".into());
        Ok(CoreSnapshot {
            observation: CoreObservation {
                status: if revision.is_some() {
                    CoreStatus::Ready
                } else {
                    CoreStatus::Stopped
                },
                mode: Mode::Rule,
                node_count: selected_nodes.len().try_into().unwrap(),
                selected_nodes,
                traffic: TrafficSummary {
                    upload_bytes: zero.clone(),
                    download_bytes: zero.clone(),
                    upload_rate: zero.clone(),
                    download_rate: zero,
                },
            },
            running_revision: revision,
        })
    }
}

struct Permission {
    entered: Notify,
    reply: Semaphore,
    denied: AtomicBool,
    approved: Mutex<Option<(SessionId, Sequence, TakeoverRequirements)>>,
}

#[async_trait]
impl PermissionPort for Permission {
    async fn authorize(&self, intent: &TakeoverIntent) -> Result<(), AppError> {
        self.entered.notify_one();
        self.reply.acquire().await.unwrap().forget();
        if self.denied.load(Relaxed) {
            Err(AppError::new(ErrorCode::PermissionDenied))
        } else {
            *self.approved.lock().unwrap() = Some((
                intent.session_id.clone(),
                intent.sequence.clone(),
                intent.desired,
            ));
            Ok(())
        }
    }
}

#[derive(Default)]
struct Takeover {
    enabled: AtomicBool,
    fail_next_enable: AtomicBool,
    failed_restores_remaining: AtomicU32,
    pause_after_enable: AtomicBool,
    after_enable: Gate,
    starts: AtomicU32,
    reconciles: AtomicU32,
    stall_at: Mutex<Option<bool>>,
    gate: Gate,
}

#[async_trait]
impl TakeoverPort for Takeover {
    async fn reconcile(&self, intent: TakeoverIntent) -> Result<TakeoverReport, AppError> {
        self.reconciles.fetch_add(1, Relaxed);
        let pause = {
            let mut next = self.stall_at.lock().unwrap();
            if *next == Some(intent.desired.system_proxy) {
                next.take();
                true
            } else {
                false
            }
        };
        if pause {
            self.gate.pause().await;
        }
        if intent.desired == TakeoverRequirements::default()
            && self
                .failed_restores_remaining
                .try_update(Relaxed, Relaxed, |remaining| remaining.checked_sub(1))
                .is_ok()
        {
            return Err(AppError::new(ErrorCode::NetworkUnavailable));
        }
        let failed = intent.desired.system_proxy && self.fail_next_enable.swap(false, Relaxed);
        let system_proxy = intent.desired.system_proxy && !failed;
        let was_enabled = self.enabled.swap(system_proxy, Relaxed);
        if system_proxy && !was_enabled {
            self.starts.fetch_add(1, Relaxed);
        }
        if system_proxy && self.pause_after_enable.swap(false, Relaxed) {
            self.after_enable.pause().await;
        }
        let status = |on| {
            if on {
                TakeoverStatus::On
            } else {
                TakeoverStatus::Off
            }
        };
        Ok(TakeoverReport {
            session_id: intent.session_id,
            sequence: intent.sequence,
            status: TakeoverState {
                local_listener: status(intent.desired.local_listener),
                system_proxy: if failed {
                    TakeoverStatus::Failed
                } else {
                    status(system_proxy)
                },
                tun: status(intent.desired.tun),
                vpn: status(intent.desired.vpn),
                vpn_http_proxy: status(intent.desired.vpn_http_proxy),
            },
            issues: Vec::new(),
        })
    }
}

#[derive(Default)]
struct Processes {
    spawned: AtomicU32,
    may_exit: AtomicBool,
    exited: AtomicBool,
    consume_exit_signal: AtomicBool,
    probe_error: AtomicBool,
    termination_attempts: AtomicU32,
    launch: Mutex<Option<(SessionId, Sequence, TakeoverRequirements)>>,
    launch_gate: Mutex<Option<Arc<Gate>>>,
}

#[async_trait]
impl ProcessLauncher for ArcFixtureLauncher {
    async fn spawn(&self, intent: &TakeoverIntent) -> io::Result<Box<dyn ProcessHandle>> {
        let gate = self.0.launch_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.pause().await;
        }
        *self.0.launch.lock().unwrap() = Some((
            intent.session_id.clone(),
            intent.sequence.clone(),
            intent.desired,
        ));
        self.0.exited.store(false, Relaxed);
        let pid = self.0.spawned.fetch_add(1, Relaxed) + 1;
        Ok(Box::new(FixtureHandle(pid, Arc::clone(&self.0))))
    }
}

struct ArcFixtureLauncher(Arc<Processes>);
struct FixtureHandle(u32, Arc<Processes>);

#[tokio::test(start_paused = true)]
async fn stop_supersedes_a_pending_tun_process_launch() {
    let mut config = boot();
    config.takeover.tun = true;
    config.capabilities.tun = true;
    let f = fixture(config, 2, false);
    let gate = Arc::new(Gate::default());
    *f.processes.launch_gate.lock().unwrap() = Some(gate.clone());
    let host = f.host.clone();
    let start = tokio::spawn(async move { host.request(id(1), HostIntent::Start).await });
    gate.entered.notified().await;

    f.host.request(id(2), HostIntent::Stop).await.unwrap();
    assert_eq!(start.await.unwrap().unwrap().disposition, IntentDisposition::Superseded);
    gate.release.notify_one();
    assert!(f.host.process_lease().is_none());
    assert_eq!(f.processes.spawned.load(Relaxed), 0);
    assert_eq!(f.host.snapshot().state.takeover.tun, TakeoverStatus::Off);

    f.host.request(id(3), HostIntent::Start).await.unwrap();
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    assert_eq!(f.host.snapshot().state.takeover.tun, TakeoverStatus::On);
    f.host.request(id(4), HostIntent::Stop).await.unwrap();
}

impl ProcessHandle for FixtureHandle {
    fn pid(&self) -> u32 {
        self.0
    }

    fn try_exited(&mut self) -> io::Result<bool> {
        if self.1.probe_error.load(Relaxed) {
            return Err(io::Error::other("child status unavailable"));
        }
        Ok(if self.1.consume_exit_signal.load(Relaxed) {
            self.1.exited.swap(false, Relaxed)
        } else {
            self.1.exited.load(Relaxed)
        })
    }

    fn terminate(&mut self) -> io::Result<()> {
        self.1.termination_attempts.fetch_add(1, Relaxed);
        if self.1.may_exit.load(Relaxed) {
            self.1.exited.store(true, Relaxed);
        }
        Ok(())
    }
}

struct Fixture {
    host: DesktopHost,
    permission: Arc<Permission>,
    takeover: Arc<Takeover>,
    processes: Arc<Processes>,
    core: Arc<FixtureCore>,
}

fn profile() -> ProfileInputs {
    serde_json::from_str(include_str!("../../../fixtures/v1/profiles.json")).unwrap()
}

fn boot() -> BootConfig {
    BootConfig {
        primary: profile(),
        last_known_good: None,
        safe_mode: false,
        takeover: TakeoverRequirements {
            local_listener: true,
            system_proxy: true,
            ..Default::default()
        },
        capabilities: Capabilities {
            desktop_app_routes: false,
            system_proxy: true,
            tun: false,
            tun_unavailable: None,
            managed_per_app_vpn: false,
            android_package_lists: false,
            qr_image_import: false,
            subscription_link_copy: false,
            subscription_qr_share: false,
            qr_camera_import: false,
            background_controls: false,
        },
    }
}

fn fixture(config: BootConfig, permission_grants: usize, reject_primary: bool) -> Fixture {
    fixture_with_profiles(config, permission_grants, reject_primary, None)
}

fn fixture_with_profiles(
    config: BootConfig,
    permission_grants: usize,
    reject_primary: bool,
    profiles: Option<Arc<dyn AppliedProfileSource>>,
) -> Fixture {
    let core = Arc::new(FixtureCore {
        revision: Mutex::new(None),
        reject_primary,
        deny_tun: AtomicBool::new(false),
        attempts: AtomicU32::new(0),
        stall_at: Mutex::new(None),
        gate: Gate::default(),
        selected_nodes: Mutex::new(Vec::new()),
    });
    let permission = Arc::new(Permission {
        entered: Notify::new(),
        reply: Semaphore::new(permission_grants),
        denied: AtomicBool::new(false),
        approved: Mutex::default(),
    });
    let takeover = Arc::new(Takeover::default());
    let processes = Arc::new(Processes::default());
    processes.may_exit.store(true, Relaxed);
    let host = DesktopHost::new_with_profile_source(
        config,
        core.clone(),
        takeover.clone(),
        permission.clone(),
        Arc::new(ArcFixtureLauncher(processes.clone())),
        ProcessTiming {
            poll_interval: TICK,
            exit_timeout: 3 * TICK,
        },
        profiles,
    );
    Fixture {
        host,
        permission,
        takeover,
        processes,
        core,
    }
}

fn id(n: u128) -> RequestId {
    RequestId(Uuid::from_u128(n))
}

#[tokio::test]
async fn only_an_explicit_connection_enables_optional_system_proxy() {
    let mut config = boot();
    config.takeover.system_proxy = false;
    let f = fixture(config, 1, false);

    f.host.request(id(1), HostIntent::Start).await.unwrap();
    assert_eq!(f.host.snapshot().state.takeover.local_listener, TakeoverStatus::On);
    assert_eq!(f.host.snapshot().state.takeover.system_proxy, TakeoverStatus::Off);
    f.host.request(id(2), HostIntent::Stop).await.unwrap();

    f.host.request(id(3), HostIntent::StartWithSystemProxy).await.unwrap();
    assert_eq!(f.host.snapshot().state.takeover.system_proxy, TakeoverStatus::On);
    f.host.request(id(3), HostIntent::StartWithSystemProxy).await.unwrap();
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.host.request(id(4), HostIntent::Stop).await.unwrap();
    assert_eq!(f.host.snapshot().state.takeover.system_proxy, TakeoverStatus::Off);

    f.host.request(id(5), HostIntent::Start).await.unwrap();
    assert_eq!(f.host.snapshot().state.takeover.local_listener, TakeoverStatus::On);
    assert_eq!(f.host.snapshot().state.takeover.system_proxy, TakeoverStatus::Off);
    f.host.request(id(6), HostIntent::Exit).await.unwrap();
}

#[tokio::test]
async fn explicit_system_proxy_is_rejected_without_capability() {
    let mut config = boot();
    config.takeover.system_proxy = false;
    config.capabilities.system_proxy = false;
    let f = fixture(config, 0, false);

    let error = f.host.request(id(1), HostIntent::StartWithSystemProxy).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::UnsupportedConfig);
    assert_eq!(f.processes.spawned.load(Relaxed), 0);
    f.host.request(id(2), HostIntent::Exit).await.unwrap();
}

#[tokio::test]
async fn a_denied_system_proxy_start_can_be_retried_with_only_the_local_listener() {
    let mut config = boot();
    config.takeover.system_proxy = false;
    let f = fixture(config, 1, false);
    f.permission.denied.store(true, Relaxed);

    let error = f.host.request(id(1), HostIntent::StartWithSystemProxy).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    f.host.request(id(2), HostIntent::Start).await.unwrap();
    assert_eq!(f.host.snapshot().state.takeover.local_listener, TakeoverStatus::On);
    assert_eq!(f.host.snapshot().state.takeover.system_proxy, TakeoverStatus::Off);
    f.host.request(id(3), HostIntent::Exit).await.unwrap();
}

async fn settled(mut condition: impl FnMut() -> bool) {
    for _ in 0..20 {
        if condition() {
            return;
        }
        tokio::time::sleep(TICK).await;
    }
    panic!("host did not converge");
}

#[tokio::test(start_paused = true)]
async fn stop_supersedes_pending_permission() {
    let f = fixture(boot(), 0, false);
    let host = f.host.clone();
    let start = tokio::spawn(async move { host.request(id(1), HostIntent::Start).await.unwrap() });
    f.permission.entered.notified().await;
    assert!(matches!(
        f.host.snapshot().state.phase,
        RuntimePhase::AwaitingPermission { .. }
    ));
    let stop = tokio::time::timeout(10 * TICK, f.host.request(id(2), HostIntent::Stop))
        .await
        .expect("Stop must not wait for permission")
        .unwrap();
    assert_eq!(stop.disposition, IntentDisposition::Applied);
    assert_eq!(
        start.await.unwrap().disposition,
        IntentDisposition::Superseded
    );
    f.permission.reply.add_permits(1);
    tokio::time::sleep(TICK).await;
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Stopped {});
    assert_eq!(f.takeover.starts.load(Relaxed), 0);
    assert_eq!(f.processes.spawned.load(Relaxed), 0);
}

#[tokio::test(start_paused = true)]
async fn denied_permission_keeps_the_failure_visible_until_a_new_intent() {
    let f = fixture(boot(), 1, false);
    f.permission.denied.store(true, Relaxed);
    let error = f.host.request(id(1), HostIntent::Start).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    tokio::time::sleep(10 * TICK).await;
    assert_eq!(
        f.host.snapshot().state.phase,
        RuntimePhase::Failed { error }
    );
    assert_eq!(f.processes.spawned.load(Relaxed), 0);
    assert_eq!(f.takeover.starts.load(Relaxed), 0);
    f.host.request(id(2), HostIntent::Stop).await.unwrap();
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Stopped {});
}

#[tokio::test(start_paused = true)]
async fn tun_launch_uses_the_authorized_intent_and_recovers_from_core_permission_failure() {
    let mut config = boot();
    config.takeover.system_proxy = false;
    config.takeover.tun = true;
    config.capabilities.tun = true;
    let mut fallback = config.primary.clone();
    fallback.base_revision.0 = "1".into();
    config.last_known_good = Some(fallback);
    let f = fixture(config, 1, false);
    f.core.deny_tun.store(true, Relaxed);

    let error = f.host.request(id(1), HostIntent::Start).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    assert_eq!(error.field.as_deref(), Some("tun"));
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    assert!(f.host.process_lease().is_none());
    assert!(f.host.snapshot().capabilities.tun);
    {
        let approved = f.permission.approved.lock().unwrap();
        let launched = f.processes.launch.lock().unwrap();
        assert!(approved.as_ref().is_some_and(|entry| entry.2.tun));
        assert!(*approved == *launched);
    }

    f.core.deny_tun.store(false, Relaxed);
    f.permission.reply.add_permits(1);
    f.host.request(id(2), HostIntent::Start).await.unwrap();
    assert_eq!(f.host.snapshot().state.takeover.tun, TakeoverStatus::On);
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.host.request(id(3), HostIntent::Exit).await.unwrap();
}

struct SavedTun(AtomicBool);

#[async_trait]
impl AppliedProfileSource for SavedTun {
    async fn applied_inputs(&self) -> Result<Option<ProfileInputs>, AppError> {
        Ok(None)
    }

    async fn saved_tun(&self) -> Result<Option<bool>, AppError> {
        Ok(Some(self.0.load(Relaxed)))
    }
}

#[tokio::test(start_paused = true)]
async fn an_unavailable_saved_tun_mode_does_not_start_a_local_only_connection() {
    let mut config = boot();
    config.takeover.system_proxy = false;
    let saved = Arc::new(SavedTun(AtomicBool::new(true)));
    let f = fixture_with_profiles(config, 1, false, Some(saved.clone()));

    let rejected = f.host.request(id(1), HostIntent::Start).await.unwrap_err();
    assert_eq!(rejected.code, ErrorCode::UnsupportedConfig);
    assert_eq!(rejected.field.as_deref(), Some("tun"));
    assert_eq!(f.processes.spawned.load(Relaxed), 0);

    saved.0.store(false, Relaxed);
    f.host.request(id(2), HostIntent::Start).await.unwrap();
    assert_eq!(f.host.snapshot().state.takeover.local_listener, TakeoverStatus::On);
    assert_eq!(f.host.snapshot().state.takeover.tun, TakeoverStatus::Off);
    f.host.request(id(3), HostIntent::Stop).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn saved_tun_changes_take_effect_when_the_live_connection_is_restarted() {
    let mut config = boot();
    config.takeover.system_proxy = false;
    config.capabilities.tun = true;
    let saved = Arc::new(SavedTun(AtomicBool::new(true)));
    let f = fixture_with_profiles(config, 2, false, Some(saved.clone()));

    f.host.request(id(1), HostIntent::StartWithSystemProxy).await.unwrap();
    let live = f.host.live_core().unwrap();
    assert_eq!(live.snapshot.state.takeover.tun, TakeoverStatus::On);
    {
        let approved = f.permission.approved.lock().unwrap();
        let launched = f.processes.launch.lock().unwrap();
        assert!(approved.as_ref().is_some_and(|entry| entry.2.tun));
        assert!(*approved == *launched);
    }

    saved.0.store(false, Relaxed);
    let before = f.takeover.reconciles.load(Relaxed);
    assert!(f.host.observe(HostStateEvent::NetworkChanged(live.lease.clone())));
    f.host.request(id(2), HostIntent::Start).await.unwrap();
    assert_eq!(f.host.live_core().unwrap().lease, live.lease);
    assert_eq!(f.host.snapshot().state.takeover.tun, TakeoverStatus::On);
    assert!(f.takeover.reconciles.load(Relaxed) > before);

    let current = f.host.live_core().unwrap();
    let restarted = f.host.restart_live(&current, id(3), None).await.unwrap();
    assert_eq!(restarted.disposition, IntentDisposition::Applied);
    let new_live = f.host.live_core().unwrap();
    assert_ne!(new_live.lease, live.lease);
    assert_eq!(new_live.snapshot.state.takeover.tun, TakeoverStatus::Off);
    assert_eq!(new_live.snapshot.state.takeover.system_proxy, TakeoverStatus::On);

    f.host.request(id(4), HostIntent::Stop).await.unwrap();
    let stale = f.host.restart_live(&new_live, id(5), None).await.unwrap_err();
    assert_eq!(stale.code, ErrorCode::StaleSession);
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
}

#[tokio::test(start_paused = true)]
async fn unconfirmed_stop_blocks_second_start() {
    let f = fixture(boot(), 2, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let initial_lease = f.host.process_lease().unwrap();
    f.processes.may_exit.store(false, Relaxed);
    assert!(
        f.host
            .request(id(2), HostIntent::Stop)
            .await
            .unwrap_err()
            .retryable
    );
    assert_eq!(f.host.process_lease(), Some(initial_lease.clone()));
    assert!(
        f.host
            .request(id(3), HostIntent::Start)
            .await
            .unwrap_err()
            .retryable
    );
    assert_eq!(f.host.process_lease(), Some(initial_lease));
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    assert!(!f.takeover.enabled.load(Relaxed));

    f.processes.exited.store(true, Relaxed);
    settled(|| f.host.process_lease().is_none()).await;
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Stopped {});
    f.host.request(id(4), HostIntent::Start).await.unwrap();
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.processes.may_exit.store(true, Relaxed);
    f.host.request(id(5), HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn exit_latches_intent_but_closes_only_after_confirmation() {
    let f = fixture(boot(), 1, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let initial = f.host.process_lease();
    f.processes.may_exit.store(false, Relaxed);
    let exit_error = f.host.request(id(2), HostIntent::Exit).await.unwrap_err();
    assert!(exit_error.retryable);
    assert!(!f.host.is_closed());
    assert_eq!(f.host.process_lease(), initial);
    assert_eq!(
        f.host
            .request(id(3), HostIntent::Restart)
            .await
            .unwrap_err()
            .code,
        ErrorCode::StaleSession
    );
    f.processes.may_exit.store(true, Relaxed);
    settled(|| f.host.is_closed()).await;
    assert!(f.host.process_lease().is_none());
    assert_eq!(
        f.host.request(id(2), HostIntent::Exit).await.unwrap_err(),
        exit_error
    );
    assert_eq!(
        f.host
            .request(id(4), HostIntent::Exit)
            .await
            .unwrap()
            .disposition,
        IntentDisposition::Coalesced
    );
}

#[tokio::test(start_paused = true)]
async fn retry_correlates_payload_and_reconnect_keeps_state() {
    let f = fixture(boot(), 0, false);
    let host = f.host.clone();
    let start = tokio::spawn(async move { host.request(id(1), HostIntent::Start).await.unwrap() });
    f.permission.entered.notified().await;
    assert_eq!(
        f.host
            .request(id(1), HostIntent::Stop)
            .await
            .unwrap_err()
            .code,
        ErrorCode::ValidationFailed
    );
    let mut client = f.host.subscribe();
    let host = f.host.clone();
    let mut joined = Box::pin(host.request(id(2), HostIntent::Start));
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(joined.as_mut().poll(cx).is_pending()))
            .await
    );
    f.permission.reply.add_permits(1);
    let original = start.await.unwrap();
    assert_eq!(
        joined.await.unwrap().disposition,
        IntentDisposition::Coalesced
    );
    assert_eq!(
        f.host.request(id(1), HostIntent::Start).await.unwrap(),
        original
    );
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    while client.snapshot.cursor != original.cursor {
        let event = client.events.try_recv().unwrap();
        assert_eq!(client.snapshot.cursor.apply(&event), CursorDecision::Apply);
    }
    drop(client);
    let reconnect = f.host.subscribe();
    assert_eq!(reconnect.snapshot, f.host.snapshot());
    assert_eq!(reconnect.snapshot.state.phase, RuntimePhase::Running {});

    f.host.request(id(3), HostIntent::Exit).await.unwrap();
    let stopped = f.host.snapshot();
    assert!(f.host.is_closed());
    assert_eq!(
        f.host
            .request(id(4), HostIntent::Exit)
            .await
            .unwrap()
            .disposition,
        IntentDisposition::Coalesced
    );
    assert_eq!(
        f.host
            .request(id(5), HostIntent::Start)
            .await
            .unwrap_err()
            .code,
        ErrorCode::StaleSession
    );
    assert_eq!(f.host.snapshot(), stopped);
}

#[tokio::test(start_paused = true)]
async fn restart_suspend_network_and_core_exit_keep_one_owner() {
    let f = fixture(boot(), 3, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let first = f.host.process_lease().unwrap();
    f.host.request(id(2), HostIntent::Restart).await.unwrap();
    let second = f.host.process_lease().unwrap();
    assert_ne!(first, second);
    assert!(!f.host.observe(HostStateEvent::NetworkChanged(first)));
    assert!(f.host.observe(HostStateEvent::NetworkChanged(second)));
    settled(|| f.takeover.reconciles.load(Relaxed) == 4).await;
    assert_eq!(f.processes.spawned.load(Relaxed), 2);

    f.host.request(id(3), HostIntent::Suspend).await.unwrap();
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Suspended {});
    assert!(f.host.process_lease().is_none());
    assert!(!f.takeover.enabled.load(Relaxed));
    f.host.request(id(4), HostIntent::Resume).await.unwrap();
    let third = f.host.process_lease().unwrap();
    f.processes.exited.store(true, Relaxed);
    assert!(f.host.observe(HostStateEvent::ProcessChanged(third)));
    settled(|| matches!(f.host.snapshot().state.phase, RuntimePhase::Failed { .. })).await;
    assert!(f.host.process_lease().is_none());
    assert!(!f.takeover.enabled.load(Relaxed));
    assert_eq!(f.processes.spawned.load(Relaxed), 3);
    f.host.request(id(5), HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn network_churn_keeps_a_running_lease_until_takeover_fails() {
    let f = fixture(boot(), 1, false);
    f.host.request_new(HostIntent::Start).await.unwrap();
    let lease = f.host.process_lease().unwrap();

    f.takeover.pause_after_enable.store(true, Relaxed);
    assert!(
        f.host
            .observe(HostStateEvent::NetworkChanged(lease.clone()))
    );
    f.takeover.after_enable.entered.notified().await;
    for _ in 0..2 {
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(
            f.host
                .observe(HostStateEvent::NetworkChanged(lease.clone()))
        );
        f.takeover.pause_after_enable.store(true, Relaxed);
        f.takeover.after_enable.release.notify_one();
        f.takeover.after_enable.entered.notified().await;
    }
    tokio::time::sleep(Duration::from_millis(4_100)).await;
    f.takeover.after_enable.release.notify_one();
    tokio::time::sleep(2 * TICK).await;

    let running = f.host.snapshot();
    assert_eq!(running.state.phase, RuntimePhase::Running {});
    assert_eq!(running.state.takeover.system_proxy, TakeoverStatus::On);
    assert_eq!(f.host.process_lease().as_ref(), Some(&lease));
    assert_eq!(f.takeover.reconciles.load(Relaxed), 4);
    assert_eq!(f.processes.termination_attempts.load(Relaxed), 0);
    assert!(f.takeover.enabled.load(Relaxed));

    *f.takeover.stall_at.lock().unwrap() = Some(true);
    assert!(
        f.host
            .observe(HostStateEvent::NetworkChanged(lease.clone()))
    );
    f.takeover.gate.entered.notified().await;
    assert!(f.host.observe(HostStateEvent::NetworkChanged(lease)));
    f.takeover.fail_next_enable.store(true, Relaxed);
    f.takeover.gate.release.notify_one();

    settled(|| matches!(f.host.snapshot().state.phase, RuntimePhase::Failed { .. })).await;
    let RuntimePhase::Failed { error } = f.host.snapshot().state.phase else {
        unreachable!()
    };
    assert_eq!(error.field.as_deref(), Some("takeover"));
    assert!(f.host.process_lease().is_none());
    assert_eq!(f.processes.termination_attempts.load(Relaxed), 1);
    assert!(!f.takeover.enabled.load(Relaxed));
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn disconnect_reaps_the_matching_live_process() {
    let f = fixture(boot(), 2, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let initial = f.host.process_lease().unwrap();
    f.host.request(id(2), HostIntent::Restart).await.unwrap();
    assert!(!f.host.observe(HostStateEvent::CoreDisconnected(initial)));
    assert!(f.host.observe(HostStateEvent::CoreDisconnected(
        f.host.process_lease().unwrap()
    )));
    settled(|| matches!(f.host.snapshot().state.phase, RuntimePhase::Failed { .. })).await;
    assert!(f.processes.exited.load(Relaxed));
    assert!(f.host.process_lease().is_none());
    assert!(!f.takeover.enabled.load(Relaxed));
    f.host.request(id(3), HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn boot_uses_last_known_good_and_safe_mode_has_no_side_effects() {
    let mut config = boot();
    let mut previous = profile();
    previous.base_revision.0 = "1".into();
    config.last_known_good = Some(previous);
    let fallback = fixture(config, 1, true);
    fallback
        .host
        .request(id(1), HostIntent::Start)
        .await
        .unwrap();
    let config = fallback.host.snapshot().state.config;
    assert_eq!(config.running_revision.unwrap().0, "1");
    assert_eq!(fallback.core.attempts.load(Relaxed), 2);
    fallback
        .host
        .request(id(2), HostIntent::Exit)
        .await
        .unwrap();

    let diagnosed = fixture(boot(), 1, true);
    assert!(
        diagnosed
            .host
            .request(id(3), HostIntent::Start)
            .await
            .is_err()
    );
    assert!(diagnosed.host.is_safe_mode());
    assert!(!diagnosed.host.snapshot().capabilities.system_proxy);
    assert!(diagnosed.host.process_lease().is_none());
    assert_eq!(diagnosed.takeover.reconciles.load(Relaxed), 0);
    diagnosed
        .host
        .request(id(4), HostIntent::Exit)
        .await
        .unwrap();

    let safe = fixture(
        BootConfig {
            safe_mode: true,
            ..boot()
        },
        0,
        false,
    );
    assert!(safe.host.request(id(5), HostIntent::Start).await.is_err());
    assert_eq!(safe.processes.spawned.load(Relaxed), 0);
    assert_eq!(safe.takeover.reconciles.load(Relaxed), 0);
    assert_eq!(safe.core.attempts.load(Relaxed), 0);
    safe.host.request(id(6), HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn diagnostic_safe_mode_waits_for_failed_child_to_exit() {
    let f = fixture(boot(), 1, true);
    f.processes.may_exit.store(false, Relaxed);
    assert!(
        f.host
            .request(id(1), HostIntent::Start)
            .await
            .unwrap_err()
            .retryable
    );
    assert!(f.host.process_lease().is_some());
    assert!(!f.host.is_safe_mode());
    assert_eq!(f.takeover.reconciles.load(Relaxed), 0);
    f.processes.exited.store(true, Relaxed);
    settled(|| f.host.is_safe_mode()).await;
    assert!(f.host.process_lease().is_none());
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    f.host.request(id(2), HostIntent::Exit).await.unwrap();
}

#[tokio::test]
async fn authenticated_ipc_reconnects_and_rejects_invalid_clients() {
    let f = fixture(boot(), 1, false);
    let server = IpcServer::listen(f.host.clone()).await.unwrap();
    let endpoint = server.endpoint();
    assert!(endpoint.address().ip().is_loopback());
    let wrong = LocalEndpoint::from_private_handoff(endpoint.address(), [0; 32]).unwrap();
    assert!(wrong.exchange(&IpcRequest::Snapshot).await.is_err());
    let IpcReply::Snapshot { snapshot } = endpoint.exchange(&IpcRequest::Snapshot).await.unwrap()
    else {
        panic!("expected snapshot");
    };
    let wrong_session = IpcRequest::Request {
        session_id: flclash_contracts::model::SessionId(Uuid::nil()),
        request_id: id(1),
        intent: HostIntent::Start,
    };
    assert!(
        matches!(endpoint.exchange(&wrong_session).await.unwrap(), IpcReply::Error { error } if error.code == ErrorCode::StaleSession)
    );
    let start = IpcRequest::Request {
        session_id: snapshot.cursor.session_id,
        request_id: id(1),
        intent: HostIntent::Start,
    };
    let IpcReply::Receipt { receipt } = endpoint.exchange(&start).await.unwrap() else {
        panic!("expected receipt");
    };
    assert_eq!(
        endpoint.exchange(&start).await.unwrap(),
        IpcReply::Receipt { receipt }
    );
    assert_eq!(
        endpoint.exchange(&IpcRequest::Snapshot).await.unwrap(),
        IpcReply::Snapshot {
            snapshot: Box::new(f.host.snapshot())
        }
    );
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    f.host.request(id(2), HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn sleep_observations_preserve_explicit_stop_and_ignore_the_previous_session() {
    let f = fixture(boot(), 1, false);
    let session_id = f.host.snapshot().cursor.session_id;
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    assert!(!f.host.observe(HostStateEvent::SleepChanged {
        session_id: flclash_contracts::model::SessionId(Uuid::nil()),
        sleeping: true,
    }));
    assert!(f.host.observe(HostStateEvent::SleepChanged {
        session_id: session_id.clone(),
        sleeping: true
    }));
    settled(|| f.host.snapshot().state.phase == (RuntimePhase::Suspended {})).await;
    f.host.request(id(2), HostIntent::Stop).await.unwrap();
    assert!(f.host.observe(HostStateEvent::SleepChanged {
        session_id,
        sleeping: false
    }));
    settled(|| f.host.snapshot().state.phase == (RuntimePhase::Stopped {})).await;
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    assert!(!f.takeover.enabled.load(Relaxed));
    f.host.request(id(3), HostIntent::Exit).await.unwrap();
}

#[tokio::test]
async fn direct_launcher_reaps_a_rust_fixture_child() {
    let launcher = CommandLauncher::new(
        std::env::current_exe().unwrap(),
        ["--ignored", "--exact", "rust_child_fixture"]
            .into_iter()
            .map(Into::into)
            .collect(),
    )
    .unwrap();
    let mut intent = TakeoverIntent {
        session_id: SessionId(Uuid::new_v4()),
        sequence: Sequence("1".into()),
        desired: TakeoverRequirements { tun: true, ..Default::default() },
    };
    let denied = launcher.spawn(&intent).await.err().expect("TUN must require a dedicated launcher");
    assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
    intent.desired.tun = false;
    let mut child = launcher.spawn(&intent).await.unwrap();
    assert_ne!(child.pid(), std::process::id());
    assert!(!child.try_exited().unwrap());
    child.terminate().unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while !child.try_exited().unwrap() {
            tokio::time::sleep(TICK).await;
        }
    })
    .await
    .unwrap();
}

#[test]
#[ignore = "launched only by direct_launcher_reaps_a_rust_fixture_child"]
fn rust_child_fixture() {
    std::thread::sleep(Duration::from_secs(2));
}

fn sleep_changed(host: &DesktopHost, sleeping: bool) {
    assert!(host.observe(HostStateEvent::SleepChanged {
        session_id: host.snapshot().cursor.session_id,
        sleeping,
    }));
}

#[tokio::test(start_paused = true)]
async fn wake_preserves_user_suspend_requested_after_sleep() {
    let f = fixture(boot(), 2, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    sleep_changed(&f.host, true);
    f.host.request(id(2), HostIntent::Suspend).await.unwrap();
    sleep_changed(&f.host, false);
    tokio::time::sleep(4 * TICK).await;
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Suspended {});
    assert_eq!(f.processes.spawned.load(Relaxed), 1);

    f.host.request(id(3), HostIntent::Resume).await.unwrap();
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Running {});
    f.host.request(id(4), HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn user_resume_preserves_sleep_observed_after_suspend() {
    let f = fixture(boot(), 2, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    f.host.request(id(2), HostIntent::Suspend).await.unwrap();
    sleep_changed(&f.host, true);

    f.host.request(id(3), HostIntent::Resume).await.unwrap();
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Suspended {});
    assert!(f.host.process_lease().is_none());
    sleep_changed(&f.host, false);
    settled(|| f.host.snapshot().state.phase == (RuntimePhase::Running {})).await;
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.host.request(id(4), HostIntent::Exit).await.unwrap();
}

#[cfg(windows)]
#[tokio::test(start_paused = true)]
async fn windows_tun_wake_waits_for_suspend_cleanup_before_starting() {
    let mut config = boot();
    config.takeover.tun = true;
    config.capabilities.tun = true;
    let f = fixture(config, 2, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let sleeping_core = f.host.process_lease().unwrap();

    *f.takeover.stall_at.lock().unwrap() = Some(false);
    sleep_changed(&f.host, true);
    f.takeover.gate.entered.notified().await;
    sleep_changed(&f.host, false);
    tokio::time::advance(Duration::from_secs(13)).await;
    assert_eq!(f.host.process_lease().as_ref(), Some(&sleeping_core));
    assert_eq!(f.processes.spawned.load(Relaxed), 1);

    f.takeover.gate.release.notify_one();
    tokio::time::sleep(4 * TICK).await;
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Running {});
    assert_eq!(f.host.snapshot().state.takeover.tun, TakeoverStatus::On);
    assert_ne!(f.host.process_lease().as_ref(), Some(&sleeping_core));
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.host.request(id(2), HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn wake_retries_failed_takeover_restore_after_confirming_old_core_exit() {
    let f = fixture(boot(), 2, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let old_core = f.host.process_lease().unwrap();
    f.takeover.failed_restores_remaining.store(2, Relaxed);
    f.processes.may_exit.store(false, Relaxed);

    sleep_changed(&f.host, true);
    settled(|| f.processes.termination_attempts.load(Relaxed) == 1).await;
    sleep_changed(&f.host, false);
    f.processes.may_exit.store(true, Relaxed);
    tokio::time::sleep(8 * TICK).await;

    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Running {});
    assert_eq!(f.host.snapshot().state.takeover.local_listener, TakeoverStatus::On);
    assert_ne!(f.host.process_lease().as_ref(), Some(&old_core));
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.host.request(id(2), HostIntent::Exit).await.unwrap();
}

fn start_task(f: &Fixture) -> tokio::task::JoinHandle<Result<HostReceipt, AppError>> {
    let host = f.host.clone();
    tokio::spawn(async move { host.request(id(1), HostIntent::Start).await })
}

#[tokio::test(start_paused = true)]
async fn stop_and_exit_interrupt_startup_reads() {
    for step in [
        CoreStep::BeforeSnapshot,
        CoreStep::Prepare,
        CoreStep::AfterSnapshot,
    ] {
        for intent in [HostIntent::Stop, HostIntent::Exit] {
            let f = fixture(boot(), 1, false);
            *f.core.stall_at.lock().unwrap() = Some(step);
            let start = start_task(&f);
            f.core.gate.entered.notified().await;

            tokio::time::timeout(10 * TICK, f.host.request(id(2), intent))
                .await
                .unwrap_or_else(|_| panic!("{intent:?} waited on {step:?}"))
                .unwrap();
            assert_eq!(
                start.await.unwrap().unwrap().disposition,
                IntentDisposition::Superseded
            );
            f.core.gate.release.notify_one();
            assert!(f.host.process_lease().is_none());
            assert_eq!(f.takeover.starts.load(Relaxed), 0);
            assert_eq!(f.processes.termination_attempts.load(Relaxed), 1);
            assert_eq!(f.host.is_closed(), intent == HostIntent::Exit);
            f.host.request(id(3), HostIntent::Exit).await.unwrap();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn confirmed_child_exit_interrupts_read_and_remains_confirmed_during_cleanup() {
    let f = fixture(boot(), 1, false);
    *f.core.stall_at.lock().unwrap() = Some(CoreStep::BeforeSnapshot);
    f.processes.consume_exit_signal.store(true, Relaxed);
    f.processes.may_exit.store(false, Relaxed);
    let start = start_task(&f);
    f.core.gate.entered.notified().await;

    f.processes.exited.store(true, Relaxed);
    let error = tokio::time::timeout(10 * TICK, start)
        .await
        .expect("startup must poll for child exit during the read")
        .unwrap()
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("coreExit"));
    assert!(f.host.process_lease().is_none());
    assert!(f.host.is_safe_mode());
    f.host.request(id(2), HostIntent::Exit).await.unwrap();
    assert_eq!(f.processes.termination_attempts.load(Relaxed), 0);
}

#[tokio::test(start_paused = true)]
async fn unsettled_takeover_bounds_receipts_and_cleans_up_after_the_write() {
    let f = fixture(boot(), 1, false);
    *f.takeover.stall_at.lock().unwrap() = Some(true);
    let start = start_task(&f);
    f.takeover.gate.entered.notified().await;
    let lease = f.host.process_lease().unwrap();

    let error = tokio::time::timeout(
        Duration::from_secs(7),
        f.host.request(id(2), HostIntent::Stop),
    )
    .await
    .expect("Stop needs a bounded response during an unsettled takeover")
    .unwrap_err();
    assert!(error.retryable);
    assert_eq!(
        start.await.unwrap().unwrap().disposition,
        IntentDisposition::Superseded
    );
    assert_eq!(f.host.process_lease(), Some(lease));
    assert_eq!(f.takeover.reconciles.load(Relaxed), 1);
    assert!(!f.host.is_closed());

    assert_eq!(
        f.host.request(id(3), HostIntent::Exit).await.unwrap_err(),
        error
    );
    f.takeover.gate.release.notify_one();
    settled(|| f.host.is_closed()).await;
    assert!(f.host.process_lease().is_none());
    assert!(!f.takeover.enabled.load(Relaxed));
    assert_eq!(f.takeover.starts.load(Relaxed), 1);
    assert_eq!(f.takeover.reconciles.load(Relaxed), 2);
    assert_eq!(
        f.host.request(id(2), HostIntent::Stop).await.unwrap_err(),
        error
    );
}

#[tokio::test(start_paused = true)]
async fn unsettled_activation_cannot_run_after_confirmed_exit() {
    let f = fixture(boot(), 1, false);
    *f.core.stall_at.lock().unwrap() = Some(CoreStep::Activate);
    let start = start_task(&f);
    f.core.gate.entered.notified().await;

    let error = tokio::time::timeout(
        Duration::from_secs(7),
        f.host.request(id(2), HostIntent::Exit),
    )
    .await
    .expect("Exit needs a bounded response during an unsettled activation")
    .unwrap_err();
    assert!(error.retryable);
    assert!(!f.host.is_closed());
    assert!(f.host.process_lease().is_some());
    assert_eq!(f.processes.termination_attempts.load(Relaxed), 0);
    assert_eq!(
        start.await.unwrap().unwrap().disposition,
        IntentDisposition::Superseded
    );

    f.core.gate.release.notify_one();
    settled(|| f.host.is_closed()).await;
    assert_eq!(f.processes.termination_attempts.load(Relaxed), 1);
    assert_eq!(f.takeover.reconciles.load(Relaxed), 0);
    assert!(f.host.process_lease().is_none());
}

#[tokio::test(start_paused = true)]
async fn initial_takeover_disconnect_retries_known_good() {
    let mut config = boot();
    let mut known_good = profile();
    known_good.base_revision.0 = "1".into();
    config.last_known_good = Some(known_good);
    let f = fixture(config, 1, false);
    *f.takeover.stall_at.lock().unwrap() = Some(true);
    let start = start_task(&f);
    f.takeover.gate.entered.notified().await;
    let first = f.host.process_lease().unwrap();
    assert!(
        f.host
            .observe(HostStateEvent::CoreDisconnected(first.clone()))
    );
    f.takeover.gate.release.notify_one();

    tokio::time::timeout(10 * TICK, start)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_ne!(f.host.process_lease(), Some(first));
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Running {});
    assert_eq!(
        f.host.snapshot().state.config.running_revision.unwrap().0,
        "1"
    );
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.host.request(id(2), HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn failed_known_good_takeover_enters_safe_mode_after_confirmed_cleanup() {
    let mut config = boot();
    let mut known_good = profile();
    known_good.base_revision.0 = "1".into();
    config.last_known_good = Some(known_good);
    let f = fixture(config, 1, false);
    let mut subscription = f.host.subscribe();
    *f.takeover.stall_at.lock().unwrap() = Some(true);
    let start = start_task(&f);
    f.takeover.gate.entered.notified().await;
    let first = f.host.process_lease().unwrap();
    assert!(
        f.host
            .observe(HostStateEvent::CoreDisconnected(first.clone()))
    );
    *f.takeover.stall_at.lock().unwrap() = Some(true);
    f.takeover.gate.release.notify_one();

    tokio::time::timeout(10 * TICK, f.takeover.gate.entered.notified())
        .await
        .unwrap();
    let second = f.host.process_lease().unwrap();
    assert_ne!(first, second);
    assert!(!f.host.observe(HostStateEvent::CoreDisconnected(first)));
    f.processes.may_exit.store(false, Relaxed);
    assert!(
        f.host
            .observe(HostStateEvent::CoreDisconnected(second.clone()))
    );
    f.takeover.gate.release.notify_one();

    let error = start.await.unwrap().unwrap_err();
    assert_eq!(error.field.as_deref(), Some("processExitUnconfirmed"));
    assert_eq!(f.host.process_lease(), Some(second));
    assert!(!f.host.is_safe_mode());
    assert!(!f.takeover.enabled.load(Relaxed));
    f.processes.exited.store(true, Relaxed);
    settled(|| f.host.is_safe_mode()).await;
    assert!(f.host.process_lease().is_none());
    assert!(!f.host.snapshot().capabilities.system_proxy);
    let mut resnapshot = false;
    while let Ok(event) = subscription.events.try_recv() {
        if subscription.snapshot.cursor.apply(&event) == CursorDecision::Resnapshot {
            resnapshot = true;
            break;
        }
    }
    assert!(resnapshot);
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    assert_eq!(f.takeover.reconciles.load(Relaxed), 4);
    f.host.request(id(2), HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn delayed_restore_is_confirmed_once_and_preserves_the_exit_receipt() {
    let f = fixture(boot(), 1, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    *f.takeover.stall_at.lock().unwrap() = Some(false);
    let host = f.host.clone();
    let exit = tokio::spawn(async move { host.request(id(2), HostIntent::Exit).await });
    f.takeover.gate.entered.notified().await;

    let error = tokio::time::timeout(Duration::from_secs(7), exit)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(error.retryable);
    assert!(f.takeover.enabled.load(Relaxed));
    assert!(!f.host.is_closed());
    assert!(f.host.process_lease().is_some());
    f.takeover.gate.release.notify_one();

    settled(|| f.host.is_closed()).await;
    assert!(!f.takeover.enabled.load(Relaxed));
    assert!(f.host.process_lease().is_none());
    assert_eq!(f.takeover.reconciles.load(Relaxed), 2);
    assert_eq!(
        f.host.request(id(2), HostIntent::Exit).await.unwrap_err(),
        error
    );
    assert_eq!(
        f.host
            .request_new(HostIntent::Exit)
            .await
            .unwrap()
            .disposition,
        IntentDisposition::Coalesced
    );
    assert_eq!(f.takeover.reconciles.load(Relaxed), 2);
}

#[tokio::test]
async fn reconnect_replays_known_requests_across_the_fence_rollover() {
    let f = fixture(boot(), 1, false);
    let server = IpcServer::listen(f.host.clone()).await.unwrap();
    let endpoint = server.endpoint();
    let fence = endpoint.request_fence().await.unwrap();
    let start_id = RequestId(Uuid::new_v4());
    let original = endpoint
        .submit(&fence, start_id.clone(), HostIntent::Start)
        .await
        .unwrap();
    assert!(matches!(original, IpcReply::Receipt { .. }));
    for _ in 0..1024 {
        if f.host.request_fence() != fence {
            break;
        }
        f.host.request_new(HostIntent::Start).await.unwrap();
    }

    let reconnect =
        LocalEndpoint::from_private_handoff(endpoint.address(), endpoint.private_token()).unwrap();
    let current = reconnect.request_fence().await.unwrap();
    assert_ne!(current, fence);
    assert_eq!(
        reconnect
            .submit(&fence, start_id.clone(), HostIntent::Start)
            .await
            .unwrap(),
        original
    );
    assert!(
        matches!(reconnect.submit(&fence, start_id.clone(), HostIntent::Stop).await.unwrap(), IpcReply::Error { error } if error.code == ErrorCode::ValidationFailed)
    );
    assert!(
        matches!(reconnect.submit(&current, start_id, HostIntent::Start).await.unwrap(), IpcReply::Error { error } if error.code == ErrorCode::StaleSession)
    );
    let stop_id = RequestId(Uuid::new_v4());
    assert!(
        matches!(reconnect.submit(&fence, stop_id.clone(), HostIntent::Stop).await.unwrap(), IpcReply::Error { error } if error.code == ErrorCode::StaleSession)
    );
    assert!(f.host.process_lease().is_some());
    assert!(matches!(
        reconnect
            .submit(&current, RequestId(Uuid::new_v4()), HostIntent::Stop)
            .await
            .unwrap(),
        IpcReply::Receipt { .. }
    ));
    assert!(f.host.process_lease().is_none());
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test]
async fn failed_stop_does_not_exhaust_reconnect_recovery() {
    let f = fixture(boot(), 1, false);
    let server = IpcServer::listen(f.host.clone()).await.unwrap();
    let endpoint = server.endpoint();
    let first_fence = endpoint.request_fence().await.unwrap();
    let start_id = RequestId(Uuid::new_v4());
    let started = endpoint
        .submit(&first_fence, start_id.clone(), HostIntent::Start)
        .await
        .unwrap();
    assert!(matches!(started, IpcReply::Receipt { .. }));
    for _ in 1..16_384 {
        f.host.request_new(HostIntent::Start).await.unwrap();
    }
    let reconnect =
        LocalEndpoint::from_private_handoff(endpoint.address(), endpoint.private_token()).unwrap();
    assert!(matches!(
        reconnect.submit(&first_fence, start_id.clone(), HostIntent::Start).await.unwrap(),
        IpcReply::Error { error } if error.code == ErrorCode::StaleSession
    ));
    assert!(matches!(
        reconnect.exchange(&IpcRequest::Request {
            session_id: f.host.snapshot().cursor.session_id,
            request_id: start_id,
            intent: HostIntent::Start,
        }).await.unwrap(),
        IpcReply::Error { error } if error.code == ErrorCode::StaleSession
    ));
    let fence = reconnect.request_fence().await.unwrap();
    let stop_id = RequestId(Uuid::new_v4());
    f.processes.may_exit.store(false, Relaxed);
    let failed = reconnect
        .submit(&fence, stop_id.clone(), HostIntent::Stop)
        .await
        .unwrap();
    assert!(matches!(failed, IpcReply::Error { ref error } if error.retryable));
    assert!(f.host.process_lease().is_some());

    f.processes.may_exit.store(true, Relaxed);
    assert_eq!(
        endpoint
            .submit(&fence, stop_id.clone(), HostIntent::Stop)
            .await
            .unwrap(),
        failed
    );
    assert!(f.host.process_lease().is_some());
    assert!(
        matches!(endpoint.submit(&fence, stop_id, HostIntent::Restart).await.unwrap(), IpcReply::Error { error } if error.code == ErrorCode::ValidationFailed)
    );
    assert!(matches!(
        endpoint
            .submit(&fence, RequestId(Uuid::new_v4()), HostIntent::Stop)
            .await
            .unwrap(),
        IpcReply::Receipt { .. }
    ));
    assert!(f.host.process_lease().is_none());
    assert!(matches!(
        endpoint
            .submit(&fence, RequestId(Uuid::new_v4()), HostIntent::Exit)
            .await
            .unwrap(),
        IpcReply::Receipt { .. }
    ));
    assert!(f.host.is_closed());
    assert!(
        matches!(endpoint.submit(&fence, RequestId(Uuid::new_v4()), HostIntent::Start).await.unwrap(), IpcReply::Error { error } if error.code == ErrorCode::StaleSession)
    );
}

#[tokio::test]
async fn ipc_reconnects_with_a_large_selected_node_snapshot() {
    let f = fixture(boot(), 1, false);
    *f.core.selected_nodes.lock().unwrap() = selected_nodes(2500);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let expected = f.host.snapshot();
    assert!(serde_json::to_vec(&expected).unwrap().len() > MAX_FRAME_BYTES);
    let server = IpcServer::listen(f.host.clone()).await.unwrap();
    let endpoint = server.endpoint();
    for _ in 0..2 {
        let IpcReply::Snapshot { snapshot } =
            endpoint.exchange(&IpcRequest::Snapshot).await.unwrap()
        else {
            panic!("expected the complete snapshot");
        };
        assert_eq!(*snapshot, expected);
    }
    f.host.request(id(2), HostIntent::Exit).await.unwrap();
    let IpcReply::Snapshot { snapshot } = endpoint.exchange(&IpcRequest::Snapshot).await.unwrap()
    else {
        panic!("expected the stopped snapshot");
    };
    assert_eq!(*snapshot, f.host.snapshot());
    assert_ne!(snapshot.cursor, expected.cursor);
    assert!(snapshot.state.core.selected_nodes.is_empty());
}

#[tokio::test]
async fn ipc_refuses_snapshots_over_the_transfer_cap() {
    let f = fixture(boot(), 1, false);
    *f.core.selected_nodes.lock().unwrap() = selected_nodes(25_000);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let server = IpcServer::listen(f.host.clone()).await.unwrap();
    let endpoint = server.endpoint();
    assert!(matches!(
        endpoint.exchange(&IpcRequest::Snapshot).await.unwrap(),
        IpcReply::Error { error }
            if error.code == ErrorCode::ValidationFailed && error.field.as_deref() == Some("snapshotSize")
    ));
    f.host.request(id(2), HostIntent::Exit).await.unwrap();
    assert_eq!(
        endpoint.exchange(&IpcRequest::Snapshot).await.unwrap(),
        IpcReply::Snapshot {
            snapshot: Box::new(f.host.snapshot())
        }
    );
}

fn selected_nodes(count: usize) -> Vec<NodeRef> {
    let source_id = profile().enabled_ids.remove(0);
    let node_name = "東京 🚇 ".repeat(10);
    (0..count)
        .map(|i| NodeRef {
            group: GroupRef {
                source_id: source_id.clone(),
                name: format!("group-{i}"),
            },
            name: format!("{node_name}-{i}"),
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn start_after_failed_network_reconciliation_waits_for_takeover() {
    let f = fixture(boot(), 2, false);
    f.host.request_new(HostIntent::Start).await.unwrap();
    let old_lease = f.host.process_lease().unwrap();
    *f.takeover.stall_at.lock().unwrap() = Some(true);
    assert!(
        f.host
            .observe(HostStateEvent::NetworkChanged(old_lease.clone()))
    );
    f.takeover.gate.entered.notified().await;

    let mut stop = Box::pin(f.host.request_new(HostIntent::Stop));
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(stop.as_mut().poll(cx).is_pending()))
            .await
    );
    let mut start = Box::pin(f.host.request_new(HostIntent::Start));
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(start.as_mut().poll(cx).is_pending()))
            .await
    );
    assert_eq!(
        stop.await.unwrap().disposition,
        IntentDisposition::Superseded
    );

    f.takeover.fail_next_enable.store(true, Relaxed);
    f.takeover.gate.release.notify_one();
    let receipt = start.await.unwrap();
    let snapshot = f.host.snapshot();
    assert_eq!(receipt.cursor, snapshot.cursor);
    assert_eq!(snapshot.state.phase, RuntimePhase::Running {});
    assert_eq!(snapshot.state.takeover.system_proxy, TakeoverStatus::On);
    assert!(f.takeover.enabled.load(Relaxed));
    assert_ne!(f.host.process_lease().unwrap(), old_lease);
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn start_after_disconnect_cannot_reuse_the_disconnected_lease() {
    let f = fixture(boot(), 2, false);
    let old = f.host.request_new(HostIntent::Start).await.unwrap();
    let old_lease = f.host.process_lease().unwrap();
    assert!(
        f.host
            .observe(HostStateEvent::CoreDisconnected(old_lease.clone()))
    );

    let receipt = f.host.request_new(HostIntent::Start).await.unwrap();
    let snapshot = f.host.snapshot();
    assert!(receipt.cursor.sequence > old.cursor.sequence);
    assert_eq!(receipt.cursor, snapshot.cursor);
    assert_eq!(snapshot.state.phase, RuntimePhase::Running {});
    assert_ne!(f.host.process_lease().unwrap(), old_lease);
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn start_can_keep_the_lease_after_successful_network_reconciliation() {
    let f = fixture(boot(), 1, false);
    let first = f.host.request_new(HostIntent::Start).await.unwrap();
    let lease = f.host.process_lease().unwrap();
    *f.takeover.stall_at.lock().unwrap() = Some(true);
    assert!(
        f.host
            .observe(HostStateEvent::NetworkChanged(lease.clone()))
    );
    f.takeover.gate.entered.notified().await;

    let mut start = Box::pin(f.host.request_new(HostIntent::Start));
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(start.as_mut().poll(cx).is_pending()))
            .await
    );
    f.takeover.gate.release.notify_one();

    let receipt = start.await.unwrap();
    assert_eq!(receipt.cursor, first.cursor);
    assert_eq!(
        f.host.snapshot().state.takeover.system_proxy,
        TakeoverStatus::On
    );
    assert_eq!(f.host.process_lease().unwrap(), lease);
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn start_after_process_change_confirms_the_child_is_still_alive() {
    let f = fixture(boot(), 2, false);
    let first = f.host.request_new(HostIntent::Start).await.unwrap();
    let lease = f.host.process_lease().unwrap();
    f.processes.exited.store(true, Relaxed);
    assert!(
        f.host
            .observe(HostStateEvent::ProcessChanged(lease.clone()))
    );

    let receipt = f.host.request_new(HostIntent::Start).await.unwrap();
    assert!(receipt.cursor.sequence > first.cursor.sequence);
    assert_ne!(f.host.process_lease().unwrap(), lease);
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn start_superseding_stop_still_honors_a_current_lease_disconnect() {
    let f = fixture(boot(), 2, false);
    let first = f.host.request_new(HostIntent::Start).await.unwrap();
    let lease = f.host.process_lease().unwrap();
    let mut stop = Box::pin(f.host.request_new(HostIntent::Stop));
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(stop.as_mut().poll(cx).is_pending()))
            .await
    );
    assert!(
        f.host
            .observe(HostStateEvent::CoreDisconnected(lease.clone()))
    );

    let receipt = f.host.request_new(HostIntent::Start).await.unwrap();
    assert_eq!(
        stop.await.unwrap().disposition,
        IntentDisposition::Superseded
    );
    assert!(receipt.cursor.sequence > first.cursor.sequence);
    assert_ne!(f.host.process_lease().unwrap(), lease);
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn start_waits_for_takeover_after_a_later_network_observation() {
    let f = fixture(boot(), 1, false);
    f.takeover.pause_after_enable.store(true, Relaxed);
    let first = start_task(&f);
    f.takeover.after_enable.entered.notified().await;
    let lease = f.host.process_lease().unwrap();

    assert!(f.takeover.enabled.swap(false, Relaxed));
    assert!(
        f.host
            .observe(HostStateEvent::NetworkChanged(lease.clone()))
    );
    let mut next = Box::pin(f.host.request_new(HostIntent::Start));
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(next.as_mut().poll(cx).is_pending()))
            .await
    );
    *f.takeover.stall_at.lock().unwrap() = Some(true);
    f.takeover.after_enable.release.notify_one();
    f.takeover.gate.entered.notified().await;

    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(next.as_mut().poll(cx).is_pending()))
            .await
    );
    let starting = f.host.snapshot();
    assert_eq!(starting.state.phase, RuntimePhase::Starting {});
    assert_ne!(starting.state.takeover.system_proxy, TakeoverStatus::On);
    assert!(!f.takeover.enabled.load(Relaxed));

    f.takeover.gate.release.notify_one();
    let original = first.await.unwrap().unwrap();
    let joined = next.await.unwrap();
    let running = f.host.snapshot();
    assert_eq!(original.cursor, joined.cursor);
    assert_eq!(joined.cursor, running.cursor);
    assert_eq!(running.state.phase, RuntimePhase::Running {});
    assert_eq!(running.state.takeover.system_proxy, TakeoverStatus::On);
    assert!(f.takeover.enabled.load(Relaxed));
    assert_eq!(f.host.process_lease().unwrap(), lease);
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn start_requires_process_exit_confirmation_after_a_probe_error() {
    let f = fixture(boot(), 2, false);
    f.host.request_new(HostIntent::Start).await.unwrap();
    let lease = f.host.process_lease().unwrap();
    f.processes.exited.store(true, Relaxed);
    f.processes.probe_error.store(true, Relaxed);
    assert!(
        f.host
            .observe(HostStateEvent::ProcessChanged(lease.clone()))
    );

    let failure = f.host.request_new(HostIntent::Start).await.unwrap_err();
    assert!(failure.retryable);
    assert_eq!(failure.field.as_deref(), Some("processExitUnconfirmed"));
    assert_eq!(f.host.process_lease().unwrap(), lease);
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    assert!(!f.takeover.enabled.load(Relaxed));

    f.processes.probe_error.store(false, Relaxed);
    let ready = f.host.request_new(HostIntent::Start).await.unwrap();
    assert_eq!(ready.cursor, f.host.snapshot().cursor);
    assert_ne!(f.host.process_lease().unwrap(), lease);
    assert_eq!(f.processes.spawned.load(Relaxed), 2);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn start_reuses_healthy_lease_after_a_process_observation_during_reconcile() {
    let f = fixture(boot(), 2, false);
    f.host.request_new(HostIntent::Start).await.unwrap();
    let lease = f.host.process_lease().unwrap();
    *f.takeover.stall_at.lock().unwrap() = Some(true);
    assert!(
        f.host
            .observe(HostStateEvent::NetworkChanged(lease.clone()))
    );
    let mut next = Box::pin(f.host.request_new(HostIntent::Start));
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(next.as_mut().poll(cx).is_pending()))
            .await
    );
    f.takeover.gate.entered.notified().await;

    assert!(
        f.host
            .observe(HostStateEvent::ProcessChanged(lease.clone()))
    );
    f.takeover.gate.release.notify_one();

    let receipt = next.await.unwrap();
    assert_eq!(receipt.cursor, f.host.snapshot().cursor);
    assert_eq!(f.host.process_lease().unwrap(), lease);
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    assert_eq!(f.processes.termination_attempts.load(Relaxed), 0);
    assert_eq!(f.takeover.reconciles.load(Relaxed), 2);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn start_deadline_keeps_the_lease_until_the_last_takeover_write_settles() {
    let f = fixture(boot(), 1, false);
    f.takeover.pause_after_enable.store(true, Relaxed);
    let start = start_task(&f);
    let submitted = tokio::time::Instant::now();
    f.takeover.after_enable.entered.notified().await;
    let lease = f.host.process_lease().unwrap();

    for _ in 0..2 {
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(
            f.host
                .observe(HostStateEvent::NetworkChanged(lease.clone()))
        );
        f.takeover.pause_after_enable.store(true, Relaxed);
        f.takeover.after_enable.release.notify_one();
        f.takeover.after_enable.entered.notified().await;
    }

    let error = tokio::time::timeout(Duration::from_secs(7), start)
        .await
        .expect("Start needs a bounded receipt before the IPC deadline")
        .unwrap()
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("startDeadline"));
    assert!(error.retryable);
    assert!(submitted.elapsed() < Duration::from_secs(13));
    assert_eq!(f.host.process_lease(), Some(lease));
    assert_eq!(f.processes.termination_attempts.load(Relaxed), 0);
    assert_eq!(f.takeover.reconciles.load(Relaxed), 3);

    f.takeover.after_enable.release.notify_one();
    settled(|| f.host.process_lease().is_none()).await;
    assert!(!f.takeover.enabled.load(Relaxed));
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    assert_eq!(f.takeover.reconciles.load(Relaxed), 4);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn start_deadline_bounds_authorization_and_preserves_the_replayed_error() {
    let f = fixture(boot(), 0, false);
    let start = start_task(&f);
    f.permission.entered.notified().await;

    let error = tokio::time::timeout(Duration::from_secs(14), start)
        .await
        .expect("authorization wait must settle before the IPC deadline")
        .unwrap()
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("startDeadline"));
    f.permission.reply.add_permits(1);
    assert_eq!(
        f.host.request(id(1), HostIntent::Start).await.unwrap_err(),
        error
    );
    assert_eq!(f.processes.spawned.load(Relaxed), 0);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[cfg(windows)]
#[tokio::test(start_paused = true)]
async fn windows_auto_connect_allows_slow_local_core_launch() {
    let f = fixture(boot(), 1, false);
    let launch = Arc::new(Gate::default());
    *f.processes.launch_gate.lock().unwrap() = Some(launch.clone());
    let first = tokio::spawn(f.host.admit_startup().unwrap());
    launch.entered.notified().await;

    tokio::time::advance(Duration::from_secs(13)).await;
    tokio::task::yield_now().await;
    assert!(!first.is_finished(), "{:?}", f.host.snapshot().state.phase);
    launch.release.notify_one();

    first.await.unwrap().unwrap();
    assert_eq!(f.host.snapshot().state.takeover.local_listener, TakeoverStatus::On);
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[cfg(windows)]
#[tokio::test(start_paused = true)]
async fn windows_tun_auto_connect_uses_the_existing_authorization_deadline() {
    let mut config = boot();
    config.takeover.tun = true;
    config.capabilities.tun = true;
    let f = fixture(config, 0, false);
    let start = tokio::spawn(f.host.admit_startup().unwrap());
    f.permission.entered.notified().await;

    let error = tokio::time::timeout(Duration::from_secs(151), start)
        .await
        .expect("automatic TUN startup must finish by its existing deadline")
        .unwrap()
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("startDeadline"));
    assert_eq!(f.processes.spawned.load(Relaxed), 0);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[cfg(windows)]
#[tokio::test(start_paused = true)]
async fn windows_tun_start_can_join_while_waiting_for_user_confirmation() {
    let mut config = boot();
    config.takeover.tun = true;
    config.capabilities.tun = true;
    let f = fixture(config, 1, false);
    let launch = Arc::new(Gate::default());
    *f.processes.launch_gate.lock().unwrap() = Some(launch.clone());
    let admitted = tokio::time::Instant::now();
    let first = start_task(&f);
    launch.entered.notified().await;

    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::task::yield_now().await;
    assert!(
        !first.is_finished(),
        "startup finished after {:?} in phase {:?}",
        admitted.elapsed(),
        f.host.snapshot().state.phase
    );
    let mut second = Box::pin(f.host.request(id(2), HostIntent::Start));
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(second.as_mut().poll(cx).is_pending()))
            .await
    );
    launch.release.notify_one();

    first.await.unwrap().unwrap();
    second.await.unwrap();
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    assert_eq!(f.host.snapshot().state.takeover.tun, TakeoverStatus::On);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[cfg(windows)]
#[tokio::test(start_paused = true)]
async fn windows_tun_start_waits_for_the_adapter_to_finish_starting() {
    let mut config = boot();
    config.takeover.tun = true;
    config.capabilities.tun = true;
    let f = fixture(config, 1, false);
    *f.takeover.stall_at.lock().unwrap() = Some(true);
    let first = start_task(&f);
    f.takeover.gate.entered.notified().await;

    tokio::time::advance(Duration::from_secs(8)).await;
    tokio::task::yield_now().await;
    assert!(!first.is_finished());
    f.takeover.gate.release.notify_one();

    first.await.unwrap().unwrap();
    assert_eq!(f.host.snapshot().state.takeover.tun, TakeoverStatus::On);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn start_rechecks_unchanged_lease_after_a_superseded_network_attempt() {
    let f = fixture(boot(), 1, false);
    f.host.request_new(HostIntent::Start).await.unwrap();
    let lease = f.host.process_lease().unwrap();
    *f.takeover.stall_at.lock().unwrap() = Some(true);
    assert!(
        f.host
            .observe(HostStateEvent::NetworkChanged(lease.clone()))
    );

    let mut first = Box::pin(f.host.request_new(HostIntent::Start));
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(first.as_mut().poll(cx).is_pending()))
            .await
    );
    f.takeover.gate.entered.notified().await;

    let mut stop = Box::pin(f.host.request_new(HostIntent::Stop));
    let mut latest = Box::pin(f.host.request_new(HostIntent::Start));
    std::future::poll_fn(|cx| {
        assert!(stop.as_mut().poll(cx).is_pending());
        assert!(latest.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    f.takeover.gate.release.notify_one();
    assert_eq!(
        first.await.unwrap().disposition,
        IntentDisposition::Superseded
    );
    assert_eq!(
        stop.await.unwrap().disposition,
        IntentDisposition::Superseded
    );

    let receipt = latest.await.unwrap();
    assert_eq!(receipt.cursor, f.host.snapshot().cursor);
    assert_eq!(f.host.process_lease().unwrap(), lease);
    assert_eq!(f.processes.termination_attempts.load(Relaxed), 0);
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    assert_eq!(f.takeover.reconciles.load(Relaxed), 3);
    f.host.request_new(HostIntent::Exit).await.unwrap();
}

mod background;
