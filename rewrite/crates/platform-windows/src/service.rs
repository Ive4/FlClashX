use std::{
    ffi::{OsStr, OsString},
    fs::File,
    num::NonZeroU32,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use flclash_contracts::model::{AppError, ErrorCode, Sequence, SessionId};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::NamedPipeServer,
    sync::watch,
    time::{interval, sleep, timeout},
};
use windows_service::{
    Error as ScmError, define_windows_service,
    service::{
        Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceConfig as ScmConfig,
        ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode, ServiceFailureActions,
        ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState, ServiceStatus,
        ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, ERROR_SERVICE_ALREADY_RUNNING,
        ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE, LocalFree,
    },
    UI::Shell::CommandLineToArgvW,
};

use crate::{
    DnsTakeover, TunPort, TunTarget, WinInetProxy,
    ipc::{self, Action, Cursor, Reply, Request},
    issue,
    native::{
        dns::NativeDns,
        identity::{
            Bundle, PackageRoot, Process, allow_owner_process_inspection, open_protected_file,
            same_path,
        },
        pipe, wide, wide_string,
    },
    trust::signature_error,
    unavailable,
};

const SERVICE: &str = "FlClashXTakeover";
const SCM_TIMEOUT: Duration = Duration::from_secs(12);
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Default)]
pub struct WindowsHelper;

pub struct TunRegistration {
    bundle: Bundle,
    arguments: String,
}

impl TunRegistration {
    pub fn helper_path(&self) -> PathBuf {
        self.bundle.root.helper_path()
    }

    pub fn arguments(&self) -> &str {
        &self.arguments
    }
}

pub struct TunAuthorization {
    _bundle: Bundle,
    helper: Process,
    session: SessionId,
}

impl TunAuthorization {
    pub async fn authorize_core(&self, pid: NonZeroU32) -> Result<(), AppError> {
        self.request(Some(pid)).await
    }

    async fn request(&self, core_pid: Option<NonZeroU32>) -> Reply {
        exchange(
            Action::AuthorizeTun {
                session: self.session.clone(),
                core_pid,
            },
            Some(self.helper.pid),
        )
        .await
    }
}

impl WindowsHelper {
    pub async fn check_tun_package(&self, core: &Path) -> Result<(), AppError> {
        let core = core.to_path_buf();
        tokio::task::spawn_blocking(move || Bundle::open_for_host(&core).map(drop))
            .await
            .map_err(|_| unavailable("helper"))?
    }

    pub async fn prepare_tun_registration(
        &self,
        core: &Path,
    ) -> Result<Option<TunRegistration>, AppError> {
        let core = core.to_path_buf();
        tokio::task::spawn_blocking(move || prepare_registration(&core))
            .await
            .map_err(|_| unavailable("helper"))?
    }

    pub async fn probe_tun(&self, core: &Path) -> Result<(), AppError> {
        let (_bundle, helper) = verified_helper(core).await?;
        exchange(Action::Probe {}, Some(helper.pid)).await
    }

    pub async fn authorize_tun(
        &self,
        core: &Path,
        session: &SessionId,
    ) -> Result<TunAuthorization, AppError> {
        validate_session(session)?;
        let (bundle, helper) = verified_helper(core).await?;
        let authorization = TunAuthorization {
            _bundle: bundle,
            helper,
            session: session.clone(),
        };
        authorization.request(None).await?;
        Ok(authorization)
    }
}

fn prepare_registration(core: &Path) -> Result<Option<TunRegistration>, AppError> {
    let bundle = Bundle::open_for_host(core)?;
    let scm = manager(ServiceManagerAccess::CONNECT)?;
    match scm.open_service(SERVICE, ServiceAccess::QUERY_STATUS) {
        Ok(service) => {
            let status = service.query_status().map_err(scm_error)?;
            if status.current_state != ServiceState::Stopped {
                return Ok(None);
            }
        }
        Err(error) if win32_code(&error, ERROR_SERVICE_DOES_NOT_EXIST) => {}
        Err(error) => return Err(scm_error(error)),
    }
    let [helper, host, core] = bundle.pins()?;
    let pid = std::process::id();
    Ok(Some(TunRegistration {
        bundle,
        arguments: format!("install {pid} {helper} {host} {core}"),
    }))
}

async fn verified_helper(core: &Path) -> Result<(Bundle, Process), AppError> {
    let core = core.to_path_buf();
    tokio::task::spawn_blocking(move || authorized_helper(&core))
        .await
        .map_err(|_| unavailable("helper"))?
}

#[async_trait]
impl TunPort for WindowsHelper {
    async fn reconcile(
        &self,
        session: &SessionId,
        sequence: &Sequence,
        target: Option<&TunTarget>,
    ) -> Result<(), AppError> {
        exchange(
            Action::Reconcile {
                session: session.clone(),
                sequence: sequence.clone(),
                target: target.cloned(),
            },
            None,
        )
        .await
    }
}

async fn exchange(action: Action, verified_pid: Option<u32>) -> Reply {
    timeout(ipc::DEADLINE, async move {
        let pid = match verified_pid {
            Some(pid) => pid,
            None => tokio::task::spawn_blocking(running_pid)
                .await
                .map_err(|_| unavailable("helper"))??,
        };
        let mut pipe = loop {
            match pipe::client() {
                Ok(pipe) => break pipe,
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    sleep(Duration::from_millis(20)).await;
                }
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    return Err(issue(ErrorCode::PermissionDenied, "helper", true));
                }
                Err(_) => return Err(unavailable("helper")),
            }
        };
        pipe::check_server(&pipe, pid)?;
        ipc::write_frame(
            &mut pipe,
            &Request {
                version: ipc::VERSION,
                action,
            },
        )
        .await
        .map_err(|_| unavailable("helper"))?;
        let reply: Reply = ipc::read_frame(&mut pipe)
            .await
            .map_err(|_| unavailable("helper"))?;
        let _ = pipe.write_u8(0).await;
        reply
    })
    .await
    .map_err(|_| unavailable("helper"))?
}

fn running_pid() -> Result<u32, AppError> {
    service_pid(&open_service(ServiceAccess::QUERY_STATUS)?)
}

fn service_pid(service: &Service) -> Result<u32, AppError> {
    let status = service.query_status().map_err(scm_error)?;
    if status.current_state == ServiceState::Stopped
        && status.exit_code == ServiceExitCode::ServiceSpecific(2)
    {
        return Err(signature_error());
    }
    status
        .process_id
        .filter(|pid| *pid != 0)
        .filter(|_| {
            status.service_type == ServiceType::OWN_PROCESS
                && status.current_state == ServiceState::Running
        })
        .ok_or_else(|| issue(ErrorCode::PermissionDenied, "helper", true))
}

fn authorized_helper(core: &Path) -> Result<(Bundle, Process), AppError> {
    let bundle = Bundle::open_for_host(core)?;
    let service = open_service(ServiceAccess::QUERY_STATUS | ServiceAccess::QUERY_CONFIG)?;
    let configured = configured_arguments(&service, &bundle.root)?;
    let [_, _, helper_pin, host_pin, core_pin] = configured.as_slice() else {
        return Err(signature_error());
    };
    bundle.verify_pins([helper_pin.as_os_str(), host_pin.as_os_str(), core_pin.as_os_str()])?;
    let pid = service_pid(&service)?;
    let process = Process::inspect(pid).map_err(|_| unavailable("helper"))?;
    bundle.verify_helper(&process)?;
    Ok((bundle, process))
}

fn validate_session(session: &SessionId) -> Reply {
    if session.0.is_nil() {
        return Err(issue(ErrorCode::ValidationFailed, "helper", false));
    }
    Ok(())
}

struct Lease {
    owner: Process,
    cursor: Cursor,
}

struct Broker {
    bundle: Bundle,
    owner_sid: String,
    dns: DnsTakeover<NativeDns>,
    lease: Option<Lease>,
    core: Option<Process>,
}

impl Broker {
    fn maintain(&mut self) -> Reply {
        let Some(lease) = &self.lease else {
            return self.dns.restore();
        };
        let owner_exited = lease.owner.exited().map_err(|_| unavailable("helper"))?;
        let core_exited = self
            .core
            .as_ref()
            .map(Process::exited)
            .transpose()
            .map_err(|_| unavailable("helper"))?
            .unwrap_or(false);
        if owner_exited || core_exited {
            self.dns.restore()?;
            self.core = None;
            if owner_exited {
                self.lease = None;
            }
        }
        Ok(())
    }

    fn dispatch(&mut self, peer: Process, request: Request) -> Reply {
        if request.version != ipc::VERSION {
            return Err(issue(ErrorCode::VersionConflict, "helper", false));
        }
        let (session, sequence, target) = match request.action {
            Action::Probe {} => return Ok(()),
            Action::AuthorizeTun { session, core_pid } => {
                validate_session(&session)?;
                if let Some(lease) = &self.lease
                    && !lease.owner.exited().map_err(|_| unavailable("helper"))?
                {
                    lease.cursor.check_owner((peer.pid, peer.born), &session)?;
                }
                if let Some(pid) = core_pid {
                    let core = self.bundle.verified_core(pid.get(), &self.owner_sid)?;
                    if !core.elevated().unwrap_or(false) {
                        return Err(issue(ErrorCode::PermissionDenied, "tun", false));
                    }
                }
                return Ok(());
            }
            Action::Reconcile {
                session,
                sequence,
                target,
            } => (session, sequence, target),
        };
        validate_session(&session)?;
        self.maintain()?;
        let cursor = Cursor {
            process: (peer.pid, peer.born),
            session,
            sequence,
            target,
        };
        if let Some(lease) = &self.lease {
            lease.cursor.check(&cursor)?;
        }
        let core = cursor
            .target
            .as_ref()
            .map(|target| self.bundle.verified_core(target.core_pid, &self.owner_sid))
            .transpose()?;
        if let (Some(previous), Some(next)) = (&self.core, &core)
            && (previous.pid, previous.born) != (next.pid, next.born)
        {
            return Err(issue(ErrorCode::VersionConflict, "tun", true));
        }

        let result = if let Some(target) = &cursor.target {
            let result = self.dns.apply(&cursor.session, target);
            if result.is_ok()
                || matches!(&result, Err(error) if error.code == ErrorCode::NetworkUnavailable)
            {
                self.core = core;
            }
            result
        } else {
            self.dns.restore().map(|()| self.core = None)
        };
        self.lease = Some(Lease {
            owner: peer,
            cursor,
        });
        result
    }

    async fn accept(&mut self, pipe: &mut NamedPipeServer) -> std::io::Result<()> {
        let request = ipc::read_frame::<Request>(pipe).await?;
        let reply = self
            .bundle
            .verified_peer(pipe.as_raw_handle(), &self.owner_sid)
            .and_then(|peer| self.dispatch(peer, request));
        ipc::write_frame(pipe, &reply).await?;
        pipe.read_u8().await.map(|_| ())
    }
}

struct ServiceConfig {
    owner_sid: String,
    pins: [String; 3],
}

static CONFIG: OnceLock<ServiceConfig> = OnceLock::new();

define_windows_service!(ffi_service_main, service_main);

fn service_main(_arguments: Vec<OsString>) {
    if let Err(error) = run_service() {
        eprintln!("{:?}", error.code);
    }
}

fn run_service() -> Reply {
    let config = CONFIG.get().ok_or_else(|| unavailable("helper"))?;
    let (shutdown, mut stopping) = watch::channel(false);
    let scm = service_control_handler::register(SERVICE, move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = shutdown.send(true);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })
    .map_err(scm_error)?;
    scm.set_service_status(service_status(ServiceState::StartPending, 0))
        .map_err(scm_error)?;
    let result: Reply = (|| {
        let bundle = Bundle::open(&config.pins)?;
        allow_owner_process_inspection(&config.owner_sid).map_err(|_| unavailable("helper"))?;
        let dns =
            DnsTakeover::open(NativeDns, &bundle.root.directory).map_err(|_| unavailable("tun"))?;
        let mut broker = Broker {
            bundle,
            owner_sid: config.owner_sid.clone(),
            dns,
            lease: None,
            core: None,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| unavailable("helper"))?;
        runtime.block_on(async {
            let mut server = pipe::server(&config.owner_sid, true)
                .map_err(|_| unavailable("helper"))?;
            let _ = broker.maintain();
            scm.set_service_status(service_status(ServiceState::Running, 0))
                .map_err(scm_error)?;
            let mut tick = interval(MAINTENANCE_INTERVAL);
            let transport = loop {
                tokio::select! {
                    biased;
                    _ = stopping.changed() => break Ok(()),
                    _ = tick.tick() => { let _ = broker.maintain(); }
                    connection = server.connect() => {
                        if connection.is_err() {
                            break Err(unavailable("helper"));
                        }
                        // Give each client fresh overlapped I/O while retaining ownership of the pipe name.
                        let Ok(next) = pipe::server(&config.owner_sid, false) else {
                            break Err(unavailable("helper"));
                        };
                        let mut connected = std::mem::replace(&mut server, next);
                        let _ = timeout(ipc::DEADLINE, broker.accept(&mut connected)).await;
                    }
                }
            };
            let _ = scm.set_service_status(service_status(ServiceState::StopPending, 0));
            broker.dns.restore()?;
            transport
        })
    })();
    let exit = match result.as_ref().err().map(|error| error.code) {
        None => 0,
        Some(ErrorCode::SignatureInvalid) => 2,
        Some(_) => 1,
    };
    scm.set_service_status(service_status(ServiceState::Stopped, exit))
        .map_err(scm_error)?;
    result
}

fn service_status(current_state: ServiceState, exit: u32) -> ServiceStatus {
    let pending = matches!(
        current_state,
        ServiceState::StartPending | ServiceState::StopPending
    );
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state,
        controls_accepted: if current_state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: if exit == 0 {
            ServiceExitCode::Win32(0)
        } else {
            ServiceExitCode::ServiceSpecific(exit)
        },
        checkpoint: u32::from(pending),
        wait_hint: if pending { SCM_TIMEOUT } else { Duration::ZERO },
        process_id: None,
    }
}

fn win32_code(error: &ScmError, code: u32) -> bool {
    matches!(error, ScmError::Winapi(error) if error.raw_os_error() == Some(code as i32))
}

fn scm_error(error: ScmError) -> AppError {
    if win32_code(&error, ERROR_ACCESS_DENIED) || win32_code(&error, ERROR_SERVICE_DOES_NOT_EXIST) {
        issue(ErrorCode::PermissionDenied, "helper", true)
    } else {
        unavailable("helper")
    }
}

fn manager(access: ServiceManagerAccess) -> Result<ServiceManager, AppError> {
    ServiceManager::local_computer(None::<&str>, access).map_err(scm_error)
}

fn open_service(access: ServiceAccess) -> Result<Service, AppError> {
    manager(ServiceManagerAccess::CONNECT)?
        .open_service(SERVICE, access)
        .map_err(scm_error)
}

fn wait_for(service: &Service, expected: ServiceState) -> Result<ServiceStatus, AppError> {
    let deadline = Instant::now() + SCM_TIMEOUT;
    loop {
        let status = service.query_status().map_err(scm_error)?;
        if status.current_state == expected {
            return Ok(status);
        }
        if expected == ServiceState::Running
            && status.current_state == ServiceState::Stopped
            && status.exit_code == ServiceExitCode::ServiceSpecific(2)
        {
            return Err(signature_error());
        }
        if Instant::now() >= deadline {
            return Err(unavailable("helper"));
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn launch_arguments(owner: &str, pins: [&str; 3]) -> Vec<OsString> {
    ["service", owner, pins[0], pins[1], pins[2]]
        .into_iter()
        .map(OsString::from)
        .collect()
}

fn configured_arguments(service: &Service, root: &PackageRoot) -> Result<Vec<OsString>, AppError> {
    let config = service.query_config().map_err(scm_error)?;
    helper_arguments(&config, root)
}

fn helper_arguments(config: &ScmConfig, root: &PackageRoot) -> Result<Vec<OsString>, AppError> {
    if config.service_type != ServiceType::OWN_PROCESS
        || !config
            .account_name
            .as_deref()
            .is_some_and(|account| account.eq_ignore_ascii_case("LocalSystem"))
    {
        return Err(signature_error());
    }
    let command = wide(&config.executable_path);
    let mut length = 0;
    let arguments = unsafe { CommandLineToArgvW(command.as_ptr(), &mut length) };
    if arguments.is_null() {
        return Err(signature_error());
    }
    // The SCM command and every argument share this CommandLineToArgvW allocation.
    let decoded = unsafe { std::slice::from_raw_parts(arguments, length as usize) }
        .iter()
        .map(|argument| unsafe { wide_string(*argument) }.map(OsString::from))
        .collect::<Result<Vec<_>, _>>();
    unsafe { LocalFree(arguments.cast()) };
    let decoded = decoded.map_err(|_| signature_error())?;
    match decoded.split_first() {
        Some((executable, arguments))
            if same_path(Path::new(executable), &root.helper_path())
                && arguments.len() == 5
                && arguments[0] == "service" =>
        {
            Ok(arguments.to_vec())
        }
        _ => Err(signature_error()),
    }
}

fn install(pid: u32, pins: [String; 3]) -> Result<Value, AppError> {
    let bundle = Bundle::open(&pins)?;
    let owner =
        Process::open(pid).map_err(|_| issue(ErrorCode::PermissionDenied, "helper", false))?;
    bundle.verify_host(&owner)?;
    let sid = owner
        .user()
        .map_err(|_| issue(ErrorCode::PermissionDenied, "helper", false))?;
    let launch_arguments = launch_arguments(&sid, pins.each_ref().map(String::as_str));
    let scm = manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let access = ServiceAccess::QUERY_STATUS | ServiceAccess::START | ServiceAccess::QUERY_CONFIG;
    let service = match scm.open_service(SERVICE, access) {
        Ok(service) => {
            if configured_arguments(&service, &bundle.root)? != launch_arguments {
                return Err(issue(ErrorCode::VersionConflict, "helper", false));
            }
            service
        }
        Err(error) if win32_code(&error, ERROR_SERVICE_DOES_NOT_EXIST) => {
            let service = scm
                .create_service(
                    &ServiceInfo {
                        name: SERVICE.into(),
                        display_name: "FlClashX Network Takeover".into(),
                        service_type: ServiceType::OWN_PROCESS,
                        start_type: ServiceStartType::AutoStart,
                        error_control: ServiceErrorControl::Normal,
                        executable_path: bundle.root.helper_path(),
                        launch_arguments,
                        dependencies: Vec::new(),
                        account_name: None,
                        account_password: None,
                    },
                    access | ServiceAccess::CHANGE_CONFIG,
                )
                .map_err(scm_error)?;
            service
                .update_failure_actions(ServiceFailureActions {
                    reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86400)),
                    reboot_msg: None,
                    command: None,
                    actions: Some(vec![
                        ServiceAction {
                            action_type: ServiceActionType::Restart,
                            delay: Duration::from_secs(5),
                        };
                        3
                    ]),
                })
                .map_err(scm_error)?;
            service
        }
        Err(error) => return Err(scm_error(error)),
    };
    start_service(&service)
}

fn start_service(service: &Service) -> Result<Value, AppError> {
    if let Err(error) = service.start::<&OsStr>(&[])
        && !win32_code(&error, ERROR_SERVICE_ALREADY_RUNNING)
    {
        return Err(scm_error(error));
    }
    Ok(status_json(wait_for(service, ServiceState::Running)?))
}

fn maintenance_service(access: ServiceAccess) -> Result<Option<Service>, AppError> {
    let scm = manager(ServiceManagerAccess::CONNECT)?;
    let service = match scm.open_service(
        SERVICE,
        ServiceAccess::QUERY_STATUS | ServiceAccess::QUERY_CONFIG | access,
    ) {
        Ok(service) => service,
        Err(error) if win32_code(&error, ERROR_SERVICE_DOES_NOT_EXIST) => {
            return Ok(None);
        }
        Err(error) => return Err(scm_error(error)),
    };
    Ok(Some(service))
}

fn quiesce_service(service: &Service, root: &PackageRoot) -> Reply {
    if !matches!(
        service.query_status().map_err(scm_error)?.current_state,
        ServiceState::Stopped | ServiceState::StopPending
    ) && let Err(error) = service.stop()
        && !win32_code(&error, ERROR_SERVICE_NOT_ACTIVE)
    {
        return Err(scm_error(error));
    }
    wait_for(service, ServiceState::Stopped)?;
    DnsTakeover::open(NativeDns, &root.directory)
        .map_err(|_| unavailable("tun"))?
        .restore()
}

fn remove_service(service: &Service) -> Result<Value, AppError> {
    service.delete().map_err(scm_error)?;
    Ok(json!({"service": "removed", "tunDns": "restored"}))
}

fn uninstall() -> Result<Value, AppError> {
    let Some(service) = maintenance_service(ServiceAccess::STOP | ServiceAccess::DELETE)? else {
        return Ok(json!({"service": "absent"}));
    };
    let root = PackageRoot::open().map_err(|_| signature_error())?;
    root.check_running_helper()?;
    configured_arguments(&service, &root)?;
    quiesce_service(&service, &root)?;
    remove_service(&service)
}

fn installer_root(directory: &OsStr) -> Result<PackageRoot, AppError> {
    let root = PackageRoot::open().map_err(|_| signature_error())?;
    if !same_path(Path::new(directory), &root.directory) {
        return Err(signature_error());
    }
    Ok(root)
}

fn stage_uninstaller() -> Result<Value, AppError> {
    let root = PackageRoot::open().map_err(|_| signature_error())?;
    root.check_running_helper()?;
    let parent = root.directory.parent().ok_or_else(signature_error)?;
    let mut source = open_protected_file(&root.directory.join("uninstall.exe"))
        .map_err(|_| signature_error())?;
    let stage = tempfile::Builder::new()
        .prefix("FlClashX-Uninstall-")
        .tempdir_in(parent)
        .map_err(|_| unavailable("installer"))?;
    let mut target = File::options()
        .write(true)
        .create_new(true)
        .open(stage.path().join("uninstall.exe"))
        .map_err(|_| unavailable("installer"))?;
    std::io::copy(&mut source, &mut target).map_err(|_| unavailable("installer"))?;
    drop(target);
    Ok(json!({"directory": stage.keep()}))
}

fn prepare_installer(directory: &OsStr, uninstall: bool) -> Result<Value, AppError> {
    let root = installer_root(directory)?;
    let mut access = ServiceAccess::STOP;
    if uninstall {
        access |= ServiceAccess::DELETE;
    }
    let Some(service) = maintenance_service(access)? else {
        return Ok(json!({"service": "absent"}));
    };
    configured_arguments(&service, &root)?;
    quiesce_service(&service, &root)?;
    if uninstall {
        remove_service(&service)
    } else {
        Ok(json!({"service": "stopped", "tunDns": "restored"}))
    }
}

fn finish_installer(directory: &OsStr, pins: [&str; 3]) -> Result<Value, AppError> {
    let root = installer_root(directory)?;
    let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::START | ServiceAccess::STOP;
    let Some(service) = maintenance_service(access)? else {
        return Ok(json!({"service": "absent"}));
    };
    let config = service.query_config().map_err(scm_error)?;
    let old_arguments = helper_arguments(&config, &root)?;
    let owner = old_arguments[1].to_str().ok_or_else(signature_error)?;
    let bundle = Bundle::from_root(root, pins.map(Some))?;
    let new_arguments = launch_arguments(owner, pins);
    if old_arguments != new_arguments {
        quiesce_service(&service, &bundle.root)?;
        service
            .change_config(&ServiceInfo {
                name: SERVICE.into(),
                display_name: config.display_name,
                service_type: config.service_type,
                start_type: config.start_type,
                error_control: config.error_control,
                executable_path: bundle.root.helper_path(),
                launch_arguments: new_arguments,
                dependencies: config.dependencies,
                account_name: None,
                account_password: None,
            })
            .map_err(scm_error)?;
    }
    start_service(&service)
}

fn status_json(status: ServiceStatus) -> Value {
    json!({
        "service": format!("{:?}", status.current_state),
        "pid": status.process_id,
        "exit": format!("{:?}", status.exit_code),
    })
}

fn service_snapshot() -> Result<Value, AppError> {
    let scm = manager(ServiceManagerAccess::CONNECT)?;
    match scm.open_service(SERVICE, ServiceAccess::QUERY_STATUS) {
        Ok(service) => service.query_status().map(status_json).map_err(scm_error),
        Err(error) if win32_code(&error, ERROR_SERVICE_DOES_NOT_EXIST) => {
            Ok(json!({"service": "absent"}))
        }
        Err(error) => Err(scm_error(error)),
    }
}

fn invalid_command() -> AppError {
    issue(ErrorCode::ValidationFailed, "command", false)
}

pub fn helper_command(arguments: impl IntoIterator<Item = OsString>) -> Result<Value, AppError> {
    let args: Vec<_> = arguments.into_iter().collect();
    match args.as_slice() {
        [command] if command == "status" => service_snapshot(),
        [command] if command == "uninstall" => uninstall(),
        [command] if command == "installer-stage-uninstaller" => stage_uninstaller(),
        [command, directory] if command == "installer-prepare" => prepare_installer(directory, false),
        [command, directory] if command == "installer-uninstall" => prepare_installer(directory, true),
        [command, directory, helper, host, core] if command == "installer-finish" => {
            let pins = [helper, host, core].map(|pin| pin.to_str().unwrap_or_default());
            finish_installer(directory, pins)
        }
        [command] if command == "recover-proxy" => {
            WinInetProxy::open_for_current_user()
                .map_err(|_| unavailable("systemProxy"))?
                .restore()?;
            Ok(json!({"systemProxy": "restored"}))
        }
        [command, owner, helper, host, core] => {
            let owner = owner.to_str().ok_or_else(invalid_command)?;
            let pins = [helper, host, core].map(|pin| pin.to_str().unwrap_or_default().to_owned());
            if command == "install" {
                install(owner.parse().map_err(|_| invalid_command())?, pins)
            } else if command == "service" {
                CONFIG
                    .set(ServiceConfig {
                        owner_sid: owner.to_owned(),
                        pins,
                    })
                    .map_err(|_| invalid_command())?;
                service_dispatcher::start(SERVICE, ffi_service_main).map_err(scm_error)?;
                Ok(json!({"service": "stopped"}))
            } else {
                Err(invalid_command())
            }
        }
        _ => Err(invalid_command()),
    }
}
