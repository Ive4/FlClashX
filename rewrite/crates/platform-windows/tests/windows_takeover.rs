use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use flclash_contracts::{
    model::{AppError, ErrorCode, Sequence, SessionId},
    ports::{TakeoverIntent, TakeoverPort, TakeoverRequirements},
    runtime::TakeoverStatus,
};
use flclash_platform_windows::{
    AdapterDns, DnsTakeover, PacServer, ProxyConfig, ProxyOptions, ProxyOs, ProxyPatch,
    ProxyTakeover, TunPort, TunTarget, WindowsTakeover, WindowsTargets,
};
use uuid::Uuid;

fn session() -> SessionId {
    SessionId(Uuid::from_u128(1))
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("flclash-w11-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Default)]
struct FakeDns(Arc<Mutex<DnsState>>);

#[derive(Default)]
struct DnsState {
    adapters: HashMap<Uuid, (Option<SessionId>, String)>,
    fail_write: bool,
    fail_after_write: bool,
}

impl AdapterDns for FakeDns {
    fn read(&mut self, session: &SessionId, id: Uuid) -> Result<Option<String>, AppError> {
        match self.0.lock().unwrap().adapters.get(&id) {
            Some((Some(owner), dns)) if owner == session => Ok(Some(dns.clone())),
            Some(_) => Err(AppError::new(ErrorCode::PermissionDenied)),
            None => Ok(None),
        }
    }

    fn write(&mut self, session: &SessionId, id: Uuid, dns: &str) -> Result<(), AppError> {
        self.read(session, id)?
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
        let mut state = self.0.lock().unwrap();
        if state.fail_write {
            return Err(AppError::new(ErrorCode::NetworkUnavailable));
        }
        state.adapters.get_mut(&id).unwrap().1 = dns.into();
        if std::mem::take(&mut state.fail_after_write) {
            return Err(AppError::new(ErrorCode::NetworkUnavailable));
        }
        Ok(())
    }
}

fn target(id: Uuid) -> TunTarget {
    TunTarget {
        core_pid: 101,
        adapter: id,
        resolver: Some("198.18.0.2".parse().unwrap()),
    }
}

#[test]
fn windows_dns_is_scoped_to_tun_adapter() {
    let scratch = Scratch::new();
    let os = FakeDns::default();
    let tun = Uuid::from_u128(10);
    let physical = Uuid::from_u128(11);
    os.0.lock().unwrap().adapters.extend([
        (tun, (Some(session()), String::new())),
        (physical, (None, "192.0.2.53".into())),
    ]);
    let mut dns = DnsTakeover::open(os.clone(), scratch.path()).unwrap();
    assert_eq!(
        dns.apply(&session(), &target(physical)).unwrap_err().code,
        ErrorCode::PermissionDenied,
    );
    dns.apply(&session(), &target(tun)).unwrap();
    assert_eq!(os.0.lock().unwrap().adapters[&tun].1, "198.18.0.2");
    assert_eq!(os.0.lock().unwrap().adapters[&physical].1, "192.0.2.53");
    dns.restore().unwrap();
    assert_eq!(os.0.lock().unwrap().adapters[&tun].1, "");
    assert_eq!(os.0.lock().unwrap().adapters[&physical].1, "192.0.2.53");
}

#[test]
fn failed_dns_cleanup_can_be_retried_after_reopening_the_journal() {
    let scratch = Scratch::new();
    let os = FakeDns::default();
    let tun = Uuid::from_u128(10);
    os.0.lock()
        .unwrap()
        .adapters
        .insert(tun, (Some(session()), "192.0.2.53".into()));
    let mut dns = DnsTakeover::open(os.clone(), scratch.path()).unwrap();
    dns.apply(&session(), &target(tun)).unwrap();
    os.0.lock().unwrap().fail_write = true;
    assert!(dns.restore().unwrap_err().retryable);
    drop(dns);
    os.0.lock().unwrap().fail_write = false;
    DnsTakeover::open(os.clone(), scratch.path())
        .unwrap()
        .restore()
        .unwrap();
    assert_eq!(os.0.lock().unwrap().adapters[&tun].1, "192.0.2.53");
}

#[test]
fn dns_write_with_lost_confirmation_is_rolled_back() {
    let scratch = Scratch::new();
    let os = FakeDns::default();
    let tun = Uuid::from_u128(10);
    let mut state = os.0.lock().unwrap();
    state
        .adapters
        .insert(tun, (Some(session()), "192.0.2.53".into()));
    state.fail_after_write = true;
    drop(state);
    let mut dns = DnsTakeover::open(os.clone(), scratch.path()).unwrap();
    assert!(dns.apply(&session(), &target(tun)).is_err());
    assert_eq!(os.0.lock().unwrap().adapters[&tun].1, "192.0.2.53");
}

#[test]
fn dns_restore_preserves_external_edits_on_the_owned_adapter() {
    let scratch = Scratch::new();
    let os = FakeDns::default();
    let tun = Uuid::from_u128(10);
    os.0.lock()
        .unwrap()
        .adapters
        .insert(tun, (Some(session()), "192.0.2.53".into()));
    let mut dns = DnsTakeover::open(os.clone(), scratch.path()).unwrap();
    dns.apply(&session(), &target(tun)).unwrap();
    os.0.lock().unwrap().adapters.get_mut(&tun).unwrap().1 = "192.0.2.54".into();
    dns.restore().unwrap();
    assert_eq!(os.0.lock().unwrap().adapters[&tun].1, "192.0.2.54");
}

#[derive(Clone)]
struct FakeProxy(Arc<Mutex<ProxyState>>);

struct ProxyState {
    options: ProxyOptions,
    fail_recovery_setup: bool,
    fail_after_fields: bool,
    fail_notify: bool,
}

impl FakeProxy {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(ProxyState {
            options: ProxyOptions {
                flags: 0x09,
                server: "old.example:8080".into(),
                bypass: "<local>".into(),
                pac_url: "https://old.example/proxy.pac".into(),
            },
            fail_recovery_setup: false,
            fail_after_fields: false,
            fail_notify: false,
        })))
    }
}

impl ProxyOs for FakeProxy {
    fn prepare_recovery(&mut self, _owner: &SessionId) -> io::Result<()> {
        if self.0.lock().unwrap().fail_recovery_setup {
            return Err(io::Error::other("recovery process unavailable"));
        }
        Ok(())
    }

    fn read(&mut self) -> io::Result<ProxyOptions> {
        Ok(self.0.lock().unwrap().options.clone())
    }

    fn write(&mut self, patch: &ProxyPatch) -> io::Result<()> {
        let mut state = self.0.lock().unwrap();
        if let Some(value) = &patch.server {
            state.options.server.clone_from(value);
        }
        if let Some(value) = &patch.bypass {
            state.options.bypass.clone_from(value);
        }
        if let Some(value) = &patch.pac_url {
            state.options.pac_url.clone_from(value);
        }
        if std::mem::take(&mut state.fail_after_fields) {
            return Err(io::Error::other("proxy write interrupted"));
        }
        if let Some(value) = patch.flags {
            state.options.flags = value;
        }
        Ok(())
    }

    fn notify(&mut self) -> io::Result<()> {
        if self.0.lock().unwrap().fail_notify {
            Err(io::Error::other("WinINet refresh failed"))
        } else {
            Ok(())
        }
    }
}

fn manual() -> ProxyConfig {
    ProxyConfig::Manual {
        endpoint: "127.0.0.1:7890".parse().unwrap(),
        bypass: vec!["example.test".into()],
    }
}

#[test]
fn unavailable_exit_recovery_leaves_proxy_and_journal_untouched() {
    let scratch = Scratch::new();
    let mut os = FakeProxy::new();
    let original = os.read().unwrap();
    os.0.lock().unwrap().fail_recovery_setup = true;
    let mut proxy = ProxyTakeover::open(os.clone(), scratch.path()).unwrap();

    assert!(proxy.apply(&session(), &manual()).unwrap_err().retryable);
    assert_eq!(os.read().unwrap(), original);
    assert!(!scratch.path().join("proxy.json").exists());
}

#[test]
fn exit_recovery_only_restores_the_matching_session() {
    let scratch = Scratch::new();
    let mut os = FakeProxy::new();
    let original = os.read().unwrap();
    let mut proxy = ProxyTakeover::open(os.clone(), scratch.path()).unwrap();
    proxy.apply(&session(), &manual()).unwrap();
    let applied = os.read().unwrap();
    drop(proxy);

    let mut recovery = ProxyTakeover::open(os.clone(), scratch.path()).unwrap();
    recovery
        .restore_if_owned(&SessionId(Uuid::from_u128(2)))
        .unwrap();
    assert_eq!(os.read().unwrap(), applied);
    assert!(scratch.path().join("proxy.json").is_file());

    recovery.restore_if_owned(&session()).unwrap();
    assert_eq!(os.read().unwrap(), original);
    assert!(!scratch.path().join("proxy.json").exists());
}

#[test]
fn rollback_respects_external_changes() {
    let scratch = Scratch::new();
    let mut os = FakeProxy::new();
    let mut proxy = ProxyTakeover::open(os.clone(), scratch.path()).unwrap();
    proxy.apply(&session(), &manual()).unwrap();
    let mut other_app_proxy = os.read().unwrap();
    other_app_proxy.server = "other.example:9988".into();
    os.0.lock().unwrap().options = other_app_proxy.clone();
    proxy.restore().unwrap();
    assert_eq!(os.read().unwrap(), other_app_proxy);
}

#[test]
fn proxy_restores_owned_fields_after_a_partial_write() {
    let scratch = Scratch::new();
    let mut os = FakeProxy::new();
    let original = os.read().unwrap();
    let mut proxy = ProxyTakeover::open(os.clone(), scratch.path()).unwrap();
    os.0.lock().unwrap().fail_after_fields = true;
    assert!(proxy.apply(&session(), &manual()).is_err());
    assert_eq!(os.read().unwrap(), original);
}

#[test]
fn pac_restore_retries_notification_without_erasing_an_external_bypass_edit() {
    let scratch = Scratch::new();
    let mut os = FakeProxy::new();
    let mut original = os.read().unwrap();
    let mut proxy = ProxyTakeover::open(os.clone(), scratch.path()).unwrap();
    let mode = ProxyConfig::Pac {
        endpoint: "127.0.0.1:18080".parse().unwrap(),
    };
    proxy.apply(&session(), &mode).unwrap();
    let active = os.read().unwrap();
    assert_eq!(active.flags, 0x05);
    assert_eq!(
        active.pac_url,
        "http://127.0.0.1:18080/flclash.pac?v=00000000-0000-0000-0000-000000000001"
    );
    assert_eq!(active.server, original.server);
    {
        let mut state = os.0.lock().unwrap();
        state.options.bypass = "other.example".into();
        state.fail_notify = true;
    }
    assert!(proxy.restore().unwrap_err().retryable);
    original.bypass = "other.example".into();
    assert_eq!(os.read().unwrap(), original);
    drop(proxy);
    os.0.lock().unwrap().fail_notify = false;
    let mut proxy = ProxyTakeover::open(os.clone(), scratch.path()).unwrap();
    proxy.restore().unwrap();
    assert_eq!(os.read().unwrap(), original);
}

struct DeniedTun;

#[async_trait::async_trait]
impl TunPort for DeniedTun {
    async fn reconcile(
        &self,
        _session: &SessionId,
        _sequence: &Sequence,
        target: Option<&TunTarget>,
    ) -> Result<(), AppError> {
        match target {
            Some(_) => Err(AppError::new(ErrorCode::PermissionDenied)),
            None => Ok(()),
        }
    }
}

fn intent(session_id: SessionId, sequence: u64, system_proxy: bool, tun: bool) -> TakeoverIntent {
    TakeoverIntent {
        session_id,
        sequence: Sequence(sequence.to_string()),
        desired: TakeoverRequirements {
            local_listener: system_proxy,
            system_proxy,
            tun,
            ..TakeoverRequirements::default()
        },
    }
}

#[tokio::test]
async fn wrong_and_stale_intents_leave_the_current_proxy_owned() {
    let scratch = Scratch::new();
    let mut os = FakeProxy::new();
    let original = os.read().unwrap();
    let takeover = WindowsTakeover::new(
        ProxyTakeover::open(os.clone(), scratch.path()).unwrap(),
        DeniedTun,
    );
    takeover.bind_session(session()).unwrap();
    takeover
        .set_targets(
            &session(),
            WindowsTargets {
                listener_ready: true,
                proxy: Some(manual()),
                tun: None,
            },
        )
        .unwrap();
    let report = takeover
        .reconcile(intent(session(), 2, true, false))
        .await
        .unwrap();
    assert_eq!(report.status.system_proxy, TakeoverStatus::On);
    for stale in [
        intent(SessionId(Uuid::from_u128(2)), 3, false, false),
        intent(session(), 1, false, false),
    ] {
        assert_eq!(
            takeover.reconcile(stale).await.err().unwrap().code,
            ErrorCode::StaleSession
        );
        assert_eq!(os.read().unwrap().server, "127.0.0.1:7890");
    }
    takeover
        .reconcile(intent(session(), 3, false, false))
        .await
        .unwrap();
    assert_eq!(os.read().unwrap(), original);
}

#[tokio::test]
async fn denied_tun_keeps_an_existing_proxy_and_reports_the_capability_error() {
    let scratch = Scratch::new();
    let mut os = FakeProxy::new();
    let takeover = WindowsTakeover::new(
        ProxyTakeover::open(os.clone(), scratch.path()).unwrap(),
        DeniedTun,
    );
    takeover.bind_session(session()).unwrap();
    takeover
        .set_targets(
            &session(),
            WindowsTargets {
                listener_ready: true,
                proxy: Some(manual()),
                tun: Some(target(Uuid::from_u128(10))),
            },
        )
        .unwrap();
    takeover
        .reconcile(intent(session(), 1, true, false))
        .await
        .unwrap();
    let before = os.read().unwrap();
    let report = takeover
        .reconcile(intent(session(), 2, true, true))
        .await
        .unwrap();
    assert_eq!(report.status.tun, TakeoverStatus::Failed);
    assert_eq!(report.status.system_proxy, TakeoverStatus::On);
    assert_eq!(report.issues[0].code, ErrorCode::PermissionDenied);
    assert_eq!(os.read().unwrap(), before);
}

#[tokio::test]
async fn confirmed_tun_is_released_with_optional_system_proxy() {
    #[derive(Clone, Default)]
    struct RecordingTun(Arc<Mutex<Vec<Option<TunTarget>>>>);

    #[async_trait::async_trait]
    impl TunPort for RecordingTun {
        async fn reconcile(
            &self,
            session_id: &SessionId,
            _sequence: &Sequence,
            target: Option<&TunTarget>,
        ) -> Result<(), AppError> {
            assert_eq!(*session_id, session());
            self.0.lock().unwrap().push(target.cloned());
            Ok(())
        }
    }

    let scratch = Scratch::new();
    let mut os = FakeProxy::new();
    let original = os.read().unwrap();
    let tun = RecordingTun::default();
    let takeover = WindowsTakeover::new(
        ProxyTakeover::open(os.clone(), scratch.path()).unwrap(),
        tun.clone(),
    );
    takeover.bind_session(session()).unwrap();
    let target = TunTarget {
        resolver: None,
        ..target(Uuid::from_u128(10))
    };
    let tunnel_only = || {
        let mut intent = intent(session(), 1, false, true);
        intent.desired.local_listener = true;
        intent
    };
    assert_eq!(
        takeover
            .reconcile_core(tunnel_only(), None, None)
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::ValidationFailed
    );
    let report = takeover
        .reconcile_core(tunnel_only(), None, Some(target.clone()))
        .await
        .unwrap();
    assert_eq!(report.status.local_listener, TakeoverStatus::On);
    assert_eq!(report.status.tun, TakeoverStatus::On);
    assert_eq!(report.status.system_proxy, TakeoverStatus::Off);
    assert_eq!(os.read().unwrap(), original);

    let report = takeover
        .reconcile_core(
            intent(session(), 2, true, true),
            Some("127.0.0.1:7890".parse().unwrap()),
            Some(target.clone()),
        )
        .await
        .unwrap();
    assert_eq!(report.status.tun, TakeoverStatus::On);
    assert_eq!(report.status.system_proxy, TakeoverStatus::On);
    assert_eq!(os.read().unwrap().server, "127.0.0.1:7890");

    let report = takeover
        .reconcile_core(intent(session(), 3, false, false), None, None)
        .await
        .unwrap();
    assert_eq!(report.status.tun, TakeoverStatus::Off);
    assert_eq!(report.status.system_proxy, TakeoverStatus::Off);
    assert_eq!(os.read().unwrap(), original);
    assert_eq!(
        *tun.0.lock().unwrap(),
        vec![Some(target.clone()), Some(target), None]
    );
}

#[tokio::test]
async fn startup_recovers_an_owned_proxy_before_returning_an_inactive_adapter() {
    let scratch = Scratch::new();
    let mut os = FakeProxy::new();
    let mut original = os.read().unwrap();
    {
        let mut abandoned = ProxyTakeover::open(os.clone(), scratch.path()).unwrap();
        abandoned.apply(&session(), &manual()).unwrap();
        os.0.lock().unwrap().options.bypass = "external.example".into();
    }

    let open = os.clone();
    let path = scratch.path().to_owned();
    let takeover =
        WindowsTakeover::recovering_proxy(move || ProxyTakeover::open(open, &path), DeniedTun)
            .await
            .unwrap();
    original.bypass = "external.example".into();
    assert_eq!(os.read().unwrap(), original);

    takeover.bind_session(session()).unwrap();
    let mut listener_only = intent(session(), 1, false, false);
    listener_only.desired.local_listener = true;
    let result = takeover
        .reconcile_user_proxy(listener_only, Some("127.0.0.1:7890".parse().unwrap()))
        .await
        .unwrap();
    assert_eq!(result.status.local_listener, TakeoverStatus::On);
    assert_eq!(result.status.system_proxy, TakeoverStatus::Off);
    assert_eq!(os.read().unwrap(), original);
}

#[tokio::test]
async fn user_proxy_requires_confirmation_and_rejects_active_target_changes() {
    let scratch = Scratch::new();
    let mut os = FakeProxy::new();
    let original = os.read().unwrap();
    let takeover = WindowsTakeover::new(
        ProxyTakeover::open(os.clone(), scratch.path()).unwrap(),
        DeniedTun,
    );
    takeover.bind_session(session()).unwrap();

    let unavailable = takeover
        .reconcile_user_proxy(intent(session(), 1, true, false), None)
        .await
        .unwrap();
    assert_eq!(unavailable.status.local_listener, TakeoverStatus::Failed);
    assert_eq!(unavailable.status.system_proxy, TakeoverStatus::Failed);
    assert_eq!(os.read().unwrap(), original);

    for endpoint in ["127.0.0.1:0", "192.0.2.1:7890"] {
        let error = takeover
            .reconcile_user_proxy(
                intent(session(), 2, true, false),
                Some(endpoint.parse().unwrap()),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(error.code, ErrorCode::ValidationFailed);
        assert_eq!(os.read().unwrap(), original);
    }
    let port = "127.0.0.1:7890".parse().unwrap();
    let next_port = "127.0.0.1:7891".parse().unwrap();
    let active = takeover
        .reconcile_user_proxy(intent(session(), 2, true, false), Some(port))
        .await
        .unwrap();
    assert_eq!(active.status.system_proxy, TakeoverStatus::On);
    assert_eq!(os.read().unwrap().server, "127.0.0.1:7890");
    let duplicate = takeover
        .reconcile_user_proxy(intent(session(), 2, true, false), Some(port))
        .await
        .unwrap();
    assert_eq!(duplicate.status.system_proxy, TakeoverStatus::On);
    let replay = takeover
        .reconcile_user_proxy(intent(session(), 2, true, false), Some(next_port))
        .await
        .err()
        .unwrap();
    assert_eq!(replay.code, ErrorCode::VersionConflict);
    let changed = takeover
        .reconcile_user_proxy(intent(session(), 3, true, false), Some(next_port))
        .await
        .unwrap();
    assert_eq!(changed.status.system_proxy, TakeoverStatus::Failed);
    assert_eq!(changed.issues[0].code, ErrorCode::VersionConflict);
    assert_eq!(os.read().unwrap().server, "127.0.0.1:7890");

    let stopped = takeover
        .reconcile_user_proxy(intent(session(), 4, false, false), None)
        .await
        .unwrap();
    assert_eq!(stopped.status.system_proxy, TakeoverStatus::Off);
    assert_eq!(os.read().unwrap(), original);
}

#[derive(Clone)]
struct DelayedTun {
    request_started: Arc<tokio::sync::Notify>,
    finish: Arc<tokio::sync::Notify>,
    applied: Arc<Mutex<bool>>,
}

#[async_trait::async_trait]
impl TunPort for DelayedTun {
    async fn reconcile(
        &self,
        _session: &SessionId,
        _sequence: &Sequence,
        target: Option<&TunTarget>,
    ) -> Result<(), AppError> {
        if target.is_some() {
            self.request_started.notify_one();
            self.finish.notified().await;
        }
        *self.applied.lock().unwrap() = target.is_some();
        Ok(())
    }
}

#[tokio::test]
async fn stop_and_caller_cancellation_recover_an_in_flight_helper_write() {
    let scratch = Scratch::new();
    let mut os = FakeProxy::new();
    let original = os.read().unwrap();
    let tun = DelayedTun {
        request_started: Arc::new(tokio::sync::Notify::new()),
        finish: Arc::new(tokio::sync::Notify::new()),
        applied: Arc::new(Mutex::new(false)),
    };
    let takeover = Arc::new(WindowsTakeover::new(
        ProxyTakeover::open(os.clone(), scratch.path()).unwrap(),
        tun.clone(),
    ));
    takeover.bind_session(session()).unwrap();
    takeover
        .set_targets(
            &session(),
            WindowsTargets {
                listener_ready: true,
                proxy: Some(manual()),
                tun: Some(target(Uuid::from_u128(10))),
            },
        )
        .unwrap();
    let start = tokio::spawn({
        let takeover = takeover.clone();
        async move { takeover.reconcile(intent(session(), 1, true, true)).await }
    });
    tun.request_started.notified().await;
    start.abort();
    assert!(start.await.err().unwrap().is_cancelled());
    tun.finish.notify_one();
    let stopped = takeover
        .reconcile(intent(session(), 2, false, false))
        .await
        .unwrap();
    assert_eq!(stopped.status.tun, TakeoverStatus::Off);
    assert!(!*tun.applied.lock().unwrap());
    assert_eq!(os.read().unwrap(), original);
}

#[tokio::test]
async fn pac_server_serves_only_the_session_url_on_loopback() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let script = "function FindProxyForURL(url, host) { return 'DIRECT'; }";
    let pac = PacServer::bind(&session(), script).await.unwrap();
    let ProxyConfig::Pac { endpoint } = pac.config() else {
        panic!("expected PAC config")
    };
    assert!(endpoint.ip().is_loopback());
    let path = "/flclash.pac?v=00000000-0000-0000-0000-000000000001";
    for (method, route, status, body) in [
        ("GET", path, "200 OK", script),
        ("HEAD", path, "200 OK", ""),
        ("POST", path, "405 Method Not Allowed", ""),
        ("GET", "/flclash.pac?v=outside-session", "404 Not Found", ""),
    ] {
        let reply = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let mut client = TcpStream::connect(endpoint).await.unwrap();
            let request = format!("{method} {route} HTTP/1.1\r\nHost: {endpoint}\r\n\r\n");
            client.write_all(request.as_bytes()).await.unwrap();
            let mut text = String::new();
            client.read_to_string(&mut text).await.unwrap();
            text
        })
        .await
        .unwrap();
        assert!(
            reply.starts_with(&format!("HTTP/1.1 {status}\r\n")),
            "{reply}"
        );
        let (headers, actual) = reply.split_once("\r\n\r\n").unwrap();
        assert_eq!(actual, body);
        if status == "200 OK" {
            assert!(headers.contains("Content-Type: application/x-ns-proxy-autoconfig"));
            assert!(headers.contains("Cache-Control: no-store"));
        }
    }
}
