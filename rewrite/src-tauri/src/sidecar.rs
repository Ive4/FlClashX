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
    runtime::{CoreSnapshot, TakeoverState, TakeoverStatus},
};
use flclash_core_adapter::{CoreRpc, FramedCoreRpc, RpcError, RustCoreClient};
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

const RPC_TIMEOUT: Duration = Duration::from_secs(4);
const PROBE_TIMEOUT: Duration = Duration::from_secs(185);
const PROFILE_ACTIVATION_TIMEOUT: Duration = Duration::from_secs(60);
const EPHEMERAL_REWRITE: &str = "--ephemeral-rewrite";
const VALIDATE_REWRITE: &str = "--validate-rewrite";

type Ready = watch::Receiver<Option<Result<LeaseRpc, AppError>>>;
type ActiveChild = Arc<Mutex<Option<(u32, Ready)>>>;

pub(crate) struct Sidecar {
    executable: PathBuf,
    home: PathBuf,
    profiles: Option<Arc<ProfileStore>>,
    child: ActiveChild,
    pub(crate) mutations: AsyncMutex<()>,
}

impl Sidecar {
    pub(crate) fn new(
        executable: PathBuf,
        home: PathBuf,
        profiles: Option<Arc<ProfileStore>>,
    ) -> Self {
        Self {
            executable,
            home,
            profiles,
            child: Arc::default(),
            mutations: AsyncMutex::new(()),
        }
    }

    pub(crate) async fn rpc(&self, pid: Option<u32>) -> Result<LeaseRpc, AppError> {
        let mut ready = self
            .child
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(owner, _)| pid.is_none_or(|pid| pid == *owner))
            .map(|(_, ready)| ready.clone())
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
        if !self.executable.is_absolute() {
            return Err(RpcError::Transport.into());
        }
        let validation_home = tempfile::tempdir().map_err(|_| RpcError::Transport)?;
        let (endpoint, address) = Endpoint::bind().map_err(|_| RpcError::Transport)?;
        let mut command = Command::new(&self.executable);
        command
            .arg(address)
            .arg(VALIDATE_REWRITE)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        let mut child = command.spawn().map_err(|_| RpcError::Transport)?;
        let pid = child.id().ok_or(RpcError::Transport)?;
        let result = async {
            let rpc = connect_ephemeral(endpoint, pid, validation_home.path()).await?;
            let candidate = self.prepare_loopback(rpc.clone(), inputs).await?;
            require_authored_sources(&candidate, authored)?;
            let document: Value = serde_json::from_str(&candidate.compiled_content)
                .map_err(|_| RpcError::Protocol)?;
            if rpc
                .call(
                    "validateRewriteActivation",
                    json!({"revision":candidate.revision,"document":document}),
                )
                .await?
                != true
            {
                return Err(RpcError::Protocol.into());
            }
            Ok(())
        }
        .await;
        let exited = timeout(RPC_TIMEOUT, child.kill())
            .await
            .map_err(|_| RpcError::Transport)?
            .map_err(|_| AppError::from(RpcError::Transport));
        result.and(exited)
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

impl ProcessLauncher for Sidecar {
    fn spawn(&self) -> io::Result<Box<dyn ProcessHandle>> {
        let (endpoint, address) = Endpoint::bind()?;
        let child = CommandLauncher::new(
            self.executable.clone(),
            vec![address.into(), EPHEMERAL_REWRITE.into()],
        )?
        .spawn()?;
        let pid = child.pid();
        let (sender, ready) = watch::channel(None);
        *self.child.lock().unwrap() = Some((pid, ready));
        let home = self.home.clone();
        tokio::spawn(async move {
            let result = connect_ephemeral(endpoint, pid, &home).await;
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
            if active.as_ref().is_some_and(|(pid, _)| *pid == self.pid()) {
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
}

#[async_trait]
impl PermissionPort for Sidecar {
    async fn authorize(&self, intent: &TakeoverIntent) -> Result<(), AppError> {
        if intent.desired
            != (TakeoverRequirements {
                local_listener: intent.desired.local_listener,
                ..Default::default()
            })
        {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        Ok(())
    }
}

#[async_trait]
impl TakeoverPort for Sidecar {
    async fn reconcile(&self, intent: TakeoverIntent) -> Result<TakeoverReport, AppError> {
        self.authorize(&intent).await?;
        let _guard = self.mutations.lock().await;
        let running = intent.desired.local_listener;
        let has_child = self.child.lock().unwrap().is_some();
        if has_child || running {
            let method = if running {
                "startListener"
            } else {
                "stopListener"
            };
            if self.rpc(None).await?.call(method, Value::Null).await? != true {
                return Err(RpcError::Protocol.into());
            }
        }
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
