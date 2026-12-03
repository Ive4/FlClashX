use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use flclash_config_data::ProfileStore;
use flclash_contracts::{
    config::{ApplyReceipt, ProfileInputs},
    model::{AppError, ErrorCode, ProfileId, ProfileRevision},
    ports::{
        CorePort, PreparedConfig, TakeoverIntent, TakeoverPort, TakeoverReport,
        TakeoverRequirements,
    },
    runtime::{ActiveConfig, CoreSnapshot, TakeoverState, TakeoverStatus},
};
#[cfg(windows)]
use flclash_contracts::model::SessionId;
use flclash_core_adapter::{
    CoreRpc, FramedCoreRpc, RpcError, RustCoreClient,
    records::{CoreRecords, RecordSnapshot},
};
use flclash_desktop_host::{CommandLauncher, PermissionPort, ProcessHandle, ProcessLauncher};
use serde_json::{Value, json};
#[cfg(windows)]
use tokio::net::windows::named_pipe::{NamedPipeServer as Stream, ServerOptions};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream as Stream};
use tokio::{
    process::Command,
    sync::{Mutex as AsyncMutex, watch},
    time::timeout,
};
#[cfg(windows)]
use uuid::Uuid;

#[cfg(windows)]
pub(crate) type WindowsProxy = flclash_platform_windows::WindowsTakeover<
    flclash_platform_windows::WinInetProxy,
    flclash_platform_windows::WindowsHelper,
>;

const RPC_TIMEOUT: Duration = Duration::from_secs(4);
#[cfg(windows)]
const TUN_LISTENER_START_TIMEOUT: Duration = Duration::from_secs(20);
const RECENT_ARCHIVE_TIMEOUT: Duration = Duration::from_millis(500);
const PROBE_TIMEOUT: Duration = Duration::from_secs(185);
const PROFILE_ACTIVATION_TIMEOUT: Duration = Duration::from_secs(60);
const EPHEMERAL_REWRITE: &str = "--ephemeral-rewrite";
const VALIDATE_REWRITE: &str = "--validate-rewrite";

type Ready = watch::Receiver<Option<Result<LeaseRpc, AppError>>>;
type ActiveChild = Arc<Mutex<Option<ChildConnection>>>;

struct ChildConnection {
    pid: u32,
    ready: Ready,
    #[cfg(windows)]
    tun_session: Option<SessionId>,
}

pub(crate) struct Sidecar {
    executable: PathBuf,
    home: PathBuf,
    profiles: Option<Arc<ProfileStore>>,
    child: ActiveChild,
    recent_history: Mutex<Option<Arc<RecordSnapshot>>>,
    #[cfg(windows)]
    windows_proxy: Option<WindowsProxy>,
    pub(crate) mutations: AsyncMutex<()>,
}

impl Sidecar {
    pub(crate) fn new(
        executable: PathBuf,
        home: PathBuf,
        profiles: Option<Arc<ProfileStore>>,
        #[cfg(windows)] windows_proxy: Option<WindowsProxy>,
    ) -> Self {
        Self {
            executable,
            home,
            profiles,
            child: Arc::default(),
            recent_history: Mutex::default(),
            #[cfg(windows)]
            windows_proxy,
            mutations: AsyncMutex::new(()),
        }
    }

    pub(crate) fn supports_system_proxy(&self) -> bool {
        #[cfg(windows)]
        return self.windows_proxy.is_some();
        #[cfg(not(windows))]
        false
    }

    pub(crate) fn recent_history(&self) -> Option<Arc<RecordSnapshot>> {
        self.recent_history.lock().unwrap().clone()
    }

    async fn set_local_listener(&self, running: bool, pid: Option<u32>) -> Result<(), AppError> {
        let has_child = self.child.lock().unwrap().is_some();
        if has_child || running {
            let method = if running { "startListener" } else { "stopListener" };
            let deadline = RPC_TIMEOUT;
            #[cfg(windows)]
            let deadline = if running && pid.is_some() {
                TUN_LISTENER_START_TIMEOUT
            } else {
                deadline
            };
            if self
                .rpc(pid)
                .await?
                .call_with_deadline(method, Value::Null, deadline)
                .await?
                != true
            {
                return Err(RpcError::Protocol.into());
            }
        }
        Ok(())
    }

    pub(crate) async fn rpc(&self, pid: Option<u32>) -> Result<LeaseRpc, AppError> {
        let mut ready = self
            .child
            .lock()
            .unwrap()
            .as_ref()
            .filter(|child| pid.is_none_or(|pid| pid == child.pid))
            .map(|child| child.ready.clone())
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
        ready
            .wait_for(Option::is_some)
            .await
            .map_err(|_| AppError::from(RpcError::Transport))?
            .clone()
            .expect("connection result")
    }

    pub(crate) async fn validate_stopped_profile(
        &self,
        inputs: ProfileInputs,
        authored: &[ProfileId],
    ) -> Result<(), AppError> {
        self.prepare_isolated(inputs, Some(authored)).await.map(|_| ())
    }

    pub(crate) async fn preview_profile(&self, inputs: ProfileInputs) -> Result<PreparedConfig, AppError> {
        self.prepare_isolated(inputs, None).await
    }

    async fn prepare_isolated(
        &self,
        inputs: ProfileInputs,
        validate_authored: Option<&[ProfileId]>,
    ) -> Result<PreparedConfig, AppError> {
        if !self.executable.is_absolute() {
            return Err(RpcError::Transport.into());
        }
        let validation_home = tempfile::tempdir().map_err(|_| RpcError::Transport)?;
        let (endpoint, address) = Endpoint::bind().map_err(|_| RpcError::Transport)?;
        let mut command = Command::new(&self.executable);
        command
            .arg(address)
            .arg(if validate_authored.is_some() { VALIDATE_REWRITE } else { EPHEMERAL_REWRITE })
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        let mut child = command.spawn().map_err(|_| RpcError::Transport)?;
        let pid = child.id().ok_or(RpcError::Transport)?;
        let result: Result<PreparedConfig, AppError> = async {
            let rpc = connect_ephemeral(endpoint, pid, validation_home.path()).await?;
            let candidate = self.prepare_loopback(rpc.clone(), inputs).await?;
            if let Some(authored) = validate_authored {
                require_authored_sources(&candidate, authored)?;
                let document: Value = serde_json::from_str(&candidate.compiled_content)
                    .map_err(|_| RpcError::Protocol)?;
                if rpc.call("validateRewriteActivation", json!({"revision":candidate.revision,"document":document}))
                    .await? != true
                {
                    return Err(RpcError::Protocol.into());
                }
            }
            Ok(candidate)
        }
        .await;
        let exited = timeout(RPC_TIMEOUT, child.kill())
            .await
            .map_err(|_| RpcError::Transport)?
            .map_err(|_| AppError::from(RpcError::Transport));
        result.and_then(|candidate| exited.map(|()| candidate))
    }
}

pub(crate) fn require_authored_sources(
    candidate: &PreparedConfig,
    authored: &[ProfileId],
) -> Result<(), AppError> {
    for id in authored {
        if let Some(issue) = candidate
            .issues
            .iter()
            .find(|issue| issue.profile_id.as_ref() == Some(id))
        {
            return Err(issue.clone());
        }
        if !candidate.active_source_ids.contains(id) {
            return Err(AppError {
                field: Some("sources".into()),
                profile_id: Some(id.clone()),
                ..AppError::new(ErrorCode::ValidationFailed)
            });
        }
    }
    Ok(())
}

async fn connect_ephemeral(
    endpoint: Endpoint,
    pid: u32,
    home: &Path,
) -> Result<LeaseRpc, RpcError> {
    let stream = timeout(RPC_TIMEOUT, endpoint.accept(pid))
        .await
        .map_err(|_| RpcError::Transport)?
        .map_err(|_| RpcError::Transport)?;
    let rpc = LeaseRpc(Arc::new(Transport {
        rpc: FramedCoreRpc::new(stream, home, RPC_TIMEOUT),
        disconnected: AtomicBool::new(false),
    }));
    if rpc
        .call("initClash", json!({"home-dir":home,"version":35}))
        .await?
        != json!({"runtime-storage":"memory"})
    {
        return Err(RpcError::Protocol);
    }
    Ok(rpc)
}

#[derive(Clone)]
pub(crate) struct LeaseRpc(Arc<Transport>);

struct Transport {
    rpc: FramedCoreRpc<Stream>,
    disconnected: AtomicBool,
}

impl LeaseRpc {
    pub(crate) fn disconnected(&self) -> bool {
        self.0.disconnected.load(Ordering::Relaxed)
    }

    async fn call_with_deadline(
        &self,
        method: &'static str,
        arguments: Value,
        deadline: Duration,
    ) -> Result<Value, RpcError> {
        let result = self
            .0
            .rpc
            .call_with_deadline(method, arguments, deadline)
            .await;
        if matches!(result, Err(RpcError::Transport)) {
            self.0.disconnected.store(true, Ordering::Relaxed);
        }
        result
    }
}

#[async_trait]
impl CoreRpc for LeaseRpc {
    async fn call(&self, method: &'static str, arguments: Value) -> Result<Value, RpcError> {
        let deadline = match method {
            "testGroupMemberDelay" => PROBE_TIMEOUT,
            "setupConfig" if arguments["rewrite"]["retainPrevious"] == true => {
                PROFILE_ACTIVATION_TIMEOUT
            }
            "rollbackRewriteActivation" => PROFILE_ACTIVATION_TIMEOUT,
            _ => RPC_TIMEOUT,
        };
        self.call_with_deadline(method, arguments, deadline).await
    }
}

#[async_trait]
impl ProcessLauncher for Sidecar {
    async fn spawn(&self, intent: &TakeoverIntent) -> io::Result<Box<dyn ProcessHandle>> {
        let (endpoint, address) = Endpoint::bind()?;
        let (child, cancelled): (Box<dyn ProcessHandle>, Option<watch::Receiver<bool>>) =
            if intent.desired.tun {
                #[cfg(windows)]
                {
                    let permission_denied = |_| io::Error::from(io::ErrorKind::PermissionDenied);
                    let authorization = flclash_platform_windows::WindowsHelper
                        .authorize_tun(&self.executable, &intent.session_id)
                        .await
                        .map_err(permission_denied)?;
                    let (child, cancelled) = crate::windows_tun::TunChild::spawn(
                        &self.executable,
                        &address,
                        &intent.session_id,
                        &endpoint.0,
                    )
                    .await?;
                    authorization
                        .authorize_core(child.process_id())
                        .await
                        .map_err(permission_denied)?;
                    (Box::new(child), Some(cancelled))
                }
                #[cfg(not(windows))]
                return Err(io::ErrorKind::PermissionDenied.into());
            } else {
                let child = CommandLauncher::new(
                    self.executable.clone(),
                    vec![address.into(), EPHEMERAL_REWRITE.into()],
                )?
                .spawn(intent)
                .await?;
                (child, None)
            };
        let pid = child.pid();
        let (sender, ready) = watch::channel(None);
        *self.child.lock().unwrap() = Some(ChildConnection {
            pid,
            ready,
            #[cfg(windows)]
            tun_session: intent.desired.tun.then(|| intent.session_id.clone()),
        });
        let home = self.home.clone();
        tokio::spawn(async move {
            let connected = connect_ephemeral(endpoint, pid, &home);
            let result = match cancelled {
                Some(mut cancelled) => tokio::select! {
                    biased;
                    _ = cancelled.wait_for(|closed| *closed) => Err(RpcError::Transport),
                    result = connected => result,
                },
                None => connected.await,
            };
            let _ = sender.send(Some(result.map_err(AppError::from)));
        });
        Ok(Box::new(OwnedChild {
            child,
            active: self.child.clone(),
        }))
    }
}

struct OwnedChild {
    child: Box<dyn ProcessHandle>,
    active: ActiveChild,
}

impl ProcessHandle for OwnedChild {
    fn pid(&self) -> u32 {
        self.child.pid()
    }
    fn try_exited(&mut self) -> io::Result<bool> {
        let exited = self.child.try_exited()?;
        if exited {
            let mut active = self.active.lock().unwrap();
            if active.as_ref().is_some_and(|child| child.pid == self.pid()) {
                *active = None;
            }
        }
        Ok(exited)
    }
    fn terminate(&mut self) -> io::Result<()> {
        self.child.terminate()
    }
}

#[cfg(windows)]
struct Endpoint(Stream);

#[cfg(windows)]
impl Endpoint {
    fn bind() -> io::Result<(Self, String)> {
        let address = format!(r"\\.\pipe\FlClashCore_{}", Uuid::new_v4());
        let server = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&address)?;
        Ok((Self(server), address))
    }

    async fn accept(self, pid: u32) -> io::Result<Stream> {
        self.0.connect().await?;
        if pipe_peer(&self.0)? != pid {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(self.0)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn pipe_peer(pipe: &Stream) -> io::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
    let mut pid = 0;
    // The connected pipe stays alive, and GetNamedPipeClientProcessId writes one u32.
    if unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pid)
}

#[cfg(unix)]
struct Endpoint {
    listener: UnixListener,
    _directory: tempfile::TempDir,
}

#[cfg(unix)]
impl Endpoint {
    fn bind() -> io::Result<(Self, String)> {
        let directory = tempfile::Builder::new().prefix("fc-").tempdir_in("/tmp")?;
        let path = directory.path().join("core.sock");
        let listener = UnixListener::bind(&path)?;
        let address = path
            .into_os_string()
            .into_string()
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok((
            Self {
                listener,
                _directory: directory,
            },
            address,
        ))
    }

    async fn accept(self, pid: u32) -> io::Result<Stream> {
        let (stream, _) = self.listener.accept().await?;
        if stream
            .peer_cred()?
            .pid()
            .and_then(|peer| u32::try_from(peer).ok())
            != Some(pid)
        {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(stream)
    }
}

impl Sidecar {
    pub(crate) async fn prepare_loopback(
        &self,
        rpc: LeaseRpc,
        mut inputs: ProfileInputs,
    ) -> Result<PreparedConfig, AppError> {
        let user_agent = match &self.profiles {
            Some(profiles) => {
                let profiles = profiles.clone();
                tokio::task::spawn_blocking(move || profiles.subscription_user_agent())
                    .await
                    .map_err(|_| RpcError::Transport)??
            }
            None => Default::default(),
        };
        inputs.overrides.allow_lan = Some(false);
        let mut prepared = RustCoreClient::new(rpc)
            .prepare_with_provider_user_agent(inputs, user_agent.header_value())
            .await?;
        let mut document: serde_json::Map<String, Value> =
            serde_json::from_str(&prepared.compiled_content).map_err(|_| RpcError::Protocol)?;
        for key in [
            "external-controller",
            "external-controller-tls",
            "external-controller-unix",
            "external-controller-pipe",
            "listeners",
            "redir-port",
            "tproxy-port",
            "port",
            "socks-port",
        ] {
            document.remove(key);
        }
        document.insert("bind-address".into(), json!("127.0.0.1"));
        document.insert("tun".into(), json!({"enable":false}));
        if let Some(dns) = document.get_mut("dns").and_then(Value::as_object_mut) {
            dns.remove("listen");
        }
        if document
            .get("mixed-port")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            == 0
        {
            document.insert("mixed-port".into(), json!(7890));
        }
        prepared.compiled_content = Value::Object(document).to_string();
        Ok(prepared)
    }
}

#[async_trait]
impl CorePort for Sidecar {
    async fn prepare(&self, inputs: ProfileInputs) -> Result<PreparedConfig, AppError> {
        self.prepare_loopback(self.rpc(None).await?, inputs).await
    }

    async fn activate(
        &self,
        expected: Option<ProfileRevision>,
        candidate: PreparedConfig,
    ) -> Result<ApplyReceipt, AppError> {
        let _guard = self.mutations.lock().await;
        RustCoreClient::new(self.rpc(None).await?)
            .activate(expected, candidate)
            .await
    }

    async fn snapshot(&self) -> Result<CoreSnapshot, AppError> {
        RustCoreClient::new(self.rpc(None).await?).snapshot().await
    }

    async fn archive_recent_connections(&self, owner_pid: u32, config: &ActiveConfig) {
        let capture = async {
            let _guard = self.mutations.lock().await;
            let rpc = self.rpc(Some(owner_pid)).await?;
            CoreRecords::new(&rpc, config).capture_recent().await
        };
        if let Ok(Ok(mut snapshot)) = timeout(RECENT_ARCHIVE_TIMEOUT, capture).await {
            let mut history = self.recent_history.lock().unwrap();
            if let Some(prior) = history.as_ref() {
                snapshot.include_prior_recent(prior);
            }
            *history = Some(Arc::new(snapshot));
        }
    }
}

impl Sidecar {
    #[cfg(windows)]
    pub(crate) async fn register_tun(&self) -> Result<(), AppError> {
        let helper = flclash_platform_windows::WindowsHelper;
        if let Some(registration) = helper.prepare_tun_registration(&self.executable).await? {
            crate::windows_tun::install_helper(registration)
                .await
                .map_err(|error| {
                    let code = if error.kind() == io::ErrorKind::PermissionDenied {
                        ErrorCode::PermissionDenied
                    } else {
                        ErrorCode::NetworkUnavailable
                    };
                    AppError {
                        field: Some("helper".into()),
                        retryable: true,
                        ..AppError::new(code)
                    }
                })?;
        }
        helper.probe_tun(&self.executable).await
    }

    fn validate_takeover(&self, desired: TakeoverRequirements) -> Result<(), AppError> {
        if desired
            != (TakeoverRequirements {
                local_listener: desired.local_listener,
                system_proxy: desired.local_listener && desired.system_proxy && self.supports_system_proxy(),
                tun: cfg!(windows) && desired.local_listener && desired.tun,
                ..Default::default()
            })
        {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        Ok(())
    }

    #[cfg(windows)]
    fn tun_core_pid(&self, session: &SessionId) -> Result<u32, AppError> {
        self.child
            .lock()
            .unwrap()
            .as_ref()
            .filter(|child| child.tun_session.as_ref() == Some(session))
            .map(|child| child.pid)
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))
    }

    #[cfg(windows)]
    async fn reconcile_windows(
        &self,
        proxy: &WindowsProxy,
        intent: TakeoverIntent,
    ) -> Result<TakeoverReport, AppError> {
        use flclash_platform_windows::{TunTarget, session_adapter_id};

        proxy.bind_session(intent.session_id.clone())?;
        if !intent.desired.local_listener {
            let restored = proxy.reconcile_core(intent, None, None).await;
            let stopped = self.set_local_listener(false, None).await;
            return restored.and_then(|report| stopped.map(|()| report));
        }

        let core_pid = intent.desired.tun
            .then(|| self.tun_core_pid(&intent.session_id))
            .transpose()?;
        self.set_local_listener(true, core_pid).await?;
        let listener = if intent.desired.system_proxy {
            let rpc = self.rpc(core_pid).await?;
            let revision = RustCoreClient::new(rpc.clone())
                .snapshot().await?.running_revision
                .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
            let (listener, authentication) = crate::subscription_proxy::local_proxy_endpoint(&rpc, &revision).await?;
            if authentication {
                return Err(AppError {
                    field: Some("systemProxyAuthentication".into()),
                    ..AppError::new(ErrorCode::UnsupportedConfig)
                });
            }
            Some(listener)
        } else {
            None
        };
        let tun = if let Some(core_pid) = core_pid {
            let session = intent.session_id.clone();
            let adapter = tokio::task::spawn_blocking(move || session_adapter_id(&session))
                .await
                .ok()
                .and_then(Result::ok)
                .ok_or_else(|| AppError {
                    field: Some("tun".into()),
                    retryable: true,
                    ..AppError::new(ErrorCode::NetworkUnavailable)
                })?;
            Some(TunTarget {
                core_pid,
                adapter,
                resolver: None,
            })
        } else {
            None
        };
        proxy.reconcile_core(intent, listener, tun).await
    }
}

#[async_trait]
impl PermissionPort for Sidecar {
    async fn authorize(&self, intent: &TakeoverIntent) -> Result<(), AppError> {
        self.validate_takeover(intent.desired)?;
        #[cfg(windows)]
        if intent.desired.tun {
            flclash_platform_windows::WindowsHelper
                .authorize_tun(&self.executable, &intent.session_id)
                .await?;
        }
        Ok(())
    }
}

#[async_trait]
impl TakeoverPort for Sidecar {
    async fn reconcile(&self, intent: TakeoverIntent) -> Result<TakeoverReport, AppError> {
        self.validate_takeover(intent.desired)?;
        let _guard = self.mutations.lock().await;
        let running = intent.desired.local_listener;
        #[cfg(windows)]
        if let Some(proxy) = &self.windows_proxy
            && (intent.desired.system_proxy || intent.desired.tun || !running)
        {
            return self.reconcile_windows(proxy, intent).await;
        }
        if intent.desired.tun {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        self.set_local_listener(running, None).await?;
        Ok(TakeoverReport {
            session_id: intent.session_id,
            sequence: intent.sequence,
            status: TakeoverState {
                local_listener: if running {
                    TakeoverStatus::On
                } else {
                    TakeoverStatus::Off
                },
                system_proxy: TakeoverStatus::Off,
                tun: TakeoverStatus::Off,
                vpn: TakeoverStatus::Off,
                vpn_http_proxy: TakeoverStatus::Off,
            },
            issues: Vec::new(),
        })
    }
}

#[cfg(all(test, windows))]
mod windows_permission_tests {
    use super::*;
    use flclash_contracts::model::{Sequence, SessionId};

    #[tokio::test]
    async fn tun_checks_the_protected_package_before_allowing_a_connection() {
        let directory = tempfile::tempdir().unwrap();
        let sidecar = Sidecar::new(directory.path().join("FlClashCore.exe"), directory.path().to_owned(), None, None);
        assert_eq!(
            sidecar.register_tun().await.unwrap_err().code,
            ErrorCode::SignatureInvalid
        );
        let mut intent = TakeoverIntent {
            session_id: SessionId(Uuid::new_v4()),
            sequence: Sequence("1".into()),
            desired: TakeoverRequirements {
                local_listener: true,
                ..Default::default()
            },
        };
        sidecar.authorize(&intent).await.unwrap();

        intent.desired.tun = true;
        let denied = sidecar.authorize(&intent).await.unwrap_err();
        assert_eq!(denied.code, ErrorCode::SignatureInvalid);
        assert_eq!(denied.field.as_deref(), Some("bundle"));
        assert!(sidecar.child.lock().unwrap().is_none());
        let failed_to_spawn = sidecar.spawn(&intent).await.err().unwrap();
        assert_eq!(failed_to_spawn.kind(), io::ErrorKind::PermissionDenied);
        assert!(sidecar.child.lock().unwrap().is_none());

        intent.session_id = SessionId(Uuid::nil());
        let malformed = sidecar.authorize(&intent).await.unwrap_err();
        assert_eq!(malformed.code, ErrorCode::ValidationFailed);
    }

    #[test]
    fn takeover_uses_only_the_tun_core_for_its_session() {
        let directory = tempfile::tempdir().unwrap();
        let sidecar = Sidecar::new(
            directory.path().join("FlClashCore.exe"),
            directory.path().to_owned(),
            None,
            None,
        );
        let session = SessionId(Uuid::new_v4());
        let (_, ready) = watch::channel(None);
        *sidecar.child.lock().unwrap() = Some(ChildConnection {
            pid: 1,
            ready,
            tun_session: None,
        });
        assert_eq!(sidecar.tun_core_pid(&session).unwrap_err().code, ErrorCode::StaleSession);

        sidecar.child.lock().unwrap().as_mut().unwrap().tun_session =
            Some(SessionId(Uuid::new_v4()));
        assert_eq!(sidecar.tun_core_pid(&session).unwrap_err().code, ErrorCode::StaleSession);

        sidecar.child.lock().unwrap().as_mut().unwrap().tun_session = Some(session.clone());
        assert_eq!(sidecar.tun_core_pid(&session).unwrap(), 1);
    }
}
