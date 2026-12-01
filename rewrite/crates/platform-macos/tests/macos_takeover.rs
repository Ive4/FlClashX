use flclash_contracts::{
    model::{AppError, ErrorCode, Sequence, SessionId},
    ports::{TakeoverIntent, TakeoverPort, TakeoverReport, TakeoverRequirements},
    runtime::TakeoverStatus,
};
use flclash_platform_macos::{
    MacTakeover,
    system_state::{
        NetworkPort, Protocol, ProxyMode, ServiceId, TakeoverSettings, Update, WriteError,
    },
    tun::{TunDns, TunPermission},
};
use plist::{Dictionary, Value};
use std::{
    collections::BTreeMap,
    num::NonZeroU16,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use uuid::Uuid;

const WIFI: &str = "wifi-service-id";
const ETHERNET: &str = "ethernet-service-id";
const STOPPED: TakeoverRequirements = TakeoverRequirements {
    local_listener: false,
    system_proxy: false,
    tun: false,
    vpn: false,
    vpn_http_proxy: false,
};
const PROXY: TakeoverRequirements = TakeoverRequirements {
    local_listener: true,
    system_proxy: true,
    ..STOPPED
};
const PROXY_AND_TUN: TakeoverRequirements = TakeoverRequirements { tun: true, ..PROXY };

type Target = (ServiceId, Protocol);

#[derive(Clone, Copy)]
enum Failure {
    BeforeCommit,
    AfterCommit,
}

#[derive(Default)]
struct OsState {
    active: Vec<ServiceId>,
    settings: BTreeMap<Target, Dictionary>,
    effective: BTreeMap<Target, Dictionary>,
    fail_next: BTreeMap<Target, Failure>,
    writes: Vec<Target>,
}

#[derive(Default)]
struct FakeOs(Mutex<OsState>);

impl FakeOs {
    fn set_active(&self, services: &[&str]) {
        self.0.lock().unwrap().active = services.iter().map(|id| ServiceId((*id).into())).collect();
    }

    fn edit(&self, service: &str, protocol: Protocol, settings: Dictionary) {
        let mut os = self.0.lock().unwrap();
        let target = (ServiceId(service.into()), protocol);
        os.settings.insert(target.clone(), settings.clone());
        os.effective.insert(target, settings);
    }

    fn current(&self, service: &str, protocol: Protocol) -> Dictionary {
        self.0.lock().unwrap().effective[&(ServiceId(service.into()), protocol)].clone()
    }

    fn fail_next(&self, service: &str, protocol: Protocol, failure: Failure) {
        self.0
            .lock()
            .unwrap()
            .fail_next
            .insert((ServiceId(service.into()), protocol), failure);
    }
}

impl NetworkPort for FakeOs {
    fn active_services(&self) -> Result<Vec<ServiceId>, AppError> {
        Ok(self.0.lock().unwrap().active.clone())
    }

    fn read(
        &self,
        service: &ServiceId,
        protocol: Protocol,
    ) -> Result<Option<Dictionary>, AppError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .settings
            .get(&(service.clone(), protocol))
            .cloned())
    }

    fn compare_and_set(
        &self,
        service: &ServiceId,
        protocol: Protocol,
        expected: &Dictionary,
        replacement: &Dictionary,
    ) -> Result<Update, WriteError> {
        let mut os = self.0.lock().unwrap();
        let target = (service.clone(), protocol);
        let Some(current) = os.settings.get(&target) else {
            return Ok(Update::Missing);
        };
        if current != expected {
            return Ok(Update::Conflict);
        }
        let failure = os.fail_next.remove(&target);
        let error = || AppError::new(ErrorCode::NetworkUnavailable);
        if matches!(failure, Some(Failure::BeforeCommit)) {
            return Err(WriteError::Unchanged(error()));
        }
        os.writes.push(target.clone());
        os.settings.insert(target.clone(), replacement.clone());
        if matches!(failure, Some(Failure::AfterCommit)) {
            return Err(WriteError::ActivationPending(error()));
        }
        os.effective.insert(target, replacement.clone());
        Ok(Update::Applied)
    }
}

#[derive(Default)]
struct Permission(AtomicBool);

impl TunPermission for Permission {
    fn check(&self) -> Result<(), AppError> {
        if self.0.load(Ordering::Relaxed) {
            Ok(())
        } else {
            Err(AppError::new(ErrorCode::PermissionDenied))
        }
    }
}

struct Fixture {
    os: Arc<FakeOs>,
    permission: Arc<Permission>,
    takeover: MacTakeover,
    runtime: tokio::runtime::Runtime,
    session: SessionId,
}

impl Fixture {
    fn new() -> Self {
        Self::with_proxy(ProxyMode::Manual {
            port: NonZeroU16::new(7890).unwrap(),
            bypass: vec!["*.example.test".into()],
        })
    }

    fn with_proxy(proxy: ProxyMode) -> Self {
        let os = Arc::new(FakeOs::default());
        for service in [WIFI, ETHERNET] {
            os.edit(
                service,
                Protocol::Proxies,
                proxy_settings("existing.example.test", 8080),
            );
            os.edit(
                service,
                Protocol::Dns,
                dictionary([("SearchDomains", strings(&["example.test"]))]),
            );
        }
        os.set_active(&[WIFI]);
        let permission = Arc::new(Permission(AtomicBool::new(true)));
        Self {
            takeover: MacTakeover::new(
                os.clone(),
                permission.clone(),
                TakeoverSettings {
                    proxy: Some(proxy),
                    tun_dns: TunDns::Replace(vec!["198.18.0.2".parse().unwrap()]),
                },
            ),
            os,
            permission,
            runtime: tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap(),
            session: SessionId(Uuid::from_u128(1)),
        }
    }

    fn apply(&self, sequence: &str, desired: TakeoverRequirements) -> TakeoverReport {
        let report = self
            .intent(self.session.clone(), sequence, desired)
            .unwrap();
        assert_eq!(report.session_id, self.session);
        assert_eq!(report.sequence.0, sequence);
        report
    }

    fn intent(
        &self,
        session_id: SessionId,
        sequence: &str,
        desired: TakeoverRequirements,
    ) -> Result<TakeoverReport, AppError> {
        self.runtime
            .block_on(self.takeover.reconcile(TakeoverIntent {
                session_id,
                sequence: Sequence(sequence.into()),
                desired,
            }))
    }
}

fn dictionary<const N: usize>(fields: [(&str, Value); N]) -> Dictionary {
    fields.into_iter().collect()
}

fn strings(values: &[&str]) -> Value {
    Value::Array(
        values
            .iter()
            .map(|value| Value::String((*value).into()))
            .collect(),
    )
}

fn proxy_settings(host: &str, port: u64) -> Dictionary {
    dictionary([
        ("HTTPEnable", 1_u64.into()),
        ("HTTPProxy", host.into()),
        ("HTTPPort", port.into()),
        ("ExceptionsList", strings(&["intranet.example.test"])),
    ])
}

#[test]
fn macos_service_change_restores_owned_dns_and_proxy() {
    let app = Fixture::new();
    let wifi_proxy = app.os.current(WIFI, Protocol::Proxies);
    let wifi_dns = app.os.current(WIFI, Protocol::Dns);
    let ethernet_dns = app.os.current(ETHERNET, Protocol::Dns);
    assert_eq!(app.apply("1", PROXY_AND_TUN).status.tun, TakeoverStatus::On);

    app.os.set_active(&[ETHERNET]);
    app.apply("2", PROXY_AND_TUN);
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), wifi_proxy);
    assert_eq!(app.os.current(WIFI, Protocol::Dns), wifi_dns);
    assert_eq!(
        app.os.current(ETHERNET, Protocol::Proxies).get("HTTPProxy"),
        Some(&"127.0.0.1".into())
    );

    let ethernet_proxy = proxy_settings("other-app.example.test", 1234);
    app.os
        .edit(ETHERNET, Protocol::Proxies, ethernet_proxy.clone());
    assert!(app.apply("3", STOPPED).issues.is_empty());
    assert_eq!(app.os.current(ETHERNET, Protocol::Proxies), ethernet_proxy);
    assert_eq!(app.os.current(ETHERNET, Protocol::Dns), ethernet_dns);
}

#[test]
fn macos_permission_denied_leaves_existing_proxy() {
    let app = Fixture::new();
    let original_proxy = app.os.current(WIFI, Protocol::Proxies);
    let original_dns = app.os.current(WIFI, Protocol::Dns);
    app.permission.0.store(false, Ordering::Relaxed);

    let denied = app.apply("1", PROXY_AND_TUN);
    assert_eq!(denied.issues[0].code, ErrorCode::PermissionDenied);
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), original_proxy);
    assert_eq!(app.os.current(WIFI, Protocol::Dns), original_dns);
    assert!(app.os.0.lock().unwrap().writes.is_empty());

    app.apply("2", PROXY);
    let active_proxy = app.os.current(WIFI, Protocol::Proxies);
    app.os.set_active(&[ETHERNET]);
    assert_eq!(
        app.apply("3", PROXY_AND_TUN).status.system_proxy,
        TakeoverStatus::On
    );
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), active_proxy);
    app.apply("4", STOPPED);
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), original_proxy);
}

#[test]
fn stop_restores_captured_service_without_requiring_a_current_network() {
    let app = Fixture::new();
    let wifi_proxy = app.os.current(WIFI, Protocol::Proxies);
    let ethernet_proxy = app.os.current(ETHERNET, Protocol::Proxies);
    app.apply("1", PROXY);
    app.os.set_active(&[]);

    assert!(app.apply("2", STOPPED).issues.is_empty());
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), wifi_proxy);
    assert_eq!(app.os.current(ETHERNET, Protocol::Proxies), ethernet_proxy);
}

#[test]
fn restore_keeps_external_groups_and_restores_independent_owned_groups() {
    let app = Fixture::new();
    app.apply("1", PROXY_AND_TUN);
    let mut proxy = app.os.current(WIFI, Protocol::Proxies);
    proxy.insert("HTTPProxy".into(), "external.example.test".into());
    proxy.insert("HTTPPort".into(), 8081_u64.into());
    proxy.insert("CustomMetadata".into(), Value::Data(vec![1, 2, 3]));
    app.os.edit(WIFI, Protocol::Proxies, proxy);
    let mut dns = app.os.current(WIFI, Protocol::Dns);
    assert_eq!(dns.get("ServerAddresses"), Some(&strings(&["198.18.0.2"])));
    dns.insert("SearchDomains".into(), strings(&["external.test"]));
    app.os.edit(WIFI, Protocol::Dns, dns);

    let report = app.apply("2", STOPPED);
    assert!(report.issues.is_empty());
    let proxy = app.os.current(WIFI, Protocol::Proxies);
    assert_eq!(
        proxy.get("HTTPProxy"),
        Some(&"external.example.test".into())
    );
    assert_eq!(proxy.get("HTTPPort"), Some(&8081_u64.into()));
    assert_eq!(proxy.get("HTTPEnable"), Some(&1_u64.into()));
    assert_eq!(
        proxy.get("CustomMetadata"),
        Some(&Value::Data(vec![1, 2, 3]))
    );
    assert_eq!(proxy.get("HTTPSEnable"), None);
    assert_eq!(proxy.get("SOCKSEnable"), None);
    assert_eq!(
        app.os.current(WIFI, Protocol::Dns),
        dictionary([("SearchDomains", strings(&["external.test"]))])
    );
}

#[test]
fn failed_restore_is_retried_without_touching_already_restored_settings() {
    let app = Fixture::new();
    let original_proxy = app.os.current(WIFI, Protocol::Proxies);
    let original_dns = app.os.current(WIFI, Protocol::Dns);
    app.apply("1", PROXY_AND_TUN);
    app.os.fail_next(WIFI, Protocol::Dns, Failure::BeforeCommit);
    let partial = app.apply("2", STOPPED);
    assert_eq!(partial.status.tun, TakeoverStatus::Failed);
    assert_eq!(partial.status.system_proxy, TakeoverStatus::Off);
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), original_proxy);
    assert_ne!(app.os.current(WIFI, Protocol::Dns), original_dns);

    let external = proxy_settings("edited-after-stop.example.test", 8888);
    app.os.edit(WIFI, Protocol::Proxies, external.clone());
    assert!(app.apply("3", STOPPED).issues.is_empty());
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), external);
    assert_eq!(app.os.current(WIFI, Protocol::Dns), original_dns);
}

#[test]
fn restore_retries_activation_after_the_original_preferences_were_committed() {
    let app = Fixture::new();
    let original = app.os.current(WIFI, Protocol::Proxies);
    app.apply("1", PROXY);
    app.os
        .fail_next(WIFI, Protocol::Proxies, Failure::AfterCommit);

    assert_eq!(
        app.apply("2", STOPPED).status.system_proxy,
        TakeoverStatus::Failed
    );
    assert_eq!(
        app.os
            .read(&ServiceId(WIFI.into()), Protocol::Proxies)
            .unwrap(),
        Some(original.clone())
    );
    assert_ne!(app.os.current(WIFI, Protocol::Proxies), original);
    assert!(app.apply("3", STOPPED).issues.is_empty());
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), original);
}

#[test]
fn apply_failure_rolls_back_the_candidate_including_committed_but_inactive_settings() {
    let app = Fixture::new();
    let original_proxy = app.os.current(WIFI, Protocol::Proxies);
    let original_dns = app.os.current(WIFI, Protocol::Dns);
    app.os.fail_next(WIFI, Protocol::Dns, Failure::AfterCommit);

    let rejected = app.apply("1", PROXY_AND_TUN);
    assert!(!rejected.issues.is_empty());
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), original_proxy);
    assert_eq!(app.os.current(WIFI, Protocol::Dns), original_dns);
    assert_eq!(
        app.os.read(&ServiceId(WIFI.into()), Protocol::Dns).unwrap(),
        Some(original_dns)
    );
}

#[test]
fn pac_disables_manual_and_auto_discovery_then_restores_prior_modes() {
    let url = "http://127.0.0.1:7891/proxy.pac?generation=4";
    let app = Fixture::with_proxy(ProxyMode::Pac {
        url: url.parse().unwrap(),
    });
    let mut original = app.os.current(WIFI, Protocol::Proxies);
    original.insert("ProxyAutoConfigJavaScript".into(), "existing script".into());
    original.insert("ProxyAutoDiscoveryEnable".into(), 1_u64.into());
    app.os.edit(WIFI, Protocol::Proxies, original.clone());

    assert_eq!(
        app.apply("1", PROXY).status.system_proxy,
        TakeoverStatus::On
    );
    let applied = app.os.current(WIFI, Protocol::Proxies);
    assert_eq!(applied.get("ProxyAutoConfigURLString"), Some(&url.into()));
    assert_eq!(applied.get("ProxyAutoConfigEnable"), Some(&1_u64.into()));
    for key in [
        "HTTPEnable",
        "HTTPSEnable",
        "SOCKSEnable",
        "ProxyAutoDiscoveryEnable",
    ] {
        assert_eq!(applied.get(key), Some(&0_u64.into()));
    }
    assert!(!applied.contains_key("ProxyAutoConfigJavaScript"));
    assert!(app.apply("2", STOPPED).issues.is_empty());
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), original);
}

#[test]
fn non_loopback_pac_is_rejected_without_writes() {
    let app = Fixture::with_proxy(ProxyMode::Pac {
        url: "http://outside.example.test/proxy.pac".parse().unwrap(),
    });
    let result = app.apply("1", PROXY);
    assert_eq!(result.issues[0].code, ErrorCode::ValidationFailed);
    assert!(app.os.0.lock().unwrap().writes.is_empty());
}

#[test]
fn ignores_older_duplicate_and_foreign_intents_without_writes() {
    let app = Fixture::new();
    app.apply("9", PROXY);
    app.apply("10", STOPPED);
    let write_count = app.os.0.lock().unwrap().writes.len();

    for (session, seq) in [
        (app.session.clone(), "9"),
        (app.session.clone(), "10"),
        (SessionId(Uuid::from_u128(2)), "11"),
    ] {
        let result = app.intent(session, seq, PROXY_AND_TUN);
        assert!(matches!(result, Err(error) if error.code == ErrorCode::StaleSession));
    }
    assert_eq!(app.os.0.lock().unwrap().writes.len(), write_count);
}

#[test]
fn automatic_switch_does_not_retake_a_service_changed_by_another_app() {
    let app = Fixture::new();
    app.apply("1", PROXY);
    let external = proxy_settings("external.example.test", 9999);
    app.os.edit(WIFI, Protocol::Proxies, external.clone());
    app.os.set_active(&[ETHERNET]);
    assert_eq!(
        app.apply("2", PROXY).status.system_proxy,
        TakeoverStatus::On
    );

    app.os.set_active(&[WIFI]);
    assert_eq!(
        app.apply("3", PROXY).status.system_proxy,
        TakeoverStatus::Failed
    );
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), external);
    app.apply("4", STOPPED);
    assert_eq!(
        app.apply("5", PROXY).status.system_proxy,
        TakeoverStatus::On
    );
    app.apply("6", STOPPED);
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), external);
}

#[test]
fn a_new_host_restores_journaled_settings_and_retries_partial_cleanup() {
    let app = Fixture::new();
    let original_dns = app.os.current(WIFI, Protocol::Dns);
    let original_wifi = app.os.current(WIFI, Protocol::Proxies);
    let path = std::env::temp_dir().join(format!(
        "flclashx-m11-{}-ownership.plist",
        std::process::id()
    ));
    assert!(!path.exists());
    let settings = || TakeoverSettings {
        proxy: Some(ProxyMode::Manual {
            port: NonZeroU16::new(7890).unwrap(),
            bypass: vec![],
        }),
        tun_dns: TunDns::Replace(vec!["198.18.0.2".parse().unwrap()]),
    };
    let open = || {
        MacTakeover::with_recovery_file(
            app.os.clone(),
            app.permission.clone(),
            settings(),
            path.clone(),
        )
        .unwrap()
    };
    let reconcile = |takeover: &MacTakeover, session, sequence: &str, desired| {
        app.runtime
            .block_on(takeover.reconcile(TakeoverIntent {
                session_id: SessionId(Uuid::from_u128(session)),
                sequence: Sequence(sequence.into()),
                desired,
            }))
            .unwrap()
    };
    let first = open();
    assert!(reconcile(&first, 1, "1", PROXY_AND_TUN).issues.is_empty());
    assert_ne!(app.os.current(WIFI, Protocol::Proxies), original_wifi);
    drop(first);

    let external = proxy_settings("external-after-exit.example.test", 9999);
    app.os.edit(WIFI, Protocol::Proxies, external.clone());
    app.os.set_active(&[ETHERNET]);
    app.os.fail_next(WIFI, Protocol::Dns, Failure::BeforeCommit);
    let recovered = open();
    let partial = reconcile(&recovered, 2, "1", STOPPED);
    assert_eq!(partial.status.tun, TakeoverStatus::Failed);
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), external);
    assert_ne!(app.os.current(WIFI, Protocol::Dns), original_dns);
    drop(recovered);

    assert!(reconcile(&open(), 3, "1", STOPPED).issues.is_empty());
    assert_eq!(app.os.current(WIFI, Protocol::Dns), original_dns);
    assert_eq!(app.os.current(WIFI, Protocol::Proxies), external);
    std::fs::remove_file(path).unwrap();
}
