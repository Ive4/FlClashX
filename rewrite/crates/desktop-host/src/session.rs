use crate::{
    AttachRequest, AttachedSession, AttachmentCredential, BackgroundStatus, DetachDisposition,
    DetachReceipt, TrayAction, WindowToken,
    boot::{self, BootConfig, PermissionPort},
    process::{LeaseIdentity, ProcessLauncher, ProcessLease, ProcessTiming},
    replay::{Replay, RequestFence, stale_fence},
    window::WindowSession,
};
use async_trait::async_trait;
use flclash_contracts::{
    config::{ApplyEffect, ApplyReceipt, ProfileInputs},
    model::{AppError, ErrorCode, Mode, ProfileId, ProfileRevision, RequestId, Sequence, SessionId},
    ports::{CorePort, TakeoverIntent, TakeoverPort, TakeoverRequirements},
    runtime::{
        AppEvent, AppSnapshot, BRIDGE_VERSION, CoreObservation, CoreStatus, EventCursor,
        IntentDisposition, RuntimeDelta, RuntimePhase, TakeoverState, TakeoverStatus,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    future::Future,
    pin::pin,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::{
    sync::{Notify, broadcast, watch},
    time::{Instant, sleep_until, timeout_at},
};
use uuid::Uuid;

const EVENT_CAPACITY: usize = 64;
const MUTATION_TIMEOUT: Duration = Duration::from_secs(5);
const START_TIMEOUT: Duration = Duration::from_secs(12);
const AUTO_START_TIMEOUT: Duration = if cfg!(windows) {
    Duration::from_secs(30)
} else {
    START_TIMEOUT
};
#[cfg(windows)]
pub(crate) const WINDOWS_TUN_START_TIMEOUT: Duration = Duration::from_secs(150);
#[cfg(windows)]
const WINDOWS_TUN_TAKEOVER_TIMEOUT: Duration = Duration::from_secs(24);
const START_DEADLINE_FIELD: &str = "startDeadline";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HostIntent {
    Start,
    StartWithSystemProxy,
    RetryWithPort { port: u16, system_proxy: bool },
    Stop,
    Restart,
    Suspend,
    Resume,
    Exit,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostReceipt {
    pub request_id: RequestId,
    pub disposition: IntentDisposition,
    pub cursor: EventCursor,
}

impl HostReceipt {
    pub fn into_bridge_receipt(self) -> flclash_contracts::runtime::HostReceipt {
        flclash_contracts::runtime::HostReceipt {
            request_id: self.request_id,
            disposition: self.disposition,
        }
    }
}

pub enum HostStateEvent {
    ProcessChanged(LeaseIdentity),
    CoreDisconnected(LeaseIdentity),
    NetworkChanged(LeaseIdentity),
    SleepChanged {
        session_id: SessionId,
        sleeping: bool,
    },
}

pub struct HostSubscription {
    pub snapshot: AppSnapshot,
    pub events: broadcast::Receiver<AppEvent>,
}

pub struct LiveCore {
    pub lease: LeaseIdentity,
    pub snapshot: Arc<AppSnapshot>,
    generation: u64,
}

#[derive(Clone)]
pub struct DesktopHost(Arc<Client>);

#[async_trait]
pub trait AppliedProfileSource: Send + Sync {
    async fn applied_inputs(&self) -> Result<Option<ProfileInputs>, AppError>;

    async fn saved_tun(&self) -> Result<Option<bool>, AppError> {
        Ok(None)
    }
}

pub struct ProfileApply {
    host: DesktopHost,
    receipt: ApplyReceipt,
    live: Option<LiveCore>,
}

impl ProfileApply {
    pub fn receipt(&self) -> &ApplyReceipt {
        &self.receipt
    }

    pub fn live(&self) -> Option<&LiveCore> {
        self.live.as_ref()
    }

    pub fn commit(
        self,
        primary: ProfileId,
        receipt: ApplyReceipt,
        observation: Option<CoreObservation>,
    ) {
        let shared = self.host.shared();
        let mut state = shared.state();
        let mut config = state.snapshot.state.config.clone();
        config.primary_profile = Some(primary);
        config.running_revision = receipt.running_revision.clone();
        config.active_source_ids = receipt.active_source_ids.clone();
        config.latest_apply = Some(receipt);
        let core = observation.unwrap_or_else(|| state.snapshot.state.core.clone());
        state.publish(
            &shared.events,
            RuntimeDelta::Applied {
                core: Box::new(core),
                config: Box::new(config),
            },
        );
    }
}

impl Drop for ProfileApply {
    fn drop(&mut self) {
        let shared = self.host.shared();
        shared.state().staging_profile = false;
        shared.wake.notify_one();
    }
}

struct Client {
    shared: Arc<Shared>,
}

impl Drop for Client {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        if !state.desired.exiting {
            state.desired.exiting = true;
            state.replace_operation(false, START_TIMEOUT);
        }
        self.shared.wake.notify_one();
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Goal {
    Stopped,
    Running,
    Suspended,
    Exited,
}

impl Goal {
    fn idle_phase(self) -> RuntimePhase {
        match self {
            Self::Suspended => RuntimePhase::Suspended {},
            _ => RuntimePhase::Stopped {},
        }
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
struct Desired {
    running: bool,
    system_proxy: bool,
    temporary_port: Option<u16>,
    user_suspended: bool,
    sleeping: bool,
    exiting: bool,
}

impl Desired {
    fn apply(&mut self, intent: HostIntent) {
        match intent {
            HostIntent::Start | HostIntent::Restart => {
                if !self.running {
                    self.system_proxy = false;
                    self.temporary_port = None;
                }
                self.running = true;
            }
            HostIntent::StartWithSystemProxy => {
                if !self.running {
                    self.temporary_port = None;
                }
                self.running = true;
                self.system_proxy = true;
            }
            HostIntent::RetryWithPort { port, system_proxy } => {
                self.running = true;
                self.system_proxy = system_proxy;
                self.temporary_port = Some(port);
            }
            HostIntent::Stop => {
                self.running = false;
                self.system_proxy = false;
                self.temporary_port = None;
            }
            HostIntent::Suspend => self.user_suspended = true,
            HostIntent::Resume => self.user_suspended = false,
            HostIntent::Exit => self.exiting = true,
        }
    }

    fn goal(self) -> Goal {
        if self.exiting {
            Goal::Exited
        } else if self.user_suspended || self.sleeping {
            Goal::Suspended
        } else if self.running {
            Goal::Running
        } else {
            Goal::Stopped
        }
    }
}

type Reply = Result<HostReceipt, AppError>;
type Completion = Result<(IntentDisposition, EventCursor), AppError>;

#[derive(Clone)]
struct RequestReply {
    completion: watch::Receiver<Option<Completion>>,
    joined: bool,
    operation: Option<Operation>,
}

impl RequestReply {
    fn ready(completion: Completion) -> Self {
        Self {
            completion: watch::channel(Some(completion)).1,
            joined: false,
            operation: None,
        }
    }

    async fn receive(mut self, id: RequestId, shared: &Shared) -> Reply {
        if let Some(operation) = self.operation
            && operation.goal == Goal::Running
        {
            let mut deadline = operation.deadline;
            while timeout_at(deadline, self.completion.wait_for(Option::is_some))
                .await
                .is_err()
            {
                let extended = shared
                    .state()
                    .pending
                    .as_ref()
                    .filter(|pending| pending.work.generation == operation.generation)
                    .map(|pending| pending.work.deadline)
                    .filter(|current| *current > deadline);
                let Some(current) = extended else {
                    shared.expire_start(operation);
                    break;
                };
                deadline = current;
            }
        }
        let (disposition, cursor) = self
            .completion
            .wait_for(Option::is_some)
            .await
            .map_err(|_| retryable("hostWorker"))?
            .clone()
            .expect("completed host operation")?;
        Ok(HostReceipt {
            request_id: id,
            disposition: if self.joined && disposition == IntentDisposition::Applied {
                IntentDisposition::Coalesced
            } else {
                disposition
            },
            cursor,
        })
    }
}

#[derive(Clone, Copy)]
struct Operation {
    generation: u64,
    goal: Goal,
    restart: bool,
    deadline: Instant,
    start_timeout: Duration,
}

impl Operation {
    fn start_expired(self) -> bool {
        self.goal == Goal::Running && Instant::now() >= self.deadline
    }

    fn check_start_deadline(self) -> Result<(), AppError> {
        if self.start_expired() {
            return Err(start_deadline());
        }
        Ok(())
    }
}

struct PendingOperation {
    work: Operation,
    completion: Option<watch::Sender<Option<Completion>>>,
    defer_start_deadline: bool,
}

impl PendingOperation {
    fn arm_start_deadline(&mut self) -> Operation {
        if std::mem::take(&mut self.defer_start_deadline) {
            self.work.deadline = Instant::now() + self.work.start_timeout;
        }
        self.work
    }

    fn start_expired(&self) -> bool {
        !self.defer_start_deadline && self.work.start_expired()
    }

    fn join(&mut self) -> RequestReply {
        let work = self.arm_start_deadline();
        let joined = self.completion.is_some();
        let completion = self
            .completion
            .get_or_insert_with(|| watch::channel(None).0);
        RequestReply {
            completion: completion.subscribe(),
            joined,
            operation: Some(work),
        }
    }

    fn resolve(&mut self, completion: Completion) {
        if let Some(sender) = self.completion.take() {
            sender.send_replace(Some(completion));
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum DiagnosticMode {
    Off,
    CleaningUp,
    Safe,
}

#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
enum LeaseEvent {
    Probe,
    NetworkChanged,
    Disconnected,
}

struct State {
    snapshot: Arc<AppSnapshot>,
    sequence: u64,
    generation: u64,
    desired: Desired,
    pending: Option<PendingOperation>,
    replay: Replay<RequestReply>,
    window: WindowSession,
    lease: Option<LeaseIdentity>,
    lease_event: Option<LeaseEvent>,
    lease_confirmed: bool,
    diagnostic: DiagnosticMode,
    unsettled: Option<AppError>,
    staging_profile: bool,
    closed: bool,
}

impl State {
    fn request_fence(&self) -> RequestFence {
        RequestFence {
            session_id: self.snapshot.cursor.session_id.clone(),
            epoch: self.replay.epoch,
        }
    }

    fn background_status(&self) -> BackgroundStatus {
        BackgroundStatus {
            window: self.window.token,
            attached: self.window.is_attached(),
            cursor: self.snapshot.cursor.clone(),
            fence: self.request_fence(),
        }
    }

    fn replace_operation(&mut self, restart: bool, start_timeout: Duration) -> &mut PendingOperation {
        let result = if self
            .pending
            .as_ref()
            .is_some_and(PendingOperation::start_expired)
        {
            Err(start_deadline())
        } else {
            Ok(IntentDisposition::Superseded)
        };
        self.finish(result);
        self.generation += 1;
        self.pending.insert(PendingOperation {
            work: Operation {
                generation: self.generation,
                goal: self.desired.goal(),
                restart,
                deadline: Instant::now() + start_timeout,
                start_timeout,
            },
            completion: None,
            defer_start_deadline: false,
        })
    }

    fn finish(&mut self, result: Result<IntentDisposition, AppError>) {
        if let Some(mut pending) = self.pending.take() {
            pending.resolve(result.map(|disposition| (disposition, self.snapshot.cursor.clone())));
        }
    }

    fn accept(
        &mut self,
        id: &RequestId,
        intent: HostIntent,
        epoch: u64,
    ) -> Result<RequestReply, AppError> {
        if let Some(recorded) = self.replay.lookup(epoch, id, intent)? {
            return Ok(recorded);
        }
        self.accept_fresh(id, intent, START_TIMEOUT)
    }

    fn accept_fresh(
        &mut self,
        id: &RequestId,
        intent: HostIntent,
        start_timeout: Duration,
    ) -> Result<RequestReply, AppError> {
        if self.desired.exiting && intent != HostIntent::Exit {
            return Err(AppError::new(ErrorCode::StaleSession));
        }
        if let HostIntent::RetryWithPort { port, .. } = intent {
            let suggested = match &self.snapshot.state.phase {
                RuntimePhase::Failed { error } if error.code == ErrorCode::PortInUse => {
                    error.port_conflict.as_ref().and_then(|conflict| conflict.suggested_port)
                }
                _ => None,
            };
            if self.desired.running || port == 0 || suggested != Some(port) {
                return Err(AppError::new(ErrorCode::VersionConflict));
            }
        }
        if matches!(intent, HostIntent::StartWithSystemProxy | HostIntent::RetryWithPort { system_proxy: true, .. }) {
            if !self.snapshot.capabilities.system_proxy {
                return Err(AppError::new(ErrorCode::UnsupportedConfig));
            }
            if self.desired.running && !self.desired.system_proxy {
                return Err(AppError::new(ErrorCode::VersionConflict));
            }
        }

        let previous = self.desired;
        self.desired.apply(intent);
        let goal = self.desired.goal();
        let restart = intent == HostIntent::Restart && goal == Goal::Running;
        let settled =
            self.pending.is_none() && goal == previous.goal() && !restart && self.settled();
        let reply = if settled {
            let disposition = if self.desired == previous {
                IntentDisposition::Coalesced
            } else {
                IntentDisposition::Applied
            };
            RequestReply::ready(Ok((disposition, self.snapshot.cursor.clone())))
        } else {
            let can_join = self.pending.as_ref().is_some_and(|pending| {
                goal == pending.work.goal
                    && (!restart || pending.work.restart)
                    && !pending.start_expired()
            });
            if !can_join {
                self.replace_operation(restart, start_timeout);
            }
            if let Some(error) = &self.unsettled {
                RequestReply::ready(Err(error.clone()))
            } else {
                self.pending
                    .as_mut()
                    .expect("pending host operation")
                    .join()
            }
        };
        self.replay.record(id.clone(), intent, reply.clone());
        Ok(reply)
    }

    fn settled(&self) -> bool {
        let goal = self.desired.goal();
        match goal {
            Goal::Running => {
                self.lease_confirmed
                    && matches!(self.snapshot.state.phase, RuntimePhase::Running {})
            }
            Goal::Exited => self.closed,
            _ => self.snapshot.state.phase == goal.idle_phase(),
        }
    }

    fn enter_safe_mode(&mut self, events: &broadcast::Sender<AppEvent>) {
        self.diagnostic = DiagnosticMode::Safe;
        let snapshot = Arc::make_mut(&mut self.snapshot);
        let previous = snapshot.capabilities.clone();
        boot::disable_takeover(&mut snapshot.capabilities);
        if snapshot.capabilities != previous {
            let phase = snapshot.state.phase.clone();
            // I0 has no capability delta. A gap tells subscribers to resnapshot.
            self.advance_cursor();
            self.emit(events, RuntimeDelta::Phase { phase });
        }
    }

    fn publish(&mut self, events: &broadcast::Sender<AppEvent>, delta: RuntimeDelta) {
        let snapshot = Arc::make_mut(&mut self.snapshot);
        let state = &mut snapshot.state;
        match &delta {
            RuntimeDelta::Phase { phase } if state.phase != *phase => state.phase = phase.clone(),
            RuntimeDelta::Applied { core, config }
                if state.core != **core || state.config != **config =>
            {
                state.core = *core.clone();
                state.config = *config.clone();
            }
            RuntimeDelta::Takeover { takeover } if state.takeover != *takeover => {
                state.takeover = takeover.clone()
            }
            _ => return,
        }
        self.emit(events, delta);
    }

    fn publish_takeover(
        &mut self,
        events: &broadcast::Sender<AppEvent>,
        report: Option<TakeoverReconciliation>,
    ) -> Result<(), AppError> {
        if let Some(report) = report {
            self.publish(
                events,
                RuntimeDelta::Takeover {
                    takeover: report.status,
                },
            );
            if let Some(error) = report.error {
                return Err(error);
            }
        }
        Ok(())
    }

    fn advance_cursor(&mut self) -> Sequence {
        self.sequence += 1;
        std::mem::replace(
            &mut Arc::make_mut(&mut self.snapshot).cursor.sequence,
            Sequence(self.sequence.to_string()),
        )
    }

    fn emit(&mut self, events: &broadcast::Sender<AppEvent>, delta: RuntimeDelta) {
        let previous_sequence = self.advance_cursor();
        let _ = events.send(AppEvent {
            version: BRIDGE_VERSION,
            cursor: self.snapshot.cursor.clone(),
            previous_sequence,
            delta,
        });
    }
}

struct Shared {
    state: Mutex<State>,
    events: broadcast::Sender<AppEvent>,
    wake: Notify,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("desktop host state lock poisoned")
    }

    fn phase(&self, phase: RuntimePhase) {
        self.state()
            .publish(&self.events, RuntimeDelta::Phase { phase });
    }

    fn current(&self, operation: Operation) -> bool {
        self.state().generation == operation.generation
    }

    #[cfg(windows)]
    fn extend_windows_tun_start(&self, operation: Operation) -> Result<Option<Operation>, AppError> {
        let mut state = self.state();
        let Some(pending) = state
            .pending
            .as_mut()
            .filter(|pending| pending.work.generation == operation.generation)
        else {
            return Ok(None);
        };
        operation.check_start_deadline()?;
        pending.work.deadline = operation.deadline + (WINDOWS_TUN_START_TIMEOUT - operation.start_timeout);
        pending.work.start_timeout = WINDOWS_TUN_START_TIMEOUT;
        Ok(Some(pending.work))
    }

    fn expire_start(&self, operation: Operation) -> bool {
        let mut state = self.state();
        let Some(pending) = state.pending.as_mut() else {
            return false;
        };
        if pending.work.generation != operation.generation {
            return false;
        }
        let error = start_deadline();
        pending.resolve(Err(error.clone()));
        state.publish(
            &self.events,
            RuntimeDelta::Phase {
                phase: RuntimePhase::Failed { error },
            },
        );
        true
    }

    async fn settle<T>(
        &self,
        field: &str,
        budget: Duration,
        mutation: impl Future<Output = Result<T, AppError>>,
    ) -> (Result<T, AppError>, Option<AppError>) {
        let mut mutation = pin!(mutation);
        if let Ok(result) = tokio::time::timeout(budget, &mut mutation).await {
            return (result, None);
        }

        let error = retryable(field);
        {
            let mut state = self.state();
            state.unsettled = Some(error.clone());
            state.publish(
                &self.events,
                RuntimeDelta::Phase {
                    phase: RuntimePhase::Failed {
                        error: error.clone(),
                    },
                },
            );
            if let Some(pending) = &mut state.pending {
                pending.resolve(Err(error.clone()));
            }
        }
        let result = mutation.await;
        self.state().unsettled = None;
        (result, Some(error))
    }
}

impl DesktopHost {
    /// Core `snapshot` and `prepare` must be safe to drop. They must never activate Core.
    /// Core `activate` and takeover `reconcile` must settle all writes before returning,
    /// including on error, with adapter-side deadlines inside the host's five-second budget.
    /// The host fails waiting receipts on expiry and holds ownership until settlement.
    pub fn new(
        boot: BootConfig,
        core: Arc<dyn CorePort>,
        takeover: Arc<dyn TakeoverPort>,
        permission: Arc<dyn PermissionPort>,
        launcher: Arc<dyn ProcessLauncher>,
        timing: ProcessTiming,
    ) -> Self {
        Self::new_with_profile_source(boot, core, takeover, permission, launcher, timing, None)
    }

    pub fn new_with_profile_source(
        boot: BootConfig,
        core: Arc<dyn CorePort>,
        takeover: Arc<dyn TakeoverPort>,
        permission: Arc<dyn PermissionPort>,
        launcher: Arc<dyn ProcessLauncher>,
        timing: ProcessTiming,
        profiles: Option<Arc<dyn AppliedProfileSource>>,
    ) -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                snapshot: Arc::new(boot::snapshot(&boot, SessionId(Uuid::new_v4()))),
                sequence: 0,
                generation: 0,
                desired: Desired::default(),
                pending: None,
                replay: Replay::default(),
                window: WindowSession::default(),
                lease: None,
                lease_event: None,
                lease_confirmed: false,
                diagnostic: if boot.safe_mode {
                    DiagnosticMode::Safe
                } else {
                    DiagnosticMode::Off
                },
                unsettled: None,
                staging_profile: false,
                closed: false,
            }),
            events,
            wake: Notify::new(),
        });
        tokio::spawn(
            Worker {
                shared: shared.clone(),
                boot,
                core,
                takeover,
                permission,
                launcher,
                profiles,
                timing: ProcessTiming {
                    poll_interval: timing
                        .poll_interval
                        .max(std::time::Duration::from_millis(1)),
                    ..timing
                },
                lease: None,
                takeover_dirty: false,
                takeover_sequence: 0,
                fault: None,
                use_last_known_good: false,
            }
            .run(),
        );
        Self(Arc::new(Client { shared }))
    }

    fn shared(&self) -> &Shared {
        &self.0.shared
    }

    pub fn publish_saved_profile_revision(&self, revision: ProfileRevision) {
        self.publish_profile_revision(revision, false);
    }

    pub fn invalidate_applied_profile_revision(&self, revision: ProfileRevision) {
        self.publish_profile_revision(revision, true);
    }

    fn publish_profile_revision(&self, revision: ProfileRevision, invalidated: bool) {
        let shared = self.shared();
        let mut state = shared.state();
        let mut config = state.snapshot.state.config.clone();
        if config
            .saved_revision
            .as_ref()
            .is_some_and(|saved| *saved >= revision)
        {
            return;
        }
        config.saved_revision = Some(revision);
        if invalidated {
            config.latest_apply = None;
            if config.running_revision.is_none() {
                config.primary_profile = None;
            }
        }
        let core = state.snapshot.state.core.clone();
        state.publish(
            &shared.events,
            RuntimeDelta::Applied {
                core: Box::new(core),
                config: Box::new(config),
            },
        );
    }

    pub fn restore_profile_state(
        &self,
        saved: ProfileRevision,
        applied: Option<(ProfileId, ApplyReceipt)>,
    ) {
        let shared = self.shared();
        let mut state = shared.state();
        let mut config = state.snapshot.state.config.clone();
        config.saved_revision = Some(saved);
        if let Some((primary, receipt)) = applied {
            config.primary_profile = Some(primary);
            config.latest_apply = Some(receipt);
        }
        let core = state.snapshot.state.core.clone();
        state.publish(
            &shared.events,
            RuntimeDelta::Applied {
                core: Box::new(core),
                config: Box::new(config),
            },
        );
    }

    pub fn reserve_profile_apply(
        &self,
        expected: &ProfileRevision,
        revision: &ProfileRevision,
    ) -> Result<ProfileApply, AppError> {
        let mut state = self.shared().state();
        let config = &state.snapshot.state.config;
        for (matches, field) in [
            (config.saved_revision.as_ref() == Some(revision), "revision"),
            (
                config
                    .running_revision
                    .as_ref()
                    .or(config.saved_revision.as_ref())
                    == Some(expected),
                "expected",
            ),
        ] {
            if !matches {
                return Err(AppError {
                    field: Some(field.into()),
                    retryable: true,
                    ..AppError::new(ErrorCode::VersionConflict)
                });
            }
        }
        let unsupported = || AppError::new(ErrorCode::UnsupportedConfig);
        if state.diagnostic != DiagnosticMode::Off
            || state.pending.is_some()
            || state.staging_profile
        {
            return Err(unsupported());
        }
        let live = match state.desired.goal() {
            Goal::Stopped if state.lease.is_none() => None,
            Goal::Running
                if state.lease_confirmed
                    && matches!(state.snapshot.state.phase, RuntimePhase::Running {})
                    && config.running_revision.is_some() =>
            {
                Some(LiveCore {
                    lease: state.lease.clone().ok_or_else(unsupported)?,
                    snapshot: state.snapshot.clone(),
                    generation: state.generation,
                })
            }
            _ => return Err(unsupported()),
        };
        if live.is_some() && expected >= revision {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        let receipt = ApplyReceipt {
            saved_revision: revision.clone(),
            running_revision: None,
            active_source_ids: Vec::new(),
            issues: Vec::new(),
            effect: ApplyEffect::DraftOnly,
        };
        state.staging_profile = true;
        Ok(ProfileApply {
            host: self.clone(),
            receipt,
            live,
        })
    }

    /// Compatibility entry point in the initial replay window. Use `request_new` for fresh actions.
    pub async fn request(&self, id: RequestId, intent: HostIntent) -> Reply {
        let reply = self.shared().state().accept(&id, intent, 0)?;
        self.receive(id, reply).await
    }

    pub fn request_fence(&self) -> RequestFence {
        self.shared().state().request_fence()
    }

    pub fn admit_startup(&self) -> Result<impl Future<Output = Reply> + Send + 'static + use<>, AppError> {
        let id = RequestId(Uuid::new_v4());
        let reply = self.shared().state().accept_fresh(&id, HostIntent::Start, AUTO_START_TIMEOUT)?;
        let host = self.clone();
        self.shared().wake.notify_one();
        Ok(async move { reply.receive(id, host.shared()).await })
    }

    /// Reuse the original fence, ID and intent for a retry, even after reconnecting.
    pub async fn request_fenced(
        &self,
        fence: &RequestFence,
        id: RequestId,
        intent: HostIntent,
    ) -> Reply {
        self.admit_fenced(fence, id, intent)?.await
    }

    pub fn admit_fenced(
        &self,
        fence: &RequestFence,
        id: RequestId,
        intent: HostIntent,
    ) -> Result<impl Future<Output = Reply> + Send + 'static + use<>, AppError> {
        self.admit_viewer_fenced(fence, id, intent, None)
    }

    pub fn admit_viewer_fenced(
        &self,
        fence: &RequestFence,
        id: RequestId,
        intent: HostIntent,
        viewer: Option<AttachmentCredential>,
    ) -> Result<impl Future<Output = Reply> + Send + 'static + use<>, AppError> {
        let reply = {
            let mut state = self.shared().state();
            if viewer.is_some_and(|credential| {
                state.desired.exiting || !state.window.authorizes(credential)
            }) {
                return Err(AppError::new(ErrorCode::StaleSession));
            }
            if fence.session_id != state.snapshot.cursor.session_id {
                return Err(stale_fence());
            }
            state.accept(&id, intent, fence.epoch)?
        };
        let host = self.clone();
        self.shared().wake.notify_one();
        Ok(async move { reply.receive(id, host.shared()).await })
    }

    /// Admit a fresh local action and choose its ID and fence in the host.
    pub async fn request_new(&self, intent: HostIntent) -> Reply {
        let id = RequestId(Uuid::new_v4());
        let reply = {
            let mut state = self.shared().state();
            let epoch = state.replay.epoch;
            state.accept(&id, intent, epoch)?
        };
        self.receive(id, reply).await
    }

    async fn receive(&self, id: RequestId, reply: RequestReply) -> Reply {
        self.shared().wake.notify_one();
        reply.receive(id, self.shared()).await
    }

    pub(crate) fn background_status(&self) -> BackgroundStatus {
        self.shared().state().background_status()
    }

    #[cfg(any(
        test,
        all(feature = "native-controls", any(target_os = "macos", windows))
    ))]
    pub(crate) fn native_context(&self) -> crate::native_controls::NativeContext {
        let state = self.shared().state();
        crate::native_controls::NativeContext {
            window: state.window.token,
            attached: state.window.is_attached(),
            fence: state.request_fence(),
            phase: state.snapshot.state.phase.clone(),
            mode: state.snapshot.state.core.mode,
            lease: state.lease.clone(),
            safe_mode: state.diagnostic == DiagnosticMode::Safe,
        }
    }

    pub(crate) fn attach_window(
        &self,
        request: AttachRequest,
    ) -> Result<AttachedSession, AppError> {
        let mut state = self.shared().state();
        if state.desired.exiting {
            return Err(AppError::new(ErrorCode::StaleSession));
        }
        let credential = state.window.attach(request)?;
        Ok(AttachedSession {
            window: state.window.token,
            credential,
            cursor: state.snapshot.cursor.clone(),
            core_pid: state.lease.as_ref().map(|lease| lease.pid),
        })
    }

    pub fn authorizes_viewer(&self, credential: AttachmentCredential) -> bool {
        let state = self.shared().state();
        !state.desired.exiting && state.window.authorizes(credential)
    }

    pub(crate) fn detach_window(&self, window: WindowToken, tray_ready: bool) -> DetachReceipt {
        let mut state = self.shared().state();
        let disposition = if state.desired.exiting {
            DetachDisposition::Superseded
        } else {
            state.window.detach(window, tray_ready)
        };
        DetachReceipt {
            disposition,
            status: state.background_status(),
        }
    }

    pub(crate) async fn tray_action(
        &self,
        action: TrayAction,
        credential: Option<AttachmentCredential>,
    ) -> Reply {
        let reply = {
            let mut state = self.shared().state();
            if let Some(credential) = credential
                && !state.window.authorizes(credential)
            {
                return Err(AppError::new(ErrorCode::PermissionDenied));
            }
            if action.fence.session_id != state.snapshot.cursor.session_id {
                return Err(stale_fence());
            }
            if action.window != state.window.token {
                return Ok(HostReceipt {
                    request_id: action.request_id,
                    disposition: IntentDisposition::Superseded,
                    cursor: state.snapshot.cursor.clone(),
                });
            }
            state.accept(&action.request_id, action.intent, action.fence.epoch)?
        };
        self.receive(action.request_id, reply).await
    }

    #[cfg(any(
        test,
        all(feature = "native-controls", any(target_os = "macos", windows))
    ))]
    pub(crate) async fn native_action(
        &self,
        invocation: &crate::native_controls::NativeInvocation,
    ) -> Reply {
        use crate::native_controls::NativeCommand;

        let NativeCommand::Host(intent) = *invocation.command() else {
            return Err(AppError::new(ErrorCode::ValidationFailed));
        };
        let id = invocation.request_id();
        let fence = invocation.fence();
        let reply = {
            let mut state = self.shared().state();
            if fence.session_id != state.snapshot.cursor.session_id {
                return Err(stale_fence());
            }
            if let Some(replayed) = state.replay.lookup(fence.epoch, id, intent)? {
                replayed
            } else {
                // Hold the route until fresh admission commits under the host lock.
                let live_route = invocation.live_route();
                if live_route.is_none()
                    || invocation.window() != state.window.token
                    || (invocation.is_shortcut() && state.diagnostic == DiagnosticMode::Safe)
                {
                    return Ok(HostReceipt {
                        request_id: id.clone(),
                        disposition: IntentDisposition::Superseded,
                        cursor: state.snapshot.cursor.clone(),
                    });
                }
                state.accept_fresh(id, intent, START_TIMEOUT)?
            }
        };
        self.receive(id.clone(), reply).await
    }

    pub fn snapshot(&self) -> AppSnapshot {
        (*self.snapshot_view()).clone()
    }

    pub(crate) fn snapshot_view(&self) -> Arc<AppSnapshot> {
        self.shared().state().snapshot.clone()
    }

    pub fn subscribe(&self) -> HostSubscription {
        let (snapshot, events) = {
            let state = self.shared().state();
            (state.snapshot.clone(), self.shared().events.subscribe())
        };
        HostSubscription {
            snapshot: (*snapshot).clone(),
            events,
        }
    }

    pub fn process_lease(&self) -> Option<LeaseIdentity> {
        self.shared().state().lease.clone()
    }

    pub fn live_core(&self) -> Result<LiveCore, AppError> {
        let state = self.shared().state();
        let lease = state
            .lease
            .as_ref()
            .filter(|_| {
                state.lease_confirmed
                    && state.pending.is_none()
                    && matches!(state.snapshot.state.phase, RuntimePhase::Running {})
                    && state.snapshot.state.config.running_revision.is_some()
            })
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
        Ok(LiveCore {
            lease: lease.clone(),
            snapshot: state.snapshot.clone(),
            generation: state.generation,
        })
    }

    pub async fn restart_live(
        &self,
        live: &LiveCore,
        id: RequestId,
        viewer: Option<AttachmentCredential>,
    ) -> Reply {
        let reply = {
            let mut state = self.shared().state();
            if state.generation != live.generation
                || state.lease.as_ref() != Some(&live.lease)
                || state.pending.is_some()
                || state.desired.goal() != Goal::Running
                || !state.settled()
                || viewer.is_some_and(|credential| !state.window.authorizes(credential))
            {
                return Err(AppError::new(ErrorCode::StaleSession));
            }
            let epoch = state.replay.epoch;
            state.accept(&id, HostIntent::Restart, epoch)?
        };
        self.receive(id, reply).await
    }

    pub fn confirm_core(
        &self,
        live: &LiveCore,
        groups: Option<&[flclash_contracts::runtime::NodeGroup]>,
    ) -> Result<Arc<AppSnapshot>, AppError> {
        self.confirm_core_change(
            live,
            groups.map(|groups| {
                move |core: &mut CoreObservation| {
                    core.selected_nodes = groups
                        .iter()
                        .filter_map(|group| group.selected.clone())
                        .collect();
                }
            }),
        )
    }

    pub fn confirm_core_mode(&self, live: &LiveCore, mode: Mode) -> Result<(), AppError> {
        self.confirm_core_change(live, Some(|core: &mut CoreObservation| core.mode = mode))?;
        Ok(())
    }

    fn confirm_core_change(
        &self,
        live: &LiveCore,
        update: Option<impl FnOnce(&mut CoreObservation)>,
    ) -> Result<Arc<AppSnapshot>, AppError> {
        let shared = self.shared();
        let mut state = shared.state();
        if state.generation != live.generation
            || state.lease.as_ref() != Some(&live.lease)
            || state.snapshot.cursor.session_id != live.snapshot.cursor.session_id
            || state.desired.goal() != Goal::Running
            || !state.lease_confirmed
        {
            return Err(AppError::new(ErrorCode::StaleSession));
        }
        if state.snapshot.state.config.running_revision
            != live.snapshot.state.config.running_revision
        {
            return Err(AppError::new(ErrorCode::VersionConflict));
        }
        if let Some(update) = update {
            let mut core = state.snapshot.state.core.clone();
            update(&mut core);
            if core != state.snapshot.state.core {
                let config = Box::new(state.snapshot.state.config.clone());
                state.publish(
                    &shared.events,
                    RuntimeDelta::Applied {
                        core: Box::new(core),
                        config,
                    },
                );
            }
        }
        Ok(state.snapshot.clone())
    }

    pub fn is_safe_mode(&self) -> bool {
        self.shared().state().diagnostic == DiagnosticMode::Safe
    }

    pub fn allows_background_refresh(&self) -> bool {
        let state = self.shared().state();
        state.diagnostic == DiagnosticMode::Off && !state.desired.exiting
    }

    pub fn is_closed(&self) -> bool {
        self.shared().state().closed
    }

    pub fn observe(&self, event: HostStateEvent) -> bool {
        let mut state = self.shared().state();
        let (lease, event) = match event {
            HostStateEvent::ProcessChanged(lease) => (lease, LeaseEvent::Probe),
            HostStateEvent::NetworkChanged(lease) => (lease, LeaseEvent::NetworkChanged),
            HostStateEvent::CoreDisconnected(lease) => (lease, LeaseEvent::Disconnected),
            HostStateEvent::SleepChanged {
                session_id,
                sleeping,
            } => {
                if state.desired.exiting || state.snapshot.cursor.session_id != session_id {
                    return false;
                }
                let previous = state.desired.goal();
                state.desired.sleeping = sleeping;
                let goal = state.desired.goal();
                if goal != previous {
                    // A wake can arrive while the worker still owns suspend cleanup.
                    state.replace_operation(false, START_TIMEOUT).defer_start_deadline =
                        goal == Goal::Running;
                    self.shared().wake.notify_one();
                }
                return true;
            }
        };
        if state.lease.as_ref() != Some(&lease) {
            return false;
        }
        state.lease_event = state.lease_event.max(Some(event));
        state.lease_confirmed = false;
        self.shared().wake.notify_one();
        true
    }
}

struct Worker {
    shared: Arc<Shared>,
    boot: BootConfig,
    core: Arc<dyn CorePort>,
    takeover: Arc<dyn TakeoverPort>,
    permission: Arc<dyn PermissionPort>,
    launcher: Arc<dyn ProcessLauncher>,
    profiles: Option<Arc<dyn AppliedProfileSource>>,
    timing: ProcessTiming,
    lease: Option<ProcessLease>,
    takeover_dirty: bool,
    takeover_sequence: u64,
    fault: Option<AppError>,
    use_last_known_good: bool,
}

struct ConfiguredCore {
    primary: ProfileId,
    receipt: ApplyReceipt,
    observation: CoreObservation,
}

enum StartupFailure {
    Core(AppError),
    Takeover(AppError),
}

impl StartupFailure {
    fn into_error(self) -> AppError {
        match self {
            Self::Core(error) | Self::Takeover(error) => error,
        }
    }
}

struct TakeoverReconciliation {
    status: TakeoverState,
    error: Option<AppError>,
}

impl Worker {
    async fn run(mut self) {
        loop {
            let work = {
                let mut state = self.shared.state();
                if state.closed {
                    return;
                }
                if state.staging_profile {
                    None
                } else {
                    state.pending.as_mut().map(PendingOperation::arm_start_deadline)
                }
            };
            if let Some(operation) = work {
                let result = self.perform(operation).await;
                self.complete(operation, result);
                continue;
            }

            self.maintain().await;
            tokio::select! {
                () = self.shared.wake.notified() => {},
                () = tokio::time::sleep(self.timing.poll_interval),
                    if self.lease.is_some() || self.takeover_dirty => {},
            }
        }
    }

    async fn perform(&mut self, operation: Operation) -> Result<(), AppError> {
        if !self.shared.current(operation) {
            return Ok(());
        }
        if operation.goal == Goal::Running {
            let result = self.start(operation).await;
            if let Err(error) = &result
                && error.field.as_deref() == Some(START_DEADLINE_FIELD)
                && self.shared.expire_start(operation)
            {
                self.fault = Some(error.clone());
                let _ = self.cleanup().await;
            }
            return result;
        }
        self.fault = None;
        self.stop_owned().await
    }

    async fn start(&mut self, operation: Operation) -> Result<(), AppError> {
        operation.check_start_deadline()?;
        if !operation.restart && self.reuse_running_lease(operation).await? {
            return Ok(());
        }
        if !self.shared.current(operation) {
            return Ok(());
        }
        self.stop_owned().await?;
        operation.check_start_deadline()?;
        if self.shared.state().diagnostic == DiagnosticMode::Safe {
            return Err(self
                .fault
                .clone()
                .unwrap_or_else(|| AppError::new(ErrorCode::UnsupportedConfig)));
        }
        self.fault = None;
        if !self.shared.current(operation) {
            return Ok(());
        }

        let mut requirements = self.takeover_requirements(self.shared.state().desired.system_proxy);
        if let Some(profiles) = self.profiles.clone() {
            match self.startup_read(operation, profiles.saved_tun()).await {
                Ok(Some(tun)) => requirements.tun = tun.unwrap_or(requirements.tun),
                Ok(None) => return Ok(()),
                Err(error) => {
                    self.fault = Some(error.clone());
                    return Err(error);
                }
            }
        }
        if requirements.tun && !self.boot.capabilities.tun {
            let error = AppError {
                field: Some("tun".into()),
                ..AppError::new(ErrorCode::UnsupportedConfig)
            };
            self.fault = Some(error.clone());
            return Err(error);
        }
        #[cfg(windows)]
        let operation = if requirements.tun {
            let Some(extended) = self.shared.extend_windows_tun_start(operation)? else {
                return Ok(());
            };
            extended
        } else {
            operation
        };
        let intent = self.takeover_intent(requirements);
        if let Some(capability) = boot::permission(requirements) {
            self.shared
                .phase(RuntimePhase::AwaitingPermission { capability });
            let permission = self.permission.clone();
            match self
                .startup_read(operation, permission.authorize(&intent))
                .await
            {
                Ok(Some(())) => {}
                Ok(None) => return Ok(()),
                Err(error) => {
                    self.fault = Some(error.clone());
                    return Err(error);
                }
            }
        }
        self.launch_configured(operation, &intent).await
    }

    async fn reuse_running_lease(&mut self, operation: Operation) -> Result<bool, AppError> {
        if self.fault.is_some() {
            return Ok(false);
        }
        {
            let state = self.shared.state();
            if state.generation != operation.generation {
                return Ok(true);
            }
            if !matches!(state.snapshot.state.phase, RuntimePhase::Running {})
                || state.lease.is_none()
                || (!state.lease_confirmed && state.lease_event.is_none())
                || (state.snapshot.state.takeover.system_proxy == TakeoverStatus::On)
                    != self.takeover_requirements(state.desired.system_proxy).system_proxy
            {
                return Ok(false);
            }
        }
        let confirmation = self
            .confirm_running_lease(
                operation.generation,
                Some(operation.deadline),
                false,
                |state, _| {
                    state.finish(Ok(IntentDisposition::Applied));
                },
            )
            .await;
        if let Err(failure) = confirmation {
            let error = failure.into_error();
            if error.field.as_deref() == Some(START_DEADLINE_FIELD) {
                return Err(error);
            }
            self.fault = Some(error);
            return Ok(false);
        }
        Ok(true)
    }

    async fn confirm_running_lease(
        &mut self,
        generation: u64,
        deadline: Option<Instant>,
        mut needs_takeover: bool,
        on_confirm: impl FnOnce(&mut State, &broadcast::Sender<AppEvent>),
    ) -> Result<bool, StartupFailure> {
        let owned = self
            .lease
            .as_ref()
            .ok_or_else(|| StartupFailure::Core(retryable("coreExit")))?;
        let lease = owned.identity().clone();
        let takeover = owned.requirements();
        let mut report: Option<TakeoverReconciliation> = None;
        let mut observed = None;
        loop {
            let event = {
                let mut state = self.shared.state();
                if state.generation != generation {
                    state.lease_event = state.lease_event.max(observed);
                    return Ok(false);
                }
                if deadline.is_some_and(|limit| Instant::now() >= limit) {
                    return Err(StartupFailure::Takeover(start_deadline()));
                }
                state.lease_event.take()
            };
            observed = observed.max(event);
            let attempt = if needs_takeover || event == Some(LeaseEvent::NetworkChanged) {
                check_process(self.lease.as_mut(), event).map_err(StartupFailure::Core)?;
                needs_takeover = false;
                Some(self.reconcile(takeover).await)
            } else {
                None
            };

            let mut state = self.shared.state();
            if state.lease.as_ref() != Some(&lease) {
                return Err(StartupFailure::Core(retryable("coreLeaseChanged")));
            }
            if let Err(error) = check_process(self.lease.as_mut(), state.lease_event.max(event)) {
                state.lease_confirmed = false;
                return Err(StartupFailure::Core(error));
            }
            if let Some(attempt) = attempt {
                report = attempt.map_err(StartupFailure::Takeover)?;
            }
            let current = state.generation == generation;
            if !current || state.lease_event == Some(LeaseEvent::NetworkChanged) {
                if let Some(error) = report.as_mut().and_then(|report| report.error.take()) {
                    return Err(StartupFailure::Takeover(error));
                }
                if !current {
                    state.lease_event = state.lease_event.max(observed);
                    return Ok(false);
                }
                if deadline.is_none() {
                    return Ok(false);
                }
                continue;
            }
            if deadline.is_some_and(|limit| Instant::now() >= limit) {
                return Err(StartupFailure::Takeover(start_deadline()));
            }

            state.lease_event = None;
            state
                .publish_takeover(&self.shared.events, report)
                .map_err(StartupFailure::Takeover)?;
            state.lease_confirmed = true;
            on_confirm(&mut state, &self.shared.events);
            return Ok(true);
        }
    }

    async fn launch_configured(
        &mut self,
        operation: Operation,
        intent: &TakeoverIntent,
    ) -> Result<(), AppError> {
        let inputs = if self.use_last_known_good {
            self.boot
                .last_known_good
                .as_ref()
                .expect("selected known-good profile")
                .clone()
        } else if let Some(profiles) = self.profiles.clone() {
            match self
                .startup_read(operation, profiles.applied_inputs())
                .await
            {
                Ok(Some(inputs)) => inputs.unwrap_or_else(|| self.boot.primary.clone()),
                Ok(None) => return Ok(()),
                Err(error) => {
                    self.fault = Some(error.clone());
                    return Err(error);
                }
            }
        } else {
            self.boot.primary.clone()
        };
        let Err(mut failure) = self.launch(operation, intent, inputs).await else {
            return Ok(());
        };
        let mut used_fallback = false;
        if let StartupFailure::Core(error) = &failure
            && !recoverable_start_error(error)
            && !operation.start_expired()
            && !self.use_last_known_good
            && self.shared.current(operation)
            && let Some(inputs) = self.boot.last_known_good.clone()
        {
            if let Err(cleanup_error) = self.cleanup().await {
                self.record_start_failure(operation, error, !repairable_config_error(error));
                return Err(cleanup_error);
            }
            operation.check_start_deadline()?;
            match self.launch(operation, intent, inputs).await {
                Ok(started) => {
                    self.use_last_known_good = started;
                    return Ok(());
                }
                Err(error) => failure = error,
            }
            used_fallback = true;
        }
        let (error, diagnostic) = match failure {
            StartupFailure::Core(error) => {
                let diagnostic = !recoverable_start_error(&error) && !repairable_config_error(&error);
                (error, diagnostic)
            }
            StartupFailure::Takeover(error) => (error, used_fallback),
        };
        if error.field.as_deref() == Some(START_DEADLINE_FIELD) {
            return Err(error);
        }
        if !self.record_start_failure(operation, &error, diagnostic) {
            return Ok(());
        }
        self.cleanup().await?;
        Err(error)
    }

    fn record_start_failure(
        &mut self,
        operation: Operation,
        error: &AppError,
        diagnostic: bool,
    ) -> bool {
        let mut state = self.shared.state();
        if state.generation != operation.generation {
            return false;
        }
        self.fault = Some(error.clone());
        if diagnostic {
            state.diagnostic = DiagnosticMode::CleaningUp;
        }
        true
    }

    async fn launch(
        &mut self,
        operation: Operation,
        intent: &TakeoverIntent,
        mut inputs: ProfileInputs,
    ) -> Result<bool, StartupFailure> {
        operation
            .check_start_deadline()
            .map_err(StartupFailure::Core)?;
        {
            let mut state = self.shared.state();
            if state.generation != operation.generation {
                return Ok(false);
            }
            if let Some(port) = state.desired.temporary_port {
                inputs.overrides.mixed_port = Some(port);
            }
            state.publish(
                &self.shared.events,
                RuntimeDelta::Phase {
                    phase: RuntimePhase::Starting {},
                },
            );
        }
        let launcher = self.launcher.clone();
        let Some(lease) = self
            .startup_read(operation, async {
                ProcessLease::spawn(launcher.as_ref(), intent)
                    .await
                    .map_err(|error| {
                        if intent.desired.tun
                            && error.kind() == std::io::ErrorKind::PermissionDenied
                        {
                            AppError {
                                field: Some("tun".into()),
                                retryable: true,
                                ..AppError::new(ErrorCode::PermissionDenied)
                            }
                        } else {
                            retryable("coreStart")
                        }
                    })
            })
            .await
            .map_err(StartupFailure::Core)?
        else {
            return Ok(false);
        };
        {
            let mut state = self.shared.state();
            state.lease = Some(lease.identity().clone());
            state.lease_event = None;
            state.lease_confirmed = false;
        }
        self.lease = Some(lease);

        let Some(configured) = self
            .configure_core(operation, inputs)
            .await
            .map_err(StartupFailure::Core)?
        else {
            return Ok(false);
        };
        self.confirm_running_lease(
            operation.generation,
            Some(operation.deadline),
            true,
            |state, events| {
                let mut config = state.snapshot.state.config.clone();
                config.primary_profile = Some(configured.primary);
                config.active_source_ids = configured.receipt.active_source_ids.clone();
                config.running_revision = configured.receipt.running_revision.clone();
                config.latest_apply = Some(configured.receipt);
                state.publish(
                    events,
                    RuntimeDelta::Applied {
                        core: Box::new(configured.observation),
                        config: Box::new(config),
                    },
                );
                state.publish(
                    events,
                    RuntimeDelta::Phase {
                        phase: RuntimePhase::Running {},
                    },
                );
                state.finish(Ok(IntentDisposition::Applied));
            },
        )
        .await
    }

    async fn configure_core(
        &mut self,
        operation: Operation,
        inputs: ProfileInputs,
    ) -> Result<Option<ConfiguredCore>, AppError> {
        let core = self.core.clone();
        let Some(before) = self.startup_read(operation, core.snapshot()).await? else {
            return Ok(None);
        };
        let Some(candidate) = self.startup_read(operation, core.prepare(inputs)).await? else {
            return Ok(None);
        };
        if !self.check_start(operation)? {
            return Ok(None);
        }
        let primary = candidate.primary_profile.clone();
        let revision = candidate.revision.clone();
        let (receipt, timeout) = self
            .shared
            .settle(
                "coreActivateUnsettled",
                MUTATION_TIMEOUT,
                core.activate(before.running_revision, candidate),
            )
            .await;
        let receipt = timeout.map_or(receipt, Err)?;
        let Some(after) = self.startup_read(operation, core.snapshot()).await? else {
            return Ok(None);
        };
        if after.observation.status != CoreStatus::Ready
            || after.running_revision.as_ref() != Some(&revision)
            || receipt.running_revision != after.running_revision
        {
            return Err(AppError::new(ErrorCode::VersionConflict));
        }
        Ok(Some(ConfiguredCore {
            primary,
            receipt,
            observation: after.observation,
        }))
    }

    fn check_start(&mut self, operation: Operation) -> Result<bool, AppError> {
        let state = self.shared.state();
        if state.generation != operation.generation {
            return Ok(false);
        }
        operation.check_start_deadline()?;
        check_process(self.lease.as_mut(), state.lease_event).map(|()| true)
    }

    fn confirmed_exit(&mut self) -> bool {
        self.lease
            .as_mut()
            .is_some_and(ProcessLease::confirmed_exit)
    }

    async fn startup_read<T>(
        &mut self,
        operation: Operation,
        read: impl Future<Output = Result<T, AppError>>,
    ) -> Result<Option<T>, AppError> {
        let interrupted = async {
            while self.check_start(operation)? {
                tokio::select! {
                    () = self.shared.wake.notified() => {},
                    () = tokio::time::sleep(self.timing.poll_interval), if self.lease.is_some() => {},
                }
            }
            Ok(None)
        };
        tokio::select! {
            biased;
            result = interrupted => result,
            () = sleep_until(operation.deadline) => Err(start_deadline()),
            result = read => result.map(Some),
        }
    }

    fn complete(&self, operation: Operation, result: Result<(), AppError>) {
        let mut state = self.shared.state();
        if state.generation != operation.generation {
            return;
        }
        let phase = match &result {
            Ok(()) if operation.goal == Goal::Running => None,
            Ok(()) => {
                state.closed = operation.goal == Goal::Exited;
                Some(operation.goal.idle_phase())
            }
            Err(error) => {
                if operation.goal == Goal::Running {
                    state.desired.running = false;
                }
                Some(RuntimePhase::Failed {
                    error: error.clone(),
                })
            }
        };
        if let Some(phase) = phase {
            state.publish(&self.shared.events, RuntimeDelta::Phase { phase });
        }
        state.finish(result.map(|()| IntentDisposition::Applied));
    }

    async fn maintain(&mut self) {
        let (goal, generation) = {
            let state = self.shared.state();
            if state.pending.is_some() || state.staging_profile {
                return;
            }
            (state.desired.goal(), state.generation)
        };
        if goal == Goal::Running {
            if let Err(failure) = self
                .confirm_running_lease(generation, None, false, |_, _| {})
                .await
            {
                let error = failure.into_error();
                self.fault = Some(error.clone());
                {
                    let mut state = self.shared.state();
                    state.lease_confirmed = false;
                    if generation != state.generation {
                        return;
                    }
                    state.desired.running = false;
                    state.publish(
                        &self.shared.events,
                        RuntimeDelta::Phase {
                            phase: RuntimePhase::Stopping {},
                        },
                    );
                }
                let _ = self.cleanup().await;
                let mut state = self.shared.state();
                if state.generation == generation {
                    state.publish(
                        &self.shared.events,
                        RuntimeDelta::Phase {
                            phase: RuntimePhase::Failed { error },
                        },
                    );
                }
            }
            return;
        }
        if self.confirmed_exit()
            || self.takeover_dirty
            || (goal == Goal::Exited && self.lease.is_some())
        {
            let _ = self.cleanup().await;
        }
        if self.lease.is_none() && !self.takeover_dirty {
            let mut state = self.shared.state();
            if state.generation == generation && state.pending.is_none() {
                let phase = match &self.fault {
                    Some(error) => RuntimePhase::Failed {
                        error: error.clone(),
                    },
                    None => goal.idle_phase(),
                };
                state.closed = goal == Goal::Exited;
                state.publish(&self.shared.events, RuntimeDelta::Phase { phase });
                if state.closed {
                    self.shared.wake.notify_one();
                }
            }
        }
    }

    async fn stop_owned(&mut self) -> Result<(), AppError> {
        if self.lease.is_some() || self.takeover_dirty {
            self.shared.phase(RuntimePhase::Stopping {});
            self.cleanup().await?;
        }
        Ok(())
    }

    async fn restore_takeover(&mut self) -> Result<(), AppError> {
        self.reconcile(TakeoverRequirements::default())
            .await
            .and_then(|report| {
                self.shared
                    .state()
                    .publish_takeover(&self.shared.events, report)
            })
    }

    async fn cleanup(&mut self) -> Result<(), AppError> {
        let mut takeover = self.restore_takeover().await;
        let confirmed = if let Some(lease) = &mut self.lease {
            let snapshot = self.shared.state().snapshot.clone();
            let config = &snapshot.state.config;
            if config.running_revision.is_some() && !lease.confirmed_exit() {
                self.core
                    .archive_recent_connections(lease.identity().pid, config)
                    .await;
            }
            if !lease.stop(self.timing).await {
                return Err(retryable("processExitUnconfirmed"));
            }
            self.lease = None;
            // A dying Core can fail the listener RPC even after Windows restores its network settings.
            if takeover.is_err() {
                takeover = self.restore_takeover().await;
            }
            true
        } else {
            false
        };
        let mut state = self.shared.state();
        if confirmed {
            state.lease = None;
            state.lease_event = None;
            state.lease_confirmed = false;
            let mut config = state.snapshot.state.config.clone();
            config.running_revision = None;
            config.active_source_ids.clear();
            state.publish(
                &self.shared.events,
                RuntimeDelta::Applied {
                    core: Box::new(boot::stopped_core()),
                    config: Box::new(config),
                },
            );
        }
        if takeover.is_ok() && state.diagnostic == DiagnosticMode::CleaningUp {
            state.enter_safe_mode(&self.shared.events);
        }
        takeover
    }

    fn takeover_intent(&mut self, desired: TakeoverRequirements) -> TakeoverIntent {
        self.takeover_sequence += 1;
        TakeoverIntent {
            session_id: self.shared.state().snapshot.cursor.session_id.clone(),
            sequence: Sequence(self.takeover_sequence.to_string()),
            desired,
        }
    }

    fn takeover_requirements(&self, system_proxy: bool) -> TakeoverRequirements {
        TakeoverRequirements {
            system_proxy: self.boot.takeover.system_proxy || system_proxy,
            ..self.boot.takeover
        }
    }

    async fn reconcile(
        &mut self,
        desired: TakeoverRequirements,
    ) -> Result<Option<TakeoverReconciliation>, AppError> {
        let restoring = desired == TakeoverRequirements::default();
        if restoring && !self.takeover_dirty {
            return Ok(None);
        }
        self.takeover_dirty = true;
        let intent = self.takeover_intent(desired);
        let session_id = intent.session_id.clone();
        let sequence = intent.sequence.clone();
        let budget = MUTATION_TIMEOUT;
        #[cfg(windows)]
        let budget = if desired.tun {
            WINDOWS_TUN_TAKEOVER_TIMEOUT
        } else {
            budget
        };
        let (report, timeout) = self
            .shared
            .settle("takeoverUnsettled", budget, self.takeover.reconcile(intent))
            .await;
        let report = report?;
        if report.session_id != session_id || report.sequence != sequence {
            return Err(AppError::new(ErrorCode::StaleSession));
        }
        let status = report.status;
        let matches = [
            (desired.local_listener, status.local_listener),
            (desired.system_proxy, status.system_proxy),
            (desired.tun, status.tun),
            (desired.vpn, status.vpn),
            (desired.vpn_http_proxy, status.vpn_http_proxy),
        ]
        .into_iter()
        .all(|(enabled, status)| {
            if enabled {
                status == TakeoverStatus::On
            } else {
                matches!(status, TakeoverStatus::Off | TakeoverStatus::Unsupported)
            }
        });
        self.takeover_dirty = !matches || !restoring;
        let error = if !restoring && timeout.is_some() {
            timeout
        } else if matches {
            None
        } else {
            Some(
                report
                    .issues
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| retryable("takeover")),
            )
        };
        Ok(Some(TakeoverReconciliation { status, error }))
    }
}

fn check_process(
    lease: Option<&mut ProcessLease>,
    event: Option<LeaseEvent>,
) -> Result<(), AppError> {
    match (lease.map(ProcessLease::poll_exited), event) {
        (Some(Ok(true)), _) => Err(retryable("coreExit")),
        (_, Some(LeaseEvent::Disconnected)) => Err(retryable("coreDisconnected")),
        (Some(Err(_)), _) => Err(retryable("coreProcessStatus")),
        _ => Ok(()),
    }
}

fn start_deadline() -> AppError {
    retryable(START_DEADLINE_FIELD)
}

fn recoverable_start_error(error: &AppError) -> bool {
    error.code == ErrorCode::PortInUse
        || (error.code == ErrorCode::PermissionDenied && error.field.as_deref() == Some("tun"))
        || (error.code == ErrorCode::NetworkUnavailable && error.field.as_deref() == Some("dnsBootstrap"))
}

fn repairable_config_error(error: &AppError) -> bool {
    matches!(error.code, ErrorCode::ValidationFailed | ErrorCode::UnsupportedConfig)
        && (error.profile_id.is_some()
            || matches!(error.field.as_deref(), Some("enabledIds" | "sources"))
            || error.field.as_deref().is_some_and(|field| {
                field.starts_with("overrides.")
                    || field == "applicationRules"
                    || field.starts_with("applicationRules.")
            }))
}

fn retryable(field: &str) -> AppError {
    AppError {
        retryable: true,
        field: Some(field.into()),
        ..AppError::new(ErrorCode::NetworkUnavailable)
    }
}
