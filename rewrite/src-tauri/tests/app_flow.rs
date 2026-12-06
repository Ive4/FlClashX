#![cfg(windows)]

#[path = "app_flow/diagnostics.rs"]
mod diagnostics;
#[path = "app_flow/dns_records.rs"]
mod dns_records;
#[path = "app_flow/editor.rs"]
mod editor;
#[path = "app_flow/legacy_archive.rs"]
mod legacy_archive;
#[path = "app_flow/live_apply.rs"]
mod live_apply;
#[path = "app_flow/script.rs"]
mod script;
#[path = "app_flow/subscription_proxy.rs"]
mod subscription_proxy;
#[path = "app_flow/subscription_scheduler.rs"]
mod subscription_scheduler;
#[path = "app_flow/subscription_tls.rs"]
mod subscription_tls;
#[path = "app_flow/webdav.rs"]
mod webdav;

use std::{
    io::{ErrorKind, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use flclash_config_data::{ImportIdentity, SourceAccessError};
use flclash_contracts::{
    config::ConnectionShortcutStatus,
    model::{AppError, CredentialRef, ErrorCode, RequestId},
    runtime::{AppEvent, AppSnapshot, RUNTIME_EVENT},
    wire::{
        READ_COMMAND, ReadReply, ReadRequest, SNAPSHOT_COMMAND, WRITE_COMMAND, WriteReply,
        WriteRequest,
    },
};
use flclash_desktop_host::{
    AttachRequest, AttachmentCredential, DetachDisposition, HostIntent, TrayAction,
    ipc::{BackgroundReply, BackgroundRequest, IpcServer},
};
use flclash_tauri::{
    AppCommandService, CompleteConnectionShortcut, ConnectionShortcut, DesktopService,
    ViewerReadiness, forward_runtime_events, register_app_commands,
};
use serde_json::{Value, json};
use tauri::{
    Listener, Manager, WebviewWindow, WebviewWindowBuilder,
    async_runtime::{block_on, spawn},
    ipc::CallbackFn,
    test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder, mock_context, noop_assets},
    webview::InvokeRequest,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn subscription_user_agent_replays_saves_and_reaches_each_download_after_reopen() {
    use std::io::{BufRead, BufReader};
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().into(),
        selections: Default::default(),
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/subscription", listener.local_addr().unwrap());
    let (send, observed) = mpsc::channel();
    let server = std::thread::spawn(move || {
        for _ in 0..4 {
            let (mut stream, _) = listener.accept().unwrap();
            let headers: Vec<_> = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect();
            let user_agent = headers
                .iter()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("user-agent")
                        .then(|| value.trim().to_owned())
                })
                .unwrap();
            send.send(user_agent).unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nmode: rule",
                )
                .unwrap();
        }
    });
    let get = |window: &WebviewWindow<MockRuntime>| {
        read(window, "settings", json!({"kind":"get"})).unwrap()["settings"].clone()
    };
    let change = |expected: &Value, agent: Value| json!({"kind":"save","expected":expected,"patch":{"network":{"subscriptionUserAgent":agent}}});
    let default = json!({"kind":"default"});
    let custom = json!({"kind":"custom","value":"Acme/2.1 (desktop)"});
    let (app, window, service) = profile_window(home.path(), dialogs.clone());
    let initial = get(&window);
    assert_eq!(initial["network"]["subscriptionUserAgent"], default);
    let imported = write(
        &window,
        901,
        "profiles",
        json!({"kind":"import","items":[{"kind":"url","url":url}]}),
    )
    .unwrap();
    assert_eq!(observed.recv_timeout(WAIT).unwrap(), "FlClashX");
    let id = &imported["reply"]["results"][0]["profile"]["id"];
    let refresh = json!({"kind":"refresh","ids":[id]});
    let before = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"].clone();
    let save = change(&initial["revision"], custom.clone());
    let receipt = write(&window, 902, "settings", save.clone()).unwrap();
    assert_eq!(receipt["reply"]["receipt"]["effect"], "liveUpdate");
    assert_eq!(get(&window)["network"]["subscriptionUserAgent"], custom);
    assert_eq!(
        write(
            &window,
            903,
            "settings",
            change(&initial["revision"], default.clone())
        )
        .unwrap_err()["code"],
        "version_conflict"
    );
    let revision = get(&window)["revision"].clone();
    for (index, value) in ["", "bad\r\nX-Injected: true", &"A".repeat(513)]
        .into_iter()
        .enumerate()
    {
        let invalid = change(&revision, json!({"kind":"custom","value":value}));
        assert_eq!(
            write(&window, 920 + index as u16, "settings", invalid).unwrap_err()["field"],
            "subscriptionUserAgent"
        );
    }
    assert_eq!(get(&window)["revision"], revision);
    let unchanged = write(
        &window,
        925,
        "settings",
        json!({"kind":"save","expected":revision,"patch":{"network":{}}}),
    )
    .unwrap();
    assert_eq!(unchanged["reply"]["receipt"]["savedRevision"], revision);
    let unsupported =
        json!({"kind":"save","expected":revision,"patch":{"network":{"tun":true},"appearance":{}}});
    assert_eq!(
        write(&window, 926, "settings", unsupported).unwrap_err()["code"],
        "unsupported_config"
    );
    assert_eq!(
        write(&window, 929, "settings", json!({"kind":"confirmReconnect","revision":revision}))
            .unwrap_err()["code"],
        "unsupported_config"
    );
    let future = json!((revision.as_str().unwrap().parse::<u64>().unwrap() + 1).to_string());
    let future_save = change(&future, custom.clone());
    let rejected = write(&window, 927, "settings", future_save.clone()).unwrap_err();
    assert_eq!(rejected["code"], "version_conflict");
    write(&window, 904, "profiles", refresh.clone()).unwrap();
    assert_eq!(observed.recv_timeout(WAIT).unwrap(), "Acme/2.1 (desktop)");
    assert_eq!(
        invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"],
        before
    );
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window(home.path(), dialogs);
    assert_eq!(
        write(&window, 902, "settings", save.clone()).unwrap(),
        receipt
    );
    write(&window, 905, "profiles", refresh.clone()).unwrap();
    assert_eq!(observed.recv_timeout(WAIT).unwrap(), "Acme/2.1 (desktop)");
    let reset = change(&revision, default.clone());
    write(&window, 906, "settings", reset).unwrap();
    assert_eq!(write(&window, 902, "settings", save).unwrap(), receipt);
    assert_eq!(get(&window)["revision"], future);
    assert_eq!(
        write(&window, 927, "settings", future_save).unwrap_err(),
        rejected
    );
    assert_eq!(get(&window)["network"]["subscriptionUserAgent"], default);
    write(&window, 907, "profiles", refresh).unwrap();
    assert_eq!(observed.recv_timeout(WAIT).unwrap(), "FlClashX");
    server.join().unwrap();
    block_on(service.shutdown()).unwrap();
}

#[derive(Default)]
struct TestShortcut {
    active: Arc<Mutex<Option<String>>>,
    issue: Arc<Mutex<Option<AppError>>>,
}

impl ConnectionShortcut for TestShortcut {
    fn prepare(
        &self,
        _: Option<AttachmentCredential>,
        accelerator: Option<&str>,
    ) -> Result<CompleteConnectionShortcut, AppError> {
        if accelerator == Some("Ctrl+Shift+L") {
            return Err(AppError::new(ErrorCode::PermissionDenied));
        }
        let active = self.active.clone();
        let issue = self.issue.clone();
        let staged = accelerator.map(str::to_owned);
        Ok(Box::new(move |saved| {
            if saved {
                *active.lock().unwrap() = staged;
                *issue.lock().unwrap() = None;
            }
        }))
    }

    fn status(&self) -> ConnectionShortcutStatus {
        if let Some(error) = self.issue.lock().unwrap().clone() {
            return ConnectionShortcutStatus::Unavailable { error };
        }
        if self.active.lock().unwrap().is_some() {
            ConnectionShortcutStatus::Registered {}
        } else {
            ConnectionShortcutStatus::Disabled {}
        }
    }
}

#[tokio::test]
async fn connection_shortcut_save_preserves_active_binding_on_conflict_and_store_failure() {
    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("profiles.sqlite3");
    {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE subscription_settings (
                singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                revision INTEGER NOT NULL,
                user_agent TEXT
            );
            INSERT INTO subscription_settings VALUES (1, 3, 'Existing/1');",
            )
            .unwrap();
    }
    let open = |safe_mode| {
        DesktopService::open(
            home.path().join("unused-core"),
            home.path().into(),
            safe_mode,
        )
        .unwrap()
    };
    let service = open(false);
    let shortcut = Arc::new(TestShortcut::default());
    let controller: Arc<dyn ConnectionShortcut> = shortcut.clone();
    service.install_connection_shortcut(Arc::downgrade(&controller));
    let saved = |service: &DesktopService| service.saved_connection_shortcut().unwrap();
    let change = |expected: &str, value: &str| {
        serde_json::from_value::<WriteRequest>(json!({
            "requestId": Uuid::new_v4(),
            "action": { "kind": "settings", "action": {
                "kind": "save", "expected": expected, "patch": {
                    "desktop": { "toggleConnectionShortcut": value }
                }
            }}
        }))
        .unwrap()
    };
    assert_eq!(saved(&service), None);
    let query =
        || serde_json::from_value(json!({"kind":"settings","query":{"kind":"get"}})).unwrap();
    *shortcut.issue.lock().unwrap() = Some(AppError::new(ErrorCode::PermissionDenied));
    let settings = serde_json::to_value(service.read(query()).await.unwrap()).unwrap();
    assert_eq!(
        settings["settings"]["connectionShortcutStatus"]["kind"],
        "unavailable"
    );
    let first = change("3", "Ctrl+Shift+M");
    let receipt = service.write(first.clone()).await.unwrap();
    assert_eq!(saved(&service).as_deref(), Some("Ctrl+Shift+M"));
    let settings = serde_json::to_value(service.read(query()).await.unwrap()).unwrap();
    assert_eq!(
        settings["settings"]["connectionShortcutStatus"]["kind"],
        "registered"
    );

    let conflict = service
        .write(change("4", "Ctrl+Shift+L"))
        .await
        .err()
        .unwrap();
    assert_eq!(conflict.code, ErrorCode::PermissionDenied);
    let stale = service
        .write(change("3", "Ctrl+Shift+O"))
        .await
        .err()
        .unwrap();
    assert_eq!(stale.code, ErrorCode::VersionConflict);
    {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "CREATE TRIGGER abort_shortcut_test
             BEFORE UPDATE OF toggle_connection_shortcut ON subscription_settings
             WHEN NEW.toggle_connection_shortcut = 'Ctrl+Shift+U'
             BEGIN SELECT RAISE(ABORT, 'test settings write failure'); END;",
            )
            .unwrap();
    }
    assert!(service.write(change("4", "Ctrl+Shift+U")).await.is_err());
    assert_eq!(saved(&service).as_deref(), Some("Ctrl+Shift+M"));
    assert_eq!(
        shortcut.active.lock().unwrap().as_deref(),
        Some("Ctrl+Shift+M")
    );
    service.shutdown().await.unwrap();
    drop(service);

    let safe = open(true);
    assert_eq!(
        safe.saved_connection_shortcut()
            .unwrap_err()
            .field
            .as_deref(),
        Some("diagnosticMode")
    );
    assert_eq!(
        safe.write(change("4", ""))
            .await
            .err()
            .unwrap()
            .field
            .as_deref(),
        Some("diagnosticMode")
    );
    safe.shutdown().await.unwrap();
    drop(safe);

    let service = open(false);
    service.install_connection_shortcut(Arc::downgrade(&controller));
    assert_eq!(saved(&service).as_deref(), Some("Ctrl+Shift+M"));
    let disabled = service.write(change("4", "")).await.unwrap();
    assert_eq!(
        serde_json::to_value(disabled).unwrap()["reply"]["receipt"]["savedRevision"],
        "5"
    );
    assert_eq!(saved(&service), None);
    assert_eq!(*shortcut.active.lock().unwrap(), None);
    assert_eq!(
        serde_json::to_value(service.write(first).await.unwrap()).unwrap(),
        serde_json::to_value(receipt).unwrap(),
    );
    let settings = serde_json::to_value(service.read(query()).await.unwrap()).unwrap();
    assert_eq!(
        settings["settings"]["connectionShortcutStatus"]["kind"],
        "disabled"
    );
    assert_eq!(settings["settings"]["revision"], "5");
    assert_eq!(
        settings["settings"]["network"]["subscriptionUserAgent"]["value"],
        "Existing/1"
    );
    service.shutdown().await.unwrap();
}

#[test]
fn diagnostic_host_opens_without_reading_a_damaged_profile() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("profile.yaml"), [0xff]).unwrap();
    block_on(async {
        let core = home.path().join("missing-core.exe");
        let service = DesktopService::open(core, home.path().into(), true).unwrap();
        let request: WriteRequest = serde_json::from_value(json!({
            "requestId":"00000000-0000-4000-8000-000000000001",
            "action":{"kind":"runtime","action":{"kind":"setConnection","running":true}},
        }))
        .unwrap();
        match service.write(request).await {
            Err(error) => assert_eq!(error.code, ErrorCode::UnsupportedConfig),
            Ok(_) => panic!("diagnostic host started Core"),
        }
        let query =
            serde_json::from_value(json!({"kind":"settings","query":{"kind":"get"}})).unwrap();
        assert_eq!(
            service.read(query).await.err().unwrap().field.as_deref(),
            Some("diagnosticMode")
        );
        for (domain, action) in [
            ("settings", json!({"kind":"save","expected":"1","patch":{}})),
            ("native", json!({"kind":"selectFile"})),
            ("backup", preview_action(&json!(Uuid::new_v4()))),
        ] {
            let request = serde_json::from_value(
                json!({"requestId":Uuid::new_v4(),"action":{"kind":domain,"action":action}}),
            )
            .unwrap();
            let error = service.write(request).await.err().unwrap();
            assert_eq!(error.field.as_deref(), Some("diagnosticMode"));
        }
        service.shutdown().await.unwrap();
    });
}

fn invoke(window: &WebviewWindow<MockRuntime>, command: &str, args: Value) -> Result<Value, Value> {
    invoke_as(window, command, args, None)
}

fn invoke_as(
    window: &WebviewWindow<MockRuntime>,
    command: &str,
    args: Value,
    credential: Option<flclash_desktop_host::AttachmentCredential>,
) -> Result<Value, Value> {
    invoke_as_page(window, command, args, credential, None)
}

fn invoke_as_page(
    window: &WebviewWindow<MockRuntime>,
    command: &str,
    args: Value,
    credential: Option<flclash_desktop_host::AttachmentCredential>,
    page: Option<Uuid>,
) -> Result<Value, Value> {
    let mut headers = tauri::http::HeaderMap::new();
    if let Some(credential) = credential {
        let value = serde_json::to_value(credential).unwrap();
        headers.insert("x-flclash-viewer", value.as_str().unwrap().parse().unwrap());
    }
    if let Some(page) = page {
        headers.insert("x-flclash-editor-page", page.to_string().parse().unwrap());
    }
    invoke_with_headers(window, command, args, headers)
}

fn invoke_with_headers(
    window: &WebviewWindow<MockRuntime>,
    command: &str,
    args: Value,
    headers: tauri::http::HeaderMap,
) -> Result<Value, Value> {
    get_ipc_response(
        window,
        InvokeRequest {
            cmd: command.into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: "http://tauri.localhost".parse().unwrap(),
            body: args.into(),
            headers,
            invoke_key: INVOKE_KEY.into(),
        },
    )
    .map(|response| response.deserialize().unwrap())
}

#[test]
fn registered_main_commands_require_the_current_viewer_even_when_the_window_label_is_reused() {
    let home = tempfile::tempdir().unwrap();
    let service = block_on(async {
        DesktopService::open(home.path().join("unused-core"), home.path().into(), true).unwrap()
    });
    let background = service.background();
    let readiness = ViewerReadiness::default();
    let app = register_app_commands(
        mock_builder()
            .manage(background.clone())
            .manage(readiness.clone()),
        Arc::new(service.clone()),
    )
    .build(mock_context(noop_assets()))
    .unwrap();
    let attach = || {
        background
            .attach(AttachRequest {
                expected: background.status().window,
                client_id: Uuid::new_v4(),
            })
            .unwrap()
    };
    let main = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let foreign = WebviewWindowBuilder::new(&app, "foreign", Default::default())
        .build()
        .unwrap();
    let first = attach();
    readiness.opened(first.credential);
    let snapshot = |window: &WebviewWindow<MockRuntime>, credential| {
        invoke_as(window, SNAPSHOT_COMMAND, json!({}), credential)
    };
    assert_eq!(snapshot(&main, None).unwrap_err()["code"], "stale_session");
    assert_eq!(
        snapshot(&foreign, Some(first.credential)).unwrap_err()["code"],
        "stale_session"
    );
    assert_eq!(
        background.detach(first.window, false).disposition,
        DetachDisposition::TrayUnavailable
    );
    let before = snapshot(&main, Some(first.credential)).unwrap();
    let exit = json!({"request":{"requestId":Uuid::new_v4(),"action":{"kind":"native","action":{"kind":"exit"}}}});
    background.detach(first.window, true);
    assert_eq!(
        invoke_as(&main, WRITE_COMMAND, exit.clone(), Some(first.credential)).unwrap_err()["code"],
        "stale_session"
    );
    let next = attach();
    readiness.opened(next.credential);
    assert_eq!(
        invoke_as(&main, WRITE_COMMAND, exit, Some(first.credential)).unwrap_err()["code"],
        "stale_session"
    );
    assert_eq!(snapshot(&main, Some(next.credential)).unwrap(), before);
    block_on(service.shutdown()).unwrap();
    assert_eq!(
        snapshot(&main, Some(next.credential)).unwrap_err()["code"],
        "stale_session"
    );
}

fn write(
    window: &WebviewWindow<MockRuntime>,
    id: u16,
    domain: &str,
    action: Value,
) -> Result<Value, Value> {
    invoke(
        window,
        WRITE_COMMAND,
        json!({"request": {
            "requestId": format!("00000000-0000-4000-8000-{id:012}"),
            "action": {"kind": domain, "action": action},
        }}),
    )
}

fn read(window: &WebviewWindow<MockRuntime>, domain: &str, query: Value) -> Result<Value, Value> {
    invoke(
        window,
        READ_COMMAND,
        json!({"request": {"kind": domain, "query": query}}),
    )
}

#[test]
fn profile_command_imports_plaintext_and_replays_the_persisted_result() {
    let home = tempfile::tempdir().unwrap();
    let service = block_on(async {
        DesktopService::open(home.path().join("unused-core"), home.path().into(), false)
    })
    .unwrap();
    let app = register_app_commands(mock_builder(), Arc::new(service.clone()))
        .build(mock_context(noop_assets()))
        .unwrap();
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let import = json!({"kind":"import","items":[{"kind":"text","content":"mode: rule"}]});
    let result = write(&window, 801, "profiles", import.clone()).unwrap();
    assert_eq!(result["reply"]["results"][0]["kind"], "imported");
    assert_eq!(write(&window, 801, "profiles", import).unwrap(), result);
    let list = read(&window, "profiles", json!({"kind":"list"})).unwrap();
    assert_eq!(
        list["reply"]["list"]["profiles"].as_array().unwrap().len(),
        1
    );
    let profile = &result["reply"]["results"][0]["profile"];
    let detail = read(
        &window,
        "profiles",
        json!({"kind":"detail","id":profile["id"]}),
    )
    .unwrap();
    assert_eq!(detail["reply"]["detail"]["summary"], *profile);
    block_on(service.shutdown()).unwrap();
}

const CLASSIC: &[u8] = include_bytes!("../../../core/profile-codec/tests/fixtures/age/classic.age.armor");
const HYBRID: &[u8] = include_bytes!("../../../core/profile-codec/tests/fixtures/age/hybrid.age.armor");
const CLASSIC_IDENTITY: &str = include_str!("../../../core/profile-codec/tests/fixtures/age/classic.key");
const HYBRID_IDENTITY: &str = include_str!("../../../core/profile-codec/tests/fixtures/age/hybrid.key");

static AGE_FIXTURE_LISTENER: Mutex<()> = Mutex::new(());

#[test]
fn pasted_age_identity_can_retry_a_named_subscription_and_import_a_hybrid_file() {
    use std::io::{BufRead, BufReader};

    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("hybrid.age");
    std::fs::write(&path, HYBRID).unwrap();
    let dialogs = Arc::new(TestDialogs {
        path,
        selections: Default::default(),
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/subscription", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            assert!(BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .any(|line| line.is_empty()));
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", CLASSIC.len()).unwrap();
            stream.write_all(CLASSIC).unwrap();
        }
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let import = |key: &str| json!({
        "kind":"import", "items":[{"kind":"url","url":url}],
        "label":"加密订阅", "ageIdentity":key,
    });
    let failed = write(&window, 810, "profiles", import("incorrect fixture key")).unwrap();
    assert_eq!(failed["reply"]["results"][0]["kind"], "failed");
    assert_eq!(failed["reply"]["results"][0]["error"]["field"], "ageCredential");
    let imported = write(&window, 810, "profiles", import(CLASSIC_IDENTITY.trim())).unwrap();
    server.join().unwrap();
    assert_eq!(write(&window, 810, "profiles", import("receipt replay")).unwrap(), imported);

    let file = write(&window, 811, "native", json!({"kind":"selectFile"})).unwrap();
    let hybrid = write(&window, 812, "profiles", json!({
        "kind":"import", "items":[{"kind":"file","grant":file["reply"]["grant"]}],
        "ageIdentity":HYBRID_IDENTITY.trim(),
    })).unwrap();

    let db = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    let mut credentials = db.prepare("SELECT credential FROM profile_cache WHERE credential IS NOT NULL").unwrap();
    let credentials: Vec<TestSecret> = credentials.query_map([], |row| row.get::<_, String>(0)).unwrap()
        .map(|reference| {
            let reference: CredentialRef = serde_json::from_str(&reference.unwrap()).unwrap();
            let entry = keyring::Entry::new("FlClashX.Profile", &reference.0.to_string()).unwrap();
            TestSecret { reference, entry }
        }).collect();
    assert_eq!(credentials.len(), 2);
    assert_eq!(imported["reply"]["results"][0]["profile"]["label"], "加密订阅");
    assert_eq!(hybrid["reply"]["results"][0]["kind"], "imported");
    for reply in [failed, imported, hybrid] {
        assert!(!reply.to_string().contains("AGE-SECRET-KEY-"));
    }
    block_on(service.shutdown()).unwrap();
}

struct TestSecret {
    reference: CredentialRef,
    entry: keyring::Entry,
}

#[test]
fn creates_local_proxy_and_custom_profiles_through_the_bridge() {
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().into(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let local_proxy = |address: &str| json!({
        "kind":"importLocalProxy", "label":"本地代理", "address":address,
    });
    let invalid = write(&window, 813, "profiles", local_proxy("http://proxy.test:8080/path"))
        .unwrap_err();
    assert_eq!(invalid["field"], "address");
    let proxy = write(&window, 813, "profiles", local_proxy("socks5://[::1]:1080")).unwrap();
    assert_eq!(proxy["reply"]["results"][0]["profile"]["label"], "本地代理");
    let custom = write(&window, 814, "profiles", json!({
        "kind":"import", "items":[{"kind":"draft","draft":{
            "label":"自定义配置", "format":"yaml", "content":"mode: rule\nrules: [\"MATCH,DIRECT\"]", "resources":[],
        }}],
    })).unwrap();
    assert_eq!(custom["reply"]["results"][0]["profile"]["label"], "自定义配置");
    let listed = read(&window, "profiles", json!({"kind":"list"})).unwrap();
    assert_eq!(listed["reply"]["list"]["profiles"].as_array().unwrap().len(), 2);
    block_on(service.shutdown()).unwrap();
}

impl TestSecret {
    fn new(value: &str) -> Self {
        let reference = CredentialRef(Uuid::new_v4());
        let entry = keyring::Entry::new("FlClashX.Profile", &reference.0.to_string()).unwrap();
        let secret = Self { reference, entry };
        secret.set_password(value).unwrap();
        secret
    }

    fn set_password(&self, value: &str) -> keyring::Result<()> {
        let _vault = flclash_tauri::lock_windows_profile_vault()
            .map_err(|error| keyring::Error::NoStorageAccess(Box::new(error)))?;
        self.entry.set_password(value)
    }

    fn delete_credential(&self) -> keyring::Result<()> {
        let _vault = flclash_tauri::lock_windows_profile_vault()
            .map_err(|error| keyring::Error::NoStorageAccess(Box::new(error)))?;
        self.entry.delete_credential()
    }
}

impl Drop for TestSecret {
    fn drop(&mut self) {
        let _ = self.delete_credential();
    }
}

struct TestDialogs {
    path: PathBuf,
    selections: std::sync::Mutex<std::collections::VecDeque<(usize, Option<ImportIdentity>)>>,
}

impl flclash_tauri::ProfileDialogs for TestDialogs {
    fn select_profile_file(&self) -> Option<PathBuf> {
        Some(self.path.clone())
    }

    fn select_application(&self) -> Option<PathBuf> {
        Some(self.path.clone())
    }

    fn select_backup_export(&self) -> Option<PathBuf> {
        (self.path.extension().and_then(|ext| ext.to_str()) == Some("zip")).then(|| self.path.clone())
    }

    fn select_identity(&self, index: usize) -> Result<ImportIdentity, SourceAccessError> {
        let (slot, identity) = self
            .selections
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected identity prompt");
        assert_eq!(index, slot);
        identity.ok_or(SourceAccessError::PermissionDenied)
    }
}

#[tokio::test]
async fn selecting_a_desktop_application_returns_the_path_and_replays_the_selection() {
    let temp = tempfile::tempdir().unwrap();
    let program = temp.path().join("Application.exe");
    std::fs::write(&program, []).unwrap();
    let service = DesktopService::open_with_dialogs(
        temp.path().join("unused-core.exe"),
        temp.path().join("state"),
        false,
        Arc::new(TestDialogs {
            path: program.clone(),
            selections: Mutex::default(),
        }),
    )
    .unwrap();
    let request: WriteRequest = serde_json::from_value(json!({
        "requestId": Uuid::new_v4(),
        "action": { "kind": "native", "action": { "kind": "selectApplication" } }
    }))
    .unwrap();
    let expected = json!({
        "kind": "native",
        "reply": { "kind": "application", "applicationId": program }
    });

    assert_eq!(serde_json::to_value(service.write(request.clone()).await.unwrap()).unwrap(), expected);
    std::fs::remove_file(&program).unwrap();
    assert_eq!(serde_json::to_value(service.write(request).await.unwrap()).unwrap(), expected);
}

// The mock runtime retains its managed state after its window closes.
struct TestHostLifetime(std::sync::Weak<DesktopService>);

#[async_trait::async_trait]
impl AppCommandService for TestHostLifetime {
    async fn snapshot(&self) -> Result<AppSnapshot, AppError> {
        self.0.upgrade().unwrap().snapshot().await
    }
    async fn read(&self, request: ReadRequest) -> Result<ReadReply, AppError> {
        self.0.upgrade().unwrap().read(request).await
    }
    async fn read_record_detail_with_network(&self, id: String) -> Result<ReadReply, AppError> {
        self.0
            .upgrade()
            .unwrap()
            .read_record_detail_with_network(id)
            .await
    }
    async fn write(&self, request: WriteRequest) -> Result<WriteReply, AppError> {
        self.0.upgrade().unwrap().write(request).await
    }
    async fn write_attached(
        &self,
        request: WriteRequest,
        viewer: AttachmentCredential,
    ) -> Result<WriteReply, AppError> {
        self.0.upgrade().unwrap().write_attached(request, viewer).await
    }
}

fn profile_window(
    home: &std::path::Path,
    dialogs: Arc<dyn flclash_tauri::ProfileDialogs>,
) -> (
    tauri::App<MockRuntime>,
    WebviewWindow<MockRuntime>,
    Arc<DesktopService>,
) {
    profile_window_with_core(home, home.join("unused-core"), dialogs)
}

fn profile_window_with_core(
    home: &std::path::Path,
    core: PathBuf,
    dialogs: Arc<dyn flclash_tauri::ProfileDialogs>,
) -> (
    tauri::App<MockRuntime>,
    WebviewWindow<MockRuntime>,
    Arc<DesktopService>,
) {
    let service = Arc::new(
        block_on(async { DesktopService::open_with_dialogs(core, home.into(), false, dialogs) })
            .unwrap(),
    );
    service_window(service)
}

fn service_window(service: Arc<DesktopService>) -> (
    tauri::App<MockRuntime>,
    WebviewWindow<MockRuntime>,
    Arc<DesktopService>,
) {
    let readiness = ViewerReadiness::default();
    readiness.opened_local();
    let app = register_app_commands(
        mock_builder().manage(readiness),
        Arc::new(TestHostLifetime(Arc::downgrade(&service))),
    )
    .build(mock_context(noop_assets()))
    .unwrap();
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    (app, window, service)
}

#[test]
#[ignore = "changes current-user WinINet settings in the isolated Windows QA guest"]
fn windows_system_proxy_requires_opt_in_and_restores_wininet() {
    use flclash_platform_windows::WinInetProxy;
    use flclash_tauri::{HomeAdmission, LockedHome};

    assert_eq!(std::env::var("COMPUTERNAME").as_deref(), Ok("FLCLASHX-QA"));
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reservation.local_addr().unwrap();
    std::fs::write(
        home.path().join("profile.yaml"),
        format!("mixed-port: {}\nrules: ['MATCH,DIRECT']\n", proxy.port()),
    ).unwrap();
    let before = WinInetProxy::current_options().unwrap();
    let HomeAdmission::Owned(owner) = LockedHome::acquire(home.path()).unwrap() else {
        panic!("test home is already owned");
    };
    let service = Arc::new(block_on(async { DesktopService::open_native(core, owner, false).await }).unwrap());
    let (_app, window, service) = service_window(service);
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    drop(reservation);
    let exercise = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let snapshot = || block_on(service.snapshot()).unwrap();
        let start = |id, action| write(&window, id, "runtime", action).unwrap();
        assert!(snapshot().capabilities.system_proxy);
        start(710, json!({"kind":"setConnection","running":true}));
        assert_eq!(snapshot().state.takeover.system_proxy, flclash_contracts::runtime::TakeoverStatus::Off);
        assert_eq!(WinInetProxy::current_options().unwrap(), before);
        start(711, json!({"kind":"setConnection","running":false}));

        start(712, json!({"kind":"startWithSystemProxy"}));
        assert_eq!(snapshot().state.takeover.system_proxy, flclash_contracts::runtime::TakeoverStatus::On);
        let settings = WinInetProxy::current_options().unwrap();
        assert_eq!(settings.server, proxy.to_string());
        assert_ne!(settings.flags & 0x02, 0);
        drop(tunnel(settings.server.parse().unwrap(), target));
        start(713, json!({"kind":"setConnection","running":false}));
        assert_eq!(WinInetProxy::current_options().unwrap(), before);
    }));
    let stopped = block_on(service.shutdown());
    echo.abort();
    assert_eq!(WinInetProxy::current_options().unwrap(), before);
    exercise.unwrap();
    stopped.unwrap();
}

fn legacy_database(dir: &std::path::Path) -> PathBuf {
    let path = dir.join("database.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA user_version=26; CREATE TABLE profiles(id INTEGER PRIMARY KEY,type TEXT,label TEXT,url TEXT,age_secret_key TEXT,last_update_date INTEGER,auto_update INTEGER,auto_update_duration_millis INTEGER,subscription_info TEXT,[order] INTEGER)").unwrap();
    let cache = dir.join("profiles");
    std::fs::create_dir(&cache).unwrap();
    for (id, key) in [
        (9007199254740993_i64, Some(CLASSIC_IDENTITY)),
        (9007199254740997, None),
    ] {
        db.execute("INSERT INTO profiles VALUES (?1,'url',?2,'https://example.invalid/fixture',?3,NULL,0,3600000,NULL,NULL)", rusqlite::params![id, format!("Legacy {id}"), key]).unwrap();
        std::fs::write(cache.join(format!("{id}.yaml")), CLASSIC).unwrap();
    }
    std::fs::write(
        dir.join("config.json"),
        r#"{"currentProfileId":9007199254740993}"#,
    )
    .unwrap();
    path
}

fn preview_action(grant: &Value) -> Value {
    json!({"kind":"preview","source":{"kind":"localFile","grant":grant},
           "scope":{"profiles":true,"settings":false,"applicationRules":false},"policy":"keepExisting"})
}

fn restore_action(preview: &Value) -> Value {
    json!({"kind":"restore","request":{"previewId":preview["previewId"],"scope":preview["scope"],
           "policy":preview["policy"],"applicationRuleSyncMode":"localOnly"}})
}

#[test]
fn selected_legacy_database_previews_confirms_and_replays_after_reopen() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: legacy_database(source.path()),
        selections: Default::default(),
    });
    let (app, window, service) = profile_window(home.path(), dialogs.clone());
    let file = write(&window, 880, "native", json!({"kind":"selectFile"})).unwrap();
    let action = preview_action(&file["reply"]["grant"]);
    let first = write(&window, 881, "backup", action.clone()).unwrap();
    assert_eq!(
        write(&window, 881, "backup", action.clone()).unwrap(),
        first
    );
    let preview =
        write(&window, 882, "backup", action.clone()).unwrap()["reply"]["preview"].clone();
    assert_eq!(
        preview["compatibleProfileIds"],
        json!(["9007199254740993", "9007199254740997"])
    );
    assert_eq!(preview["issues"][0]["profile_id"], "9007199254740997");
    assert_eq!(preview["issues"][0]["field"], "ageCredential");
    assert!(
        read(&window, "profiles", json!({"kind":"list"})).unwrap()["reply"]["list"]["profiles"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        write(
            &window,
            883,
            "backup",
            restore_action(&first["reply"]["preview"])
        )
        .unwrap_err()["field"],
        "previewId"
    );
    assert_eq!(
        write(&window, 881, "backup", action.clone()).unwrap_err()["field"],
        "previewId"
    );
    let restore = restore_action(&preview);
    let mut wrong = restore.clone();
    wrong["request"]["policy"] = json!("replaceExisting");
    assert!(write(&window, 884, "backup", wrong).is_err());
    std::fs::remove_file(source.path().join("config.json")).unwrap();
    let receipt = write(&window, 885, "backup", restore.clone()).unwrap();
    assert_eq!(
        write(&window, 882, "backup", action).unwrap_err()["field"],
        "previewId"
    );
    let _identity = migrated_identity(home.path());
    assert_eq!(
        receipt["reply"]["receipt"]["restoredProfileIds"],
        preview["compatibleProfileIds"]
    );
    assert_eq!(receipt["reply"]["receipt"]["issues"], preview["issues"]);
    let list = read(&window, "profiles", json!({"kind":"list"})).unwrap();
    assert_eq!(
        list["reply"]["list"]["enabledIds"],
        json!(["9007199254740993"])
    );
    assert_eq!(
        list["reply"]["list"]["profiles"][0]["id"],
        "9007199254740993"
    );
    assert_eq!(
        write(&window, 885, "backup", restore.clone()).unwrap(),
        receipt
    );
    assert!(write(&window, 886, "backup", restore.clone()).is_err());
    let revision = &receipt["reply"]["receipt"]["savedRevision"];
    let snap = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(snap["state"]["config"]["savedRevision"], *revision);
    write(
        &window,
        887,
        "profiles",
        json!({"kind":"apply","revision":revision,"expected":revision}),
    )
    .unwrap();
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window(home.path(), dialogs);
    assert_eq!(write(&window, 885, "backup", restore).unwrap(), receipt);
    let db = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    let persisted: Vec<u8> = db
        .query_row(
            "SELECT original FROM profile_cache WHERE profile_id = 9007199254740993",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(persisted, CLASSIC);
    let sqlite = std::fs::read(home.path().join("profiles.sqlite3")).unwrap();
    for sensitive in [CLASSIC_IDENTITY.trim(), "AGE-SECRET-KEY-"] {
        assert!(
            !sqlite
                .windows(sensitive.len())
                .any(|s| s == sensitive.as_bytes())
        );
        assert!(!receipt.to_string().contains(sensitive));
        assert!(!preview.to_string().contains(sensitive));
    }
    block_on(service.shutdown()).unwrap();
}

#[tokio::test]
async fn expired_legacy_preview_request_does_not_stage_the_source_again() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: legacy_database(source.path()),
        selections: Default::default(),
    });
    let service = DesktopService::open_with_dialogs(
        home.path().join("unused-core"),
        home.path().into(),
        false,
        dialogs,
    )
    .unwrap();
    let request = |kind: &str, action: Value| -> WriteRequest {
        serde_json::from_value(
            json!({"requestId":Uuid::new_v4(),"action":{"kind":kind,"action":action}}),
        )
        .unwrap()
    };
    let selected = service
        .write(request("native", json!({"kind":"selectFile"})))
        .await
        .unwrap();
    let grant = &serde_json::to_value(selected).unwrap()["reply"]["grant"];
    let preview_request = request("backup", preview_action(grant));
    let preview = service.write(preview_request.clone()).await.unwrap();
    std::fs::remove_file(source.path().join("config.json")).unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(301)).await;
    let expired = service.write(preview_request).await.err().unwrap();
    assert_eq!(expired.field.as_deref(), Some("previewId"));
    let restored = service
        .write(request(
            "backup",
            restore_action(&serde_json::to_value(preview).unwrap()["reply"]["preview"]),
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(restored.field.as_deref(), Some("previewId"));
    tokio::time::resume();
    service.shutdown().await.unwrap();
}

#[test]
fn diagnostic_transition_blocks_new_and_previously_authorized_legacy_operations() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("profile.yaml"), "mode: rule").unwrap();
    let source = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: legacy_database(source.path()),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let pick = json!({"kind":"selectFile"});
    let picked = write(&window, 940, "native", pick.clone()).unwrap();
    let preview_action = preview_action(&picked["reply"]["grant"]);
    let settings = json!({"kind":"save","expected":"1","patch":{}});
    write(&window, 946, "settings", settings.clone()).unwrap();
    let preview = write(&window, 941, "backup", preview_action.clone()).unwrap();
    assert!(
        write(
            &window,
            942,
            "runtime",
            json!({"kind":"setConnection","running":true})
        )
        .is_err()
    );
    let error = read(&window, "settings", json!({"kind":"get"})).unwrap_err();
    assert_eq!(error["field"], "diagnosticMode");
    for (id, domain, action) in [
        (946, "settings", settings.clone()),
        (947, "settings", settings),
        (940, "native", pick.clone()),
        (943, "native", pick),
        (941, "backup", preview_action.clone()),
        (944, "backup", preview_action),
        (945, "backup", restore_action(&preview["reply"]["preview"])),
    ] {
        let error = write(&window, id, domain, action).unwrap_err();
        assert_eq!(error["code"], "unsupported_config");
        assert_eq!(error["field"], "diagnosticMode");
    }
    assert!(
        read(&window, "profiles", json!({"kind":"list"})).unwrap()["reply"]["list"]["profiles"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    block_on(service.shutdown()).unwrap();
}

#[test]
fn legacy_confirmation_checks_the_destination_revision_before_saving_credentials() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: legacy_database(source.path()),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let picked = write(&window, 931, "native", json!({"kind":"selectFile"})).unwrap();
    let preview = write(
        &window,
        932,
        "backup",
        preview_action(&picked["reply"]["grant"]),
    )
    .unwrap();
    let imported = write(
        &window,
        933,
        "profiles",
        json!({"kind":"import","items":[{"kind":"text","content":"mode: rule"}]}),
    )
    .unwrap();
    let local = &imported["reply"]["results"][0]["profile"]["id"];
    let selected = write(
        &window,
        934,
        "profiles",
        json!({"kind":"setEnabled","ids":[local]}),
    )
    .unwrap();
    let error = write(
        &window,
        935,
        "backup",
        restore_action(&preview["reply"]["preview"]),
    )
    .unwrap_err();
    assert_eq!(error["field"], "previewId");
    assert_eq!(error["code"], "version_conflict");
    assert_eq!(
        read(&window, "profiles", json!({"kind":"list"})).unwrap()["reply"]["list"],
        selected["reply"]["list"]
    );
    block_on(service.shutdown()).unwrap();
}

#[test]
fn legacy_restore_rejects_replaced_grants_archives_and_unsupported_options() {
    struct Cancel;
    impl flclash_tauri::ProfileDialogs for Cancel {
        fn select_profile_file(&self) -> Option<PathBuf> {
            None
        }
        fn select_identity(&self, _: usize) -> Result<ImportIdentity, SourceAccessError> {
            unreachable!()
        }
    }
    let home = tempfile::tempdir().unwrap();
    let (_app, window, service) = profile_window(home.path(), Arc::new(Cancel));
    assert!(
        write(&window, 910, "native", json!({"kind":"selectFile"})).unwrap()["reply"]["grant"]
            .is_null()
    );
    let mut unknown = preview_action(&json!(Uuid::new_v4()));
    assert_eq!(
        write(&window, 911, "backup", unknown.clone()).unwrap_err()["field"],
        "fileGrant"
    );
    for (id, option) in [(912, "replaceExisting"), (913, "keepBoth")] {
        unknown["policy"] = json!(option);
        assert_eq!(
            write(&window, id, "backup", unknown.clone()).unwrap_err()["code"],
            "unsupported_config"
        );
    }
    unknown["policy"] = json!("keepExisting");
    unknown["scope"]["settings"] = json!(true);
    assert_eq!(
        write(&window, 914, "backup", unknown.clone()).unwrap_err()["field"],
        "fileGrant"
    );
    unknown["scope"]["settings"] = json!(false);
    unknown["source"] = json!({"kind":"cloudAccount","accountId":Uuid::new_v4()});
    let unavailable_account = write(&window, 915, "backup", unknown.clone()).unwrap_err();
    assert_eq!(unavailable_account["code"], "version_conflict");
    assert_eq!(unavailable_account["field"], "webDavAccount");
    unknown["policy"] = json!("replaceExisting");
    assert_eq!(
        write(&window, 920, "backup", unknown).unwrap_err()["code"],
        "unsupported_config"
    );
    block_on(service.shutdown()).unwrap();
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let path = legacy_database(source.path());
    let dialogs = Arc::new(TestDialogs {
        path: path.clone(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let pick = || {
        write(&window, 916, "native", json!({"kind":"selectFile"})).unwrap()["reply"]["grant"]
            .clone()
    };
    let grant = pick();
    std::fs::rename(&path, source.path().join("old.sqlite")).unwrap();
    std::fs::copy(source.path().join("old.sqlite"), &path).unwrap();
    assert_eq!(
        write(&window, 917, "backup", preview_action(&grant)).unwrap_err()["field"],
        "fileGrant"
    );
    std::fs::write(&path, b"archive").unwrap();
    let fresh = write(&window, 918, "native", json!({"kind":"selectFile"})).unwrap();
    assert_eq!(
        write(
            &window,
            919,
            "backup",
            preview_action(&fresh["reply"]["grant"])
        )
        .unwrap_err()["field"],
        "legacyDatabase"
    );
    block_on(service.shutdown()).unwrap();
}

#[test]
#[ignore = "requires the verified Core sidecar and the age fixture's loopback port"]
fn migrated_age_profile_connects_using_regular_apply() {
    let _listener = AGE_FIXTURE_LISTENER
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: legacy_database(source.path()),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let selected = write(&window, 920, "native", json!({"kind":"selectFile"})).unwrap();
    let preview = write(
        &window,
        921,
        "backup",
        preview_action(&selected["reply"]["grant"]),
    )
    .unwrap();
    let restored = write(
        &window,
        922,
        "backup",
        restore_action(&preview["reply"]["preview"]),
    )
    .unwrap();
    let _identity = migrated_identity(home.path());
    let revision = &restored["reply"]["receipt"]["savedRevision"];
    write(
        &window,
        923,
        "profiles",
        json!({"kind":"apply","revision":revision,"expected":revision}),
    )
    .unwrap();
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    let proxy = "127.0.0.1:17890".parse().unwrap();
    write(
        &window,
        924,
        "runtime",
        json!({"kind":"setConnection","running":true}),
    )
    .unwrap();
    let relayed = std::panic::catch_unwind(|| tunnel(proxy, target));
    let stopped = write(
        &window,
        925,
        "runtime",
        json!({"kind":"setConnection","running":false}),
    );
    echo.abort();
    block_on(service.shutdown()).unwrap();
    stopped.unwrap();
    drop(relayed.unwrap());
}

fn migrated_identity(home: &std::path::Path) -> TestSecret {
    let db = rusqlite::Connection::open(home.join("profiles.sqlite3")).unwrap();
    let reference: String = db
        .query_row(
            "SELECT age_credential FROM profiles WHERE id=9007199254740993",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let reference: CredentialRef = serde_json::from_str(&reference).unwrap();
    let entry = keyring::Entry::new("FlClashX.Profile", &reference.0.to_string()).unwrap();
    TestSecret { reference, entry }
}

#[test]
fn profile_selection_and_stopped_apply_replay_without_restoring_a_superseded_draft() {
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().join("unused-profile"),
        selections: Default::default(),
    });
    let (app, window, service) = profile_window(home.path(), dialogs.clone());
    let imported = write(
        &window,
        841,
        "profiles",
        json!({"kind":"import","items":[{"kind":"text","content":"mode: rule"}]}),
    )
    .unwrap();
    let profile = &imported["reply"]["results"][0]["profile"]["id"];
    let initial = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    let initial_revision = &initial["state"]["config"]["savedRevision"];
    let selection = json!({"kind":"setEnabled","ids":[profile]});
    let selected = write(&window, 842, "profiles", selection.clone()).unwrap();
    assert_eq!(selected["reply"]["list"]["enabledIds"], json!([profile]));
    let state = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    let revision = &state["state"]["config"]["savedRevision"];
    assert_ne!(revision, initial_revision);
    let stale = json!({"kind":"apply","revision":revision,"expected":initial_revision});
    assert_eq!(
        write(&window, 843, "profiles", stale).unwrap_err()["code"],
        "version_conflict"
    );
    let apply = json!({"kind":"apply","revision":revision,"expected":revision});
    let applied = write(&window, 844, "profiles", apply.clone()).unwrap();
    assert_eq!(applied["reply"]["receipt"]["effect"], "draftOnly");
    assert_eq!(applied["reply"]["receipt"]["savedRevision"], *revision);
    assert!(applied["reply"]["receipt"]["runningRevision"].is_null());

    let empty = write(
        &window,
        845,
        "profiles",
        json!({"kind":"setEnabled","ids":[]}),
    )
    .unwrap();
    let state = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    let empty_revision = &state["state"]["config"]["savedRevision"];
    assert_ne!(empty_revision, revision);
    let empty_apply = json!({"kind":"apply","revision":empty_revision,"expected":empty_revision});
    assert_eq!(
        write(&window, 846, "profiles", empty_apply).unwrap_err()["code"],
        "validation_failed"
    );

    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let reopened = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(reopened["state"]["config"]["primaryProfile"], *profile);
    assert_eq!(
        reopened["state"]["config"]["latestApply"],
        applied["reply"]["receipt"]
    );
    assert_eq!(reopened["state"]["config"]["activeSourceIds"], json!([]));
    assert_eq!(
        write(&window, 842, "profiles", selection).unwrap(),
        selected
    );
    assert_eq!(write(&window, 844, "profiles", apply).unwrap(), applied);
    assert_eq!(
        read(&window, "profiles", json!({"kind":"list"})).unwrap()["reply"]["list"],
        empty["reply"]["list"]
    );
    assert_eq!(
        reopened["state"]["config"]["savedRevision"],
        *empty_revision
    );
    assert!(reopened["state"]["config"]["runningRevision"].is_null());
    assert_eq!(reopened["state"]["phase"]["kind"], "stopped");
    block_on(service.shutdown()).unwrap();
}

#[test]
fn stopped_apply_rejects_an_invalid_enabled_draft_without_replacing_the_approved_generation() {
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().join("unused-profile"),
        selections: Default::default(),
    });
    let (app, window, service) = profile_window(home.path(), dialogs.clone());
    let imported = write(
        &window,
        851,
        "profiles",
        json!({"kind":"import","items":[{"kind":"text","content":"mode: rule"}]}),
    )
    .unwrap();
    let profile = &imported["reply"]["results"][0]["profile"];
    let id = &profile["id"];
    write(
        &window,
        852,
        "profiles",
        json!({"kind":"setEnabled","ids":[id]}),
    )
    .unwrap();
    let snapshot = || invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    let state = snapshot();
    let initial_revision = &state["state"]["config"]["savedRevision"];
    let initial_apply =
        json!({"kind":"apply","revision":initial_revision,"expected":initial_revision});
    let approved = write(&window, 853, "profiles", initial_apply.clone()).unwrap();

    let label_only = json!({
        "kind":"saveDraft","id":id,"expected":profile["draftRevision"],
        "draft":{"format":"yaml","label":"Renamed","content":"mode: rule","resources":[]}
    });
    let mut events = service.events();
    let renamed = write(&window, 854, "profiles", label_only).unwrap();
    assert_eq!(
        snapshot()["state"]["config"]["savedRevision"],
        *initial_revision
    );
    assert!(events.try_recv().is_err());

    let save = json!({
        "kind":"saveDraft","id":id,"expected":renamed["reply"]["profile"]["draftRevision"],
        "draft":{"format":"yaml","label":"Renamed","content":"proxies: [","resources":[]}
    });
    let draft = write(&window, 855, "profiles", save.clone()).unwrap();
    let state = snapshot();
    let revision = &state["state"]["config"]["savedRevision"];
    assert_ne!(revision, initial_revision);
    assert!(events.try_recv().is_ok());
    assert_eq!(write(&window, 855, "profiles", save).unwrap(), draft);
    assert!(events.try_recv().is_err());

    let apply = json!({"kind":"apply","revision":revision,"expected":revision});
    let rejected = write(&window, 856, "profiles", apply).unwrap_err();
    assert_eq!(rejected["code"], "validation_failed");
    assert_eq!(rejected["profile_id"], *id);
    assert_eq!(
        snapshot()["state"]["config"]["latestApply"],
        approved["reply"]["receipt"]
    );

    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window(home.path(), dialogs);
    assert_eq!(
        write(&window, 853, "profiles", initial_apply).unwrap(),
        approved
    );
    let reopened = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(reopened["state"]["config"]["savedRevision"], *revision);
    assert_eq!(
        reopened["state"]["config"]["latestApply"],
        approved["reply"]["receipt"]
    );
    assert!(reopened["state"]["config"]["runningRevision"].is_null());
    block_on(service.shutdown()).unwrap();
}

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn stopped_apply_starts_and_reopens_on_the_exact_approved_draft() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().join("unused-profile"),
        selections: Default::default(),
    });
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let old_addr = reservation.local_addr().unwrap();
    let second_reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let new_addr = second_reservation.local_addr().unwrap();
    let original = format!("mixed-port: {}\nrules: ['MATCH,DIRECT']\n", old_addr.port());
    let edited = format!("mixed-port: {}\nrules: ['MATCH,DIRECT']\n", new_addr.port());
    let (app, window, service) =
        profile_window_with_core(home.path(), core.clone(), dialogs.clone());
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    let imported = write(
        &window,
        891,
        "profiles",
        json!({"kind":"import","items":[{"kind":"text","content":original}]}),
    )
    .unwrap();
    let profile = &imported["reply"]["results"][0]["profile"];
    let id = &profile["id"];
    let saved_revision = || {
        invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"]["savedRevision"]
            .clone()
    };
    let save = |expected: &Value, content: &str| {
        json!({"kind":"saveDraft","id":id,"expected":expected,
            "draft":{"format":"yaml","label":"Edited","content":content,"resources":[]}})
    };
    let apply = |revision: &Value| json!({"kind":"apply","revision":revision,"expected":revision});
    let start = json!({"kind":"setConnection","running":true});
    let stop = json!({"kind":"setConnection","running":false});
    let disabled_revision = saved_revision();
    let first = write(
        &window,
        892,
        "profiles",
        save(&profile["draftRevision"], &edited),
    )
    .unwrap();
    assert_eq!(saved_revision(), disabled_revision);
    write(
        &window,
        893,
        "profiles",
        json!({"kind":"setEnabled","ids":[id]}),
    )
    .unwrap();
    let approved_revision = saved_revision();
    assert_ne!(approved_revision, disabled_revision);
    let approved = write(&window, 894, "profiles", apply(&approved_revision)).unwrap();
    assert!(approved["reply"]["receipt"]["runningRevision"].is_null());
    drop(second_reservation);
    assert!(TcpStream::connect(new_addr).is_err());
    write(&window, 895, "runtime", start.clone()).unwrap();
    assert_eq!(
        invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"]["runningRevision"],
        approved_revision
    );
    drop(tunnel(new_addr, target));
    write(&window, 896, "runtime", stop).unwrap();
    drop(reservation);
    assert!(TcpStream::connect(old_addr).is_err());

    let invalid_drafts = [
        (
            "proxy-groups: [{name: broken, type: select, proxies: [missing]}]",
            "validation_failed",
            None,
        ),
        ("mode: bogus", "validation_failed", Some("mode")),
        (
            "rules: ['RULE-SET,missing,DIRECT', 'MATCH,DIRECT']",
            "validation_failed",
            None,
        ),
        (
            "rules: ['UNKNOWN-KIND,example.invalid,DIRECT', 'MATCH,DIRECT']",
            "validation_failed",
            None,
        ),
        (
            "interface-name: flclash-missing-validation-interface",
            "unsupported_config",
            Some("interface-name"),
        ),
    ];
    let mut draft_revision = first["reply"]["profile"]["draftRevision"].clone();
    for (request, (content, code, field)) in (897..).step_by(2).zip(invalid_drafts) {
        let saved = write(&window, request, "profiles", save(&draft_revision, content)).unwrap();
        draft_revision = saved["reply"]["profile"]["draftRevision"].clone();
        let rejected =
            write(&window, request + 1, "profiles", apply(&saved_revision())).expect_err(content);
        assert_eq!(rejected["code"], code);
        if let Some(field) = field {
            assert_eq!(rejected["field"], field);
        }
    }
    write(&window, 911, "profiles", save(&draft_revision, &edited)).unwrap();
    let source = format!(
        "proxies: [{{name: plugin, type: ss, server: 127.0.0.1, port: 1, cipher: aes-128-gcm, password: fixture, plugin: shadow-tls, plugin-opts: {{certificate: '{}'}}}}]",
        home.path().join("missing.pem").display()
    );
    let imported = write(
        &window,
        907,
        "profiles",
        json!({"kind":"import","items":[{"kind":"text","content":source}]}),
    )
    .unwrap();
    let plugin_profile = &imported["reply"]["results"][0]["profile"]["id"];
    assert!(plugin_profile.is_string());
    write(
        &window,
        908,
        "profiles",
        json!({"kind":"setEnabled","ids":[id,plugin_profile]}),
    )
    .unwrap();
    let pending_revision = saved_revision();
    assert_ne!(pending_revision, approved_revision);
    let rejected = write(&window, 909, "profiles", apply(&pending_revision)).unwrap_err();
    assert_eq!(rejected["code"], "unsupported_config");
    assert_eq!(rejected["field"], "proxies.plugin");
    assert_eq!(rejected["profile_id"], *plugin_profile);
    assert_eq!(
        write(&window, 894, "profiles", apply(&approved_revision)).unwrap(),
        approved
    );
    let sqlite = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    let actual: (Vec<u8>, String) = sqlite
        .query_row(
            "SELECT original, draft_content FROM profile_applied_sources",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(actual, (original.into_bytes(), edited));
    drop(sqlite);
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));

    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let config =
        || invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"].clone();
    assert_eq!(config()["savedRevision"], pending_revision);
    assert_eq!(config()["latestApply"], approved["reply"]["receipt"]);
    assert!(config()["runningRevision"].is_null());
    write(&window, 910, "runtime", start).unwrap();
    assert_eq!(config()["runningRevision"], approved_revision);
    drop(tunnel(new_addr, target));
    assert!(TcpStream::connect(old_addr).is_err());
    assert!(!home.path().join("core/config.yaml").exists());
    block_on(service.shutdown()).unwrap();
    echo.abort();
}

#[test]
#[ignore = "requires the verified R1.2 Core sidecar and the age fixture's loopback port"]
fn imported_age_profile_uses_its_applied_order_after_reopening_the_host() {
    let _listener = AGE_FIXTURE_LISTENER
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("local.age");
    std::fs::write(&path, CLASSIC).unwrap();
    let identity = TestSecret::new(CLASSIC_IDENTITY);
    let dialogs = Arc::new(TestDialogs {
        path,
        selections: std::sync::Mutex::new(
            [(
                1,
                Some(ImportIdentity::Existing(identity.reference.clone())),
            )]
            .into(),
        ),
    });
    let reservation = TcpListener::bind("127.0.0.1:17890").unwrap();
    let proxy = reservation.local_addr().unwrap();
    let (app, window, service) =
        profile_window_with_core(home.path(), core.clone(), dialogs.clone());
    let file = write(&window, 850, "native", json!({"kind":"selectFile"})).unwrap();
    let imported = write(
        &window,
        851,
        "profiles",
        json!({"kind":"import","items":[
            {"kind":"text","content":"mode: rule"},
            {"kind":"file","grant":file["reply"]["grant"]}
        ]}),
    )
    .unwrap();
    let plain = &imported["reply"]["results"][0]["profile"]["id"];
    let age = &imported["reply"]["results"][1]["profile"]["id"];
    assert!(plain.is_string() && age.is_string(), "{imported}");
    let selected = write(
        &window,
        852,
        "profiles",
        json!({"kind":"setEnabled","ids":[age,plain]}),
    )
    .unwrap();
    assert_eq!(selected["reply"]["list"]["enabledIds"], json!([age, plain]));
    let snapshot = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    let revision = &snapshot["state"]["config"]["savedRevision"];
    let applied = write(
        &window,
        853,
        "profiles",
        json!({"kind":"apply","revision":revision,"expected":revision}),
    )
    .unwrap();
    assert!(applied["reply"]["receipt"]["runningRevision"].is_null());
    write(
        &window,
        854,
        "profiles",
        json!({"kind":"setEnabled","ids":[plain]}),
    )
    .unwrap();

    let start = json!({"kind":"setConnection","running":true});
    let stop = json!({"kind":"setConnection","running":false});
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    drop(reservation);
    let runtime_config = home.path().join("core/config.yaml");
    let mut persisted = Vec::new();
    for id in [855, 857] {
        let started = write(&window, id, "runtime", start.clone());
        persisted.push(runtime_config.exists());
        let relayed = started
            .is_ok()
            .then(|| std::panic::catch_unwind(|| tunnel(proxy, target)));
        let stopped = write(&window, id + 1, "runtime", stop.clone()).unwrap();
        assert_eq!(stopped["reply"]["receipt"]["disposition"], "applied");
        assert_eq!(
            started.unwrap()["reply"]["receipt"]["disposition"],
            "applied"
        );
        drop(relayed.unwrap().unwrap());
        persisted.push(runtime_config.exists());
    }
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));

    std::fs::remove_file(home.path().join("local.age")).unwrap();
    identity.delete_credential().unwrap();
    let (app, window, service) =
        profile_window_with_core(home.path(), core.clone(), dialogs.clone());
    persisted.push(runtime_config.exists());
    let failure = write(&window, 859, "runtime", start.clone()).unwrap_err();
    assert_eq!(failure["code"], "permission_denied");
    let failed = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(failed["state"]["phase"]["kind"], "failed");
    assert!(failed["state"]["config"]["runningRevision"].is_null());
    identity.set_password(CLASSIC_IDENTITY).unwrap();
    let started = write(&window, 860, "runtime", start.clone());
    let running = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    persisted.push(runtime_config.exists());
    let relayed = started
        .is_ok()
        .then(|| std::panic::catch_unwind(|| tunnel(proxy, target)));
    write(&window, 861, "runtime", stop).unwrap();
    let stopped = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(stopped["state"]["config"]["activeSourceIds"], json!([]));
    identity.delete_credential().unwrap();
    let replacement = write(
        &window,
        862,
        "profiles",
        json!({"kind":"import","items":[{
            "kind":"text","content":format!("mixed-port: {}\nrules: ['MATCH,DIRECT']", proxy.port())
        }]}),
    )
    .unwrap();
    let healthy = &replacement["reply"]["results"][0]["profile"]["id"];
    let selected = write(
        &window,
        863,
        "profiles",
        json!({"kind":"setEnabled","ids":[healthy]}),
    )
    .unwrap();
    assert_eq!(selected["reply"]["list"]["enabledIds"], json!([healthy]));
    let snapshot = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    let next_revision = &snapshot["state"]["config"]["savedRevision"];
    let next = write(
        &window,
        864,
        "profiles",
        json!({"kind":"apply","revision":next_revision,"expected":next_revision}),
    )
    .unwrap();
    assert_eq!(next["reply"]["receipt"]["activeSourceIds"], json!([]));
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let reopened = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(reopened["state"]["config"]["primaryProfile"], *healthy);
    assert_eq!(
        reopened["state"]["config"]["latestApply"],
        next["reply"]["receipt"]
    );
    assert_eq!(reopened["state"]["config"]["activeSourceIds"], json!([]));
    let restarted = write(&window, 865, "runtime", start);
    let relayed_replacement = restarted
        .is_ok()
        .then(|| std::panic::catch_unwind(|| tunnel(proxy, target)));
    let latest = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    persisted.push(runtime_config.exists());
    block_on(service.shutdown()).unwrap();
    persisted.push(runtime_config.exists());
    echo.abort();
    assert_eq!(
        started.unwrap()["reply"]["receipt"]["disposition"],
        "applied"
    );
    drop(relayed.unwrap().unwrap());
    assert!(
        persisted.into_iter().all(|written| !written),
        "Core wrote config.yaml"
    );
    assert_eq!(running["state"]["config"]["primaryProfile"], *age);
    assert_eq!(
        running["state"]["config"]["activeSourceIds"],
        json!([plain, age])
    );
    assert_eq!(running["state"]["config"]["runningRevision"], *revision);
    assert_ne!(running["state"]["config"]["savedRevision"], *revision);
    assert_eq!(
        restarted.unwrap()["reply"]["receipt"]["disposition"],
        "applied"
    );
    drop(relayed_replacement.unwrap().unwrap());
    assert_eq!(latest["state"]["config"]["runningRevision"], *next_revision);
    assert_eq!(
        latest["state"]["config"]["activeSourceIds"],
        json!([healthy])
    );
}

#[test]
fn profile_command_saves_draft_and_replays_after_reopening_the_host() {
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().join("unused-profile"),
        selections: Default::default(),
    });
    let (app, window, service) = profile_window(home.path(), dialogs.clone());
    let imported = write(
        &window,
        831,
        "profiles",
        json!({"kind":"import","items":[{"kind":"text","content":"mode: rule"}]}),
    )
    .unwrap();
    let profile = &imported["reply"]["results"][0]["profile"];
    let detail_query = json!({"kind":"detail","id":profile["id"]});
    let draft = json!({"format":"yaml","label":"Edited","content":"mode: direct","resources":[]});
    let save = json!({
        "kind":"saveDraft","id":profile["id"],"expected":profile["draftRevision"],"draft":draft
    });
    let receipt = write(&window, 832, "profiles", save.clone()).unwrap();
    assert_eq!(receipt["reply"]["kind"], "saveDraft");
    let saved_profile = &receipt["reply"]["profile"];
    assert_eq!(saved_profile["id"], profile["id"]);
    assert_ne!(saved_profile["draftRevision"], profile["draftRevision"]);
    let saved = read(&window, "profiles", detail_query.clone()).unwrap();
    assert_eq!(saved["reply"]["detail"]["summary"], *saved_profile);
    assert_eq!(saved["reply"]["detail"]["draft"], draft);
    let stale = write(&window, 833, "profiles", save.clone()).unwrap_err();
    assert_eq!(stale["code"], "version_conflict");
    assert_eq!(stale["field"], "expected");
    assert_eq!(
        write(&window, 832, "profiles", save.clone()).unwrap(),
        receipt
    );

    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window(home.path(), dialogs);
    assert_eq!(write(&window, 832, "profiles", save).unwrap(), receipt);
    assert_eq!(read(&window, "profiles", detail_query).unwrap(), saved);
    block_on(service.shutdown()).unwrap();
}

#[test]
fn profile_command_retries_encrypted_slots_and_refreshes_using_the_persisted_identity() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("local.age");
    std::fs::write(&path, CLASSIC).unwrap();
    let classic = TestSecret::new(CLASSIC_IDENTITY);
    let dialogs = Arc::new(TestDialogs {
        path,
        selections: std::sync::Mutex::new(
            [
                (1, Some(ImportIdentity::Existing(classic.reference.clone()))),
                (2, None),
                (2, Some(ImportIdentity::Existing(classic.reference.clone()))),
                (
                    2,
                    Some(ImportIdentity::New(zeroize::Zeroizing::new(
                        HYBRID_IDENTITY.into(),
                    ))),
                ),
            ]
            .into(),
        ),
    });
    let listener = block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let url = format!("http://{}/subscription", listener.local_addr().unwrap());
    let response_body = Arc::new(std::sync::Mutex::new(HYBRID));
    let unavailable = Arc::new(AtomicBool::new(false));
    let attempts = Arc::new(AtomicUsize::new(0));
    let server = spawn({
        let response_body = response_body.clone();
        let unavailable = unavailable.clone();
        let attempts = attempts.clone();
        async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0; 2048];
                stream.read(&mut request).await.unwrap();
                attempts.fetch_add(1, Ordering::SeqCst);
                let (status, body) = if unavailable.load(Ordering::SeqCst) {
                    ("503 Unavailable", &[][..])
                } else {
                    ("200 OK", *response_body.lock().unwrap())
                };
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(header.as_bytes()).await.unwrap();
                stream.write_all(body).await.unwrap();
            }
        }
    });
    let remote = json!({"kind":"url","url":url});
    let (app, window, service) = profile_window(home.path(), dialogs.clone());
    let selection = write(&window, 812, "native", json!({"kind":"selectFile"})).unwrap();
    let profile_action = json!({"kind":"refresh","ids":[]});
    assert_eq!(
        write(&window, 812, "profiles", profile_action.clone()).unwrap_err()["code"],
        "validation_failed"
    );
    write(&window, 820, "profiles", profile_action).unwrap();
    assert_eq!(
        write(&window, 820, "native", json!({"kind":"selectFile"})).unwrap_err()["code"],
        "validation_failed"
    );
    let grant = &selection["reply"]["grant"];
    assert!(grant.is_string());
    let import = json!({"kind":"import","items":[
        {"kind":"draft","draft":{"format":"yaml","label":"Manual","content":"mode: rule","resources":[]}},
        {"kind":"file","grant":grant},remote
    ]});
    for _ in 0..2 {
        let failed = write(&window, 813, "profiles", import.clone()).unwrap();
        assert_eq!(failed["reply"]["results"][1]["kind"], "imported");
        let error = &failed["reply"]["results"][2]["error"];
        assert_eq!(error["code"], "permission_denied");
        assert_eq!(error["field"], "ageCredential");
    }
    let receipt = write(&window, 813, "profiles", import.clone()).unwrap();
    for result in receipt["reply"]["results"].as_array().unwrap() {
        assert_eq!(result["kind"], "imported", "{result}");
    }
    let profile = &receipt["reply"]["results"][2]["profile"];
    let db = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    let (stored, ciphertext): (String, Vec<u8>) = db.query_row(
        "SELECT credential, original FROM current_profile_cache WHERE profile_id = ?1 AND content IS NULL",
        [profile["id"].as_str().unwrap()], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    let reference: CredentialRef = serde_json::from_str(&stored).unwrap();
    let _hybrid = TestSecret {
        entry: keyring::Entry::new("FlClashX.Profile", &reference.0.to_string()).unwrap(),
        reference,
    };
    assert_eq!(ciphertext, HYBRID);
    drop(db);
    let detail_query = json!({"kind":"detail","id":profile["id"]});
    let detail = read(&window, "profiles", detail_query.clone()).unwrap();
    assert_eq!(detail["reply"]["detail"]["draft"]["content"], "");
    let page = Uuid::new_v4();
    assert!(
        app.state::<ViewerReadiness>()
            .editor_navigation(None)
            .unwrap()
            .attest(page)
    );
    let write_editor = |action| {
        invoke_as_page(
            &window,
            WRITE_COMMAND,
            json!({"request": {"requestId":Uuid::new_v4(),"action":{"kind":"editor","action":action}}}),
            None,
            Some(page),
        )
    };
    let editor = write_editor(json!({
        "kind":"open","id":profile["id"],"expected":detail["reply"]["detail"]["summary"]["draftRevision"],
    })).unwrap();
    let document = &editor["reply"]["document"];
    assert_eq!(
        write_editor(json!({
            "kind":"replace","document":document,"version":0,"start":1,"end":1,"text":"[",
        }))
        .unwrap_err()["code"],
        "validation_failed"
    );
    write_editor(json!({"kind":"release","document":document})).unwrap();
    let refresh = json!({"kind":"refresh","ids":[profile["id"]]});
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window(home.path(), dialogs.clone());
    assert_eq!(write(&window, 813, "profiles", import).unwrap(), receipt);
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    let updated = write(&window, 814, "profiles", refresh.clone()).unwrap();
    assert_eq!(updated["reply"]["issues"], json!([]));
    assert_eq!(updated["reply"]["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(
        write(&window, 814, "profiles", refresh.clone()).unwrap(),
        updated
    );
    unavailable.store(true, Ordering::SeqCst);
    let unavailable_reply = write(&window, 815, "profiles", refresh.clone()).unwrap();
    assert_eq!(
        unavailable_reply["reply"]["issues"][0]["code"],
        "network_unavailable"
    );
    let latest = read(&window, "profiles", detail_query).unwrap();
    assert_eq!(
        latest["reply"]["detail"]["summary"],
        updated["reply"]["profiles"][0]
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 5);
    assert!(dialogs.selections.lock().unwrap().is_empty());
    let database = std::fs::read(home.path().join("profiles.sqlite3")).unwrap();
    for forbidden in [
        CLASSIC_IDENTITY.trim(),
        HYBRID_IDENTITY.trim(),
        "mixed-port: 17890",
    ] {
        assert!(
            !database
                .windows(forbidden.len())
                .any(|piece| piece == forbidden.as_bytes())
        );
    }
    assert!(database.windows(HYBRID.len()).any(|piece| piece == HYBRID));
    unavailable.store(false, Ordering::SeqCst);
    *response_body.lock().unwrap() = CLASSIC;
    let db = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    let stored = |id: &Value| -> (Option<String>, Option<String>, Vec<u8>) {
        db.query_row("SELECT p.age_credential, c.credential, c.original FROM profiles p JOIN current_profile_cache c ON c.profile_id = p.id WHERE p.id = ?1",
            [id.as_str().unwrap()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap()
    };
    let before = stored(&profile["id"]);
    dialogs.selections.lock().unwrap().extend([
        (0, None),
        (0, Some(ImportIdentity::Existing(classic.reference.clone()))),
    ]);
    let cancelled = write(&window, 816, "profiles", refresh.clone()).unwrap();
    assert_eq!(cancelled["reply"]["issues"][0]["field"], "ageCredential");
    assert_eq!(stored(&profile["id"]), before);
    let repaired = write(&window, 816, "profiles", refresh.clone()).unwrap();
    assert_eq!(repaired["reply"]["issues"], json!([]));
    let expected = Some(serde_json::to_string(&classic.reference).unwrap());
    assert_eq!(
        stored(&profile["id"]),
        (expected.clone(), expected, CLASSIC.to_vec())
    );
    assert_eq!(
        write(&window, 816, "profiles", refresh.clone()).unwrap(),
        repaired
    );
    classic.delete_credential().unwrap();
    let replacement = TestSecret::new(CLASSIC_IDENTITY);
    dialogs.selections.lock().unwrap().push_back((
        0,
        Some(ImportIdentity::Existing(replacement.reference.clone())),
    ));
    assert_eq!(
        write(&window, 817, "profiles", refresh).unwrap()["reply"]["issues"],
        json!([])
    );
    *response_body.lock().unwrap() = b"mode: rule";
    let plain = write(
        &window,
        818,
        "profiles",
        json!({"kind":"import","items":[{"kind":"url","url":format!("{url}/plain")}]}),
    )
    .unwrap();
    let plain_id = &plain["reply"]["results"][0]["profile"]["id"];
    assert_eq!(stored(plain_id), (None, None, b"mode: rule".to_vec()));
    *response_body.lock().unwrap() = CLASSIC;
    dialogs.selections.lock().unwrap().push_back((
        0,
        Some(ImportIdentity::Existing(replacement.reference.clone())),
    ));
    assert_eq!(
        write(
            &window,
            819,
            "profiles",
            json!({"kind":"refresh","ids":[plain_id]})
        )
        .unwrap()["reply"]["issues"],
        json!([])
    );
    let expected = Some(serde_json::to_string(&replacement.reference).unwrap());
    assert_eq!(
        stored(plain_id),
        (expected.clone(), expected, CLASSIC.to_vec())
    );
    assert!(dialogs.selections.lock().unwrap().is_empty());
    block_on(service.shutdown()).unwrap();
    server.abort();
}

fn page(window: &WebviewWindow<MockRuntime>, cursor: Value, limit: u16) -> Result<Value, Value> {
    read(
        window,
        "records",
        json!({"kind":"page", "query":{
            "feed":"active", "filters":{}, "sort":"newest", "cursor":cursor, "limit":limit,
        }}),
    )
    .map(|reply| reply["reply"]["page"].clone())
}

#[test]
#[ignore = "requires the verified Core sidecar"]
fn recent_connections_preserve_counts_and_snapshot_pagination_over_core_ipc() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reservation.local_addr().unwrap();
    let yaml = format!("mixed-port: {}\nrules: ['MATCH,DIRECT']\n", proxy.port());
    let profile = home.path().join("profile.yaml");
    std::fs::write(&profile, &yaml).unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: profile.clone(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    let connection = |request, running| {
        write(
            &window,
            request,
            "runtime",
            json!({"kind":"setConnection","running":running}),
        )
        .unwrap()
    };
    let close =
        |request, id: &Value| write(&window, request, "records", json!({"kind":"close","id":id}));
    let recent = |cursor: Value, search: &str, limit: u16| {
        read(
            &window,
            "records",
            json!({"kind":"page","query":{
                "feed":"recent","filters":{"search":search},"sort":"newest","cursor":cursor,"limit":limit,
            }}),
        )
        .map(|reply| reply["reply"]["page"].clone())
    };

    drop(reservation);
    connection(700, true);
    let runtime = || read(&window, "runtime", json!({"kind":"detail"})).unwrap();
    let reported_proxy = runtime()["detail"]["localProxy"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(reported_proxy, proxy);
    let first = tunnel(reported_proxy, target);
    let second = tunnel(proxy, target);
    let active = page(&window, Value::Null, 2).unwrap();
    let active = active["rows"].as_array().unwrap();
    assert_eq!(active.len(), 2);
    let active_cursor = page(&window, Value::Null, 1).unwrap()["cursor"].clone();
    assert!(active_cursor.is_string());
    for (index, row) in active.iter().enumerate() {
        assert_eq!(
            close(701 + index as u16, &row["id"]).unwrap()["reply"]["kind"],
            "closed"
        );
    }
    drop((first, second));

    let search = target.to_string();
    for _ in 0..5 {
        recent(Value::Null, &search, 1).unwrap();
    }
    let active_continued = page(&window, active_cursor.clone(), 1).unwrap();
    assert_eq!(active_continued["rows"][0], active[1]);
    let captured = recent(Value::Null, &search, 1).unwrap();
    assert_eq!(captured["completeness"], "complete");
    let row = &captured["rows"][0];
    assert_eq!(row["active"], false);
    assert_eq!(row["uploaded"], "4");
    assert_eq!(row["downloaded"], "4");
    assert_eq!(row["destination"], search);
    let id = &row["id"];
    let original = active.iter().find(|row| row["id"] == *id).unwrap();
    assert_eq!(row["observedAt"], original["observedAt"]);
    let detail = read(&window, "records", json!({"kind":"detail","id":id})).unwrap();
    assert_eq!(detail["reply"]["row"], *row);
    assert!(detail["reply"].get("network").is_none());
    let mut headers = tauri::http::HeaderMap::new();
    headers.insert("x-flclash-record-network", "1".parse().unwrap());
    let detail_with_network = invoke_with_headers(
        &window,
        READ_COMMAND,
        json!({"request":{"kind":"records","query":{"kind":"detail","id":id}}}),
        headers,
    )
    .unwrap();
    assert_eq!(detail_with_network["reply"]["row"], *row);
    assert_eq!(detail_with_network["reply"]["network"], "tcp");
    assert_eq!(close(703, id).unwrap_err()["code"], "validation_failed");
    let cursor = captured["cursor"].clone();
    assert!(cursor.is_string());
    assert_eq!(
        page(&window, cursor.clone(), 1).unwrap_err()["field"],
        "feed"
    );
    assert_eq!(
        recent(cursor.clone(), "another-target", 1).unwrap_err()["field"],
        "cursor"
    );

    let third = tunnel(proxy, target);
    let third_id = page(&window, Value::Null, 1).unwrap()["rows"][0]["id"].clone();
    for _ in 0..5 {
        page(&window, Value::Null, 1).unwrap();
    }
    assert_eq!(
        page(&window, active_cursor, 1).unwrap_err()["field"],
        "cursor"
    );
    close(704, &third_id).unwrap();
    drop(third);
    let continued = recent(cursor.clone(), &search, 1).unwrap();
    assert_eq!(continued["cursor"], Value::Null);
    assert_ne!(continued["rows"][0]["id"], *id);
    assert_ne!(continued["rows"][0]["id"], third_id);
    let refreshed = recent(Value::Null, &search, 3).unwrap();
    let refreshed = refreshed["rows"].as_array().unwrap();
    assert_eq!(refreshed.len(), 3);
    assert!(refreshed.iter().any(|row| row["id"] == third_id));
    assert_eq!(std::fs::read_to_string(profile).unwrap(), yaml);

    let unread = tunnel(proxy, target);
    let unread_id = page(&window, Value::Null, 1).unwrap()["rows"][0]["id"].clone();
    close(705, &unread_id).unwrap();
    drop(unread);
    let still_active = tunnel(proxy, target);

    connection(706, false);
    assert!(runtime()["detail"].get("localProxy").is_none());
    assert_eq!(page(&window, Value::Null, 10).unwrap()["rows"], json!([]));
    let stopped = recent(Value::Null, &search, 2).unwrap();
    let stopped_cursor = stopped["cursor"].clone();
    assert!(stopped_cursor.is_string());
    let remaining = recent(stopped_cursor, &search, 10).unwrap();
    let archived: Vec<_> = stopped["rows"]
        .as_array()
        .unwrap()
        .iter()
        .chain(remaining["rows"].as_array().unwrap())
        .collect();
    assert!(archived.len() >= 4);
    assert!(archived.iter().any(|row| row["id"] == unread_id));
    assert!(archived.iter().all(|row| row["active"] == false));
    let detail = read(&window, "records", json!({"kind":"detail","id":unread_id})).unwrap();
    assert_eq!(detail["reply"]["row"]["active"], false);
    assert_eq!(detail["reply"]["row"]["destination"], search);
    assert_eq!(
        recent(cursor, &search, 1).unwrap_err()["code"],
        "stale_session"
    );
    drop(still_active);

    connection(707, true);
    assert_eq!(
        recent(Value::Null, &search, 10).unwrap()["rows"]
            .as_array()
            .unwrap()
            .len(),
        archived.len()
    );
    let after_restart = tunnel(proxy, target);
    let after_restart_id = page(&window, Value::Null, 1).unwrap()["rows"][0]["id"].clone();
    close(708, &after_restart_id).unwrap();
    drop(after_restart);
    connection(709, false);
    let restarted = recent(Value::Null, &search, 10).unwrap();
    let rows = restarted["rows"].as_array().unwrap();
    assert_eq!(rows.len(), archived.len() + 1);
    assert!(rows.iter().any(|row| row["id"] == after_restart_id));
    block_on(service.shutdown()).unwrap();
    echo.abort();
}

#[test]
#[ignore = "requires the verified Core sidecar"]
fn recent_connections_respect_explicitly_disabled_notes_over_core_ipc() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reservation.local_addr().unwrap();
    let profile = home.path().join("profile.yaml");
    let yaml = format!(
        "mixed-port: {}\nconnection-notes: false\nrules: ['MATCH,DIRECT']\n",
        proxy.port()
    );
    std::fs::write(&profile, &yaml).unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: profile.clone(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    drop(reservation);
    write(
        &window,
        700,
        "runtime",
        json!({"kind":"setConnection","running":true}),
    )
    .unwrap();
    let stream = tunnel(proxy, target);
    let active = page(&window, Value::Null, 1).unwrap();
    let id = &active["rows"][0]["id"];
    assert_eq!(active["rows"][0]["destination"], target.to_string());
    write(&window, 701, "records", json!({"kind":"close","id":id})).unwrap();
    drop(stream);

    let recent = read(
        &window,
        "records",
        json!({"kind":"page","query":{
            "feed":"recent", "filters":{}, "sort":"newest", "cursor":null, "limit":10,
        }}),
    )
    .unwrap();
    let page = &recent["reply"]["page"];
    assert_eq!(page["completeness"], "complete");
    assert_eq!(page["rows"], json!([]));
    assert_eq!(std::fs::read_to_string(profile).unwrap(), yaml);
    block_on(service.shutdown()).unwrap();
    echo.abort();
}

#[test]
#[ignore = "requires the verified Core sidecar"]
fn recent_connections_retain_rejected_tcp_and_udp_dials() {
    use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
    use std::time::Instant;

    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let broken = TcpListener::bind("127.0.0.1:0").unwrap();
    let broken_addr = broken.local_addr().unwrap();
    broken.set_nonblocking(true).unwrap();
    let rejected = spawn(async move {
        let broken = tokio::net::TcpListener::from_std(broken).unwrap();
        tokio::time::timeout(WAIT, async {
            let mut commands = Vec::new();
            for _ in 0..2 {
                let (mut connection, _) = broken.accept().await.unwrap();
                let mut greeting = [0; 2];
                connection.read_exact(&mut greeting).await.unwrap();
                assert_eq!(greeting[0], 5);
                let mut methods = [0; 255];
                connection
                    .read_exact(&mut methods[..usize::from(greeting[1])])
                    .await
                    .unwrap();
                connection.write_all(&[5, 0]).await.unwrap();

                let mut request = [0; 10];
                connection.read_exact(&mut request).await.unwrap();
                assert_eq!(request[0], 5);
                assert_eq!(request[3], 1, "fixture requests IPv4 addresses");
                commands.push(request[1]);
                connection
                    .write_all(&[5, 1, 0, 1, 0, 0, 0, 0, 0, 0])
                    .await
                    .unwrap();
            }
            commands
        })
        .await
        .unwrap()
    });
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let mixed = reservation.local_addr().unwrap();
    let profile = home.path().join("profile.yaml");
    std::fs::write(
        &profile,
        format!(
            "mixed-port: {}\nconnection-notes: true\nproxies: [{{name: Broken, type: socks5, server: 127.0.0.1, port: {}, udp: true}}]\nrules: ['MATCH,Broken']\n",
            mixed.port(), broken_addr.port()
        ),
    ).unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: profile,
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    drop(reservation);
    write(
        &window,
        7200,
        "runtime",
        json!({"kind":"setConnection","running":true}),
    )
    .unwrap();

    let socks_request = |command: u8, endpoint: SocketAddrV4| {
        let mut control = TcpStream::connect_timeout(&mixed, WAIT).unwrap();
        control.set_read_timeout(Some(WAIT)).unwrap();
        control.set_write_timeout(Some(WAIT)).unwrap();
        control.write_all(&[5, 1, 0]).unwrap();
        let mut greeting = [0; 2];
        control.read_exact(&mut greeting).unwrap();
        assert_eq!(greeting, [5, 0]);
        let [a, b, c, d] = endpoint.ip().octets();
        let [hi, lo] = endpoint.port().to_be_bytes();
        control
            .write_all(&[5, command, 0, 1, a, b, c, d, hi, lo])
            .unwrap();
        let mut reply = [0; 10];
        control.read_exact(&mut reply).unwrap();
        assert_eq!(&reply[..4], &[5, 0, 0, 1]);
        let ip = Ipv4Addr::new(reply[4], reply[5], reply[6], reply[7]);
        let ip = if ip.is_unspecified() {
            Ipv4Addr::LOCALHOST
        } else {
            ip
        };
        (
            control,
            SocketAddrV4::new(ip, u16::from_be_bytes([reply[8], reply[9]])),
        )
    };
    let tcp_target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 31001);
    let udp_target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 31002);
    let (tcp, _) = socks_request(1, tcp_target);
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    let SocketAddr::V4(udp_source) = udp.local_addr().unwrap() else {
        unreachable!()
    };
    let (association, relay) = socks_request(3, udp_source);
    let [hi, lo] = udp_target.port().to_be_bytes();
    udp.send_to(&[0, 0, 0, 1, 127, 0, 0, 1, hi, lo, b'x'], relay)
        .unwrap();
    let mut commands = block_on(rejected).unwrap();
    commands.sort_unstable();
    assert_eq!(commands, [1, 3]);

    for (index, (target, protocol)) in [(tcp_target, "tcp"), (udp_target, "udp")]
        .into_iter()
        .enumerate()
    {
        let destination = target.to_string();
        let deadline = Instant::now() + WAIT;
        let captured = loop {
            let page = read(&window, "records", json!({"kind":"page","query":{
                "feed":"recent","filters":{"search":destination},"sort":"newest","cursor":null,"limit":10,
            }})).unwrap();
            let rows = page["reply"]["page"]["rows"].as_array().unwrap();
            if let [row] = rows.as_slice() {
                break row.clone();
            }
            assert!(
                rows.is_empty() && Instant::now() < deadline,
                "missing or duplicate {protocol} history for {destination}: {rows:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(captured["destination"], destination);
        assert_eq!(captured["active"], false);
        assert_eq!(captured["uploaded"], "0");
        assert_eq!(captured["downloaded"], "0");
        let id = &captured["id"];
        let mut headers = tauri::http::HeaderMap::new();
        headers.insert("x-flclash-record-network", "1".parse().unwrap());
        let detail = invoke_with_headers(
            &window,
            READ_COMMAND,
            json!({"request":{"kind":"records","query":{"kind":"detail","id":id}}}),
            headers,
        )
        .unwrap();
        assert_eq!(detail["reply"]["row"], captured);
        assert_eq!(detail["reply"]["network"], protocol);
        let close = write(
            &window,
            7201 + index as u16,
            "records",
            json!({"kind":"close","id":id}),
        );
        assert_eq!(close.unwrap_err()["code"], "validation_failed");
    }
    drop((tcp, association));
    block_on(service.shutdown()).unwrap();
}

fn tunnel(proxy: SocketAddr, target: SocketAddr) -> TcpStream {
    let mut stream = TcpStream::connect_timeout(&proxy, WAIT).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    stream.set_write_timeout(Some(WAIT)).unwrap();
    write!(
        stream,
        "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n"
    )
    .unwrap();
    let mut response = Vec::new();
    while !response.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        response.push(byte[0]);
        assert!(response.len() <= 4096);
    }
    assert!(response.starts_with(b"HTTP/1.1 200"), "{response:?}");
    stream.write_all(b"test").unwrap();
    let mut echo = [0; 4];
    stream.read_exact(&mut echo).unwrap();
    assert_eq!(&echo, b"test");
    stream
}

#[test]
#[ignore = "requires the verified Core sidecar"]
fn outbound_mode_changes_new_traffic_without_replacing_the_connection() {
    use std::io::{BufRead, BufReader};
    use tokio::io::AsyncBufReadExt;

    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reservation.local_addr().unwrap();
    let upstream = block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let upstream_port = upstream.local_addr().unwrap().port();
    let global_relay = spawn(async move {
        let (stream, _) = upstream.accept().await.unwrap();
        let mut stream = tokio::io::BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("CONNECT "));
        while line != "\r\n" {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
        }
        stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await.unwrap();
        line.clear();
        stream.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("GET "));
        stream.write_all(b"HTTP/1.1 203 Non-Authoritative Information\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
    });
    let profile = home.path().join("profile.yaml");
    let yaml = format!(
        "mixed-port: {}\nmode: rule\nproxies: [{{name: Fixture, type: http, server: 127.0.0.1, port: {upstream_port}}}]\nrules: ['MATCH,REJECT']\n",
        proxy.port(),
    );
    std::fs::write(&profile, &yaml).unwrap();
    let dialogs = Arc::new(TestDialogs { path: profile.clone(), selections: Default::default() });
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    let status = || {
        let mut stream = TcpStream::connect_timeout(&proxy, WAIT).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        write!(stream, "GET http://{target}/ HTTP/1.1\r\nHost: {target}\r\nConnection: close\r\n\r\n").unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        line
    };
    let snapshot = || block_on(service.snapshot()).unwrap();
    let change = |id, mode| {
        let reply = write(&window, id, "runtime", json!({"kind":"setMode","mode":mode})).unwrap();
        assert_eq!(reply["reply"]["reply"], json!({"kind":"modeSet","mode":mode}));
        let observed = snapshot();
        assert_eq!(serde_json::to_value(observed.state.core.mode).unwrap(), mode);
        observed
    };

    drop(reservation);
    write(&window, 730, "runtime", json!({"kind":"setConnection","running":true})).unwrap();
    let before = snapshot();
    assert!(!status().starts_with("HTTP/1.1 204"));
    assert_eq!(change(731, "direct").state.config, before.state.config);
    assert!(status().starts_with("HTTP/1.1 204"));
    let mut established = tunnel(proxy, target);
    assert_eq!(change(732, "global").state.config, before.state.config);
    assert!(status().starts_with("HTTP/1.1 203"));
    block_on(global_relay).unwrap();
    assert_eq!(change(733, "rule").state.config, before.state.config);
    assert!(!status().starts_with("HTTP/1.1 204"));
    established.write_all(b"stay").unwrap();
    let mut response = [0; 4];
    established.read_exact(&mut response).unwrap();
    assert_eq!(&response, b"stay");
    drop(established);
    assert_eq!(change(734, "direct").state.config, before.state.config);
    write(&window, 735, "runtime", json!({"kind":"setConnection","running":false})).unwrap();
    write(&window, 736, "runtime", json!({"kind":"setConnection","running":true})).unwrap();
    assert_eq!(serde_json::to_value(snapshot().state.core.mode).unwrap(), "rule");
    assert!(!status().starts_with("HTTP/1.1 204"));
    assert_eq!(std::fs::read_to_string(profile).unwrap(), yaml);

    block_on(service.shutdown()).unwrap();
    echo.abort();
}

#[test]
#[ignore = "requires the verified Core sidecar"]
fn desktop_application_routes_use_the_applied_source_across_reopen() {
    use std::io::{BufRead, BufReader};

    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reservation.local_addr().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().join("unused-profile"),
        selections: Default::default(),
    });
    let (app, window, service) =
        profile_window_with_core(home.path(), core.clone(), dialogs.clone());
    let daily = format!(
        "mixed-port: {}\nmode: rule\nfind-process-mode: off\nproxy-groups: [{{name: Communications, type: select, proxies: [REJECT]}}]\nrules: ['MATCH,REJECT']",
        proxy.port()
    );
    let work = "proxy-groups: [{name: Communications, type: select, proxies: [DIRECT]}]";
    let imported = write(
        &window,
        880,
        "profiles",
        json!({"kind":"import","items":[
            {"kind":"text","content":daily},{"kind":"text","content":work},
        ]}),
    )
    .unwrap();
    let daily = &imported["reply"]["results"][0]["profile"]["id"];
    let work = &imported["reply"]["results"][1]["profile"]["id"];
    assert!(daily.is_string() && work.is_string(), "{imported}");
    write(&window, 881, "profiles", json!({"kind":"setEnabled","ids":[daily,work]})).unwrap();
    let groups = read(&window, "settings", json!({"kind":"applicationGroups"})).unwrap();
    assert_eq!(groups["groups"], json!([
        {"sourceId":daily,"name":"Communications"},{"sourceId":work,"name":"Communications"},
    ]));
    let process = std::env::current_exe().unwrap();
    let application = json!({"kind":"desktopProgram","applicationId":process.file_name().unwrap().to_string_lossy()});
    let rules = |route| json!({"defaultRoute":{"kind":"profile"},"rules":[{"application":application,"route":route}]});
    let named_source = rules(json!({
        "kind":"group","fallback":"reject","target":{"kind":"manual","candidate":{
            "group":{"sourceId":work,"name":"Communications"},"nodeNameFilter":null
        }}
    }));
    let saved = |window: &_, id, rules| {
        let settings = read(window, "settings", json!({"kind":"get"})).unwrap();
        let saved = write(window, id, "settings", json!({
            "kind":"save","expected":settings["settings"]["revision"],"patch":{"applicationRules":rules},
        }))
        .unwrap();
        assert_eq!(saved["reply"]["receipt"]["effect"], "draftOnly");
    };
    saved(&window, 882, named_source);
    let configured = block_on(service.snapshot()).unwrap().state.config;
    let revision = configured.saved_revision.unwrap();
    write(&window, 883, "profiles", json!({"kind":"apply","revision":revision,"expected":revision})).unwrap();

    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    let status = || {
        let mut stream = TcpStream::connect_timeout(&proxy, WAIT).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        write!(stream, "GET http://{target}/ HTTP/1.1\r\nHost: {target}\r\nConnection: close\r\n\r\n").unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        line
    };
    drop(reservation);
    write(&window, 884, "runtime", json!({"kind":"setConnection","running":true})).unwrap();
    assert!(status().starts_with("HTTP/1.1 204"));
    let reject = rules(json!({"kind":"reject"}));
    saved(&window, 885, reject.clone());
    let pending = block_on(service.snapshot()).unwrap().state.config;
    assert_eq!(pending.running_revision, Some(revision.clone()));
    assert_ne!(pending.saved_revision, pending.running_revision);
    assert!(status().starts_with("HTTP/1.1 204"));
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));

    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    assert_eq!(
        read(&window, "settings", json!({"kind":"get"})).unwrap()["settings"]["applicationRules"],
        reject
    );
    write(&window, 886, "runtime", json!({"kind":"setConnection","running":true})).unwrap();
    assert!(status().starts_with("HTTP/1.1 204"));
    let reopened = block_on(service.snapshot()).unwrap().state.config;
    assert_eq!(reopened.running_revision.as_ref(), Some(&revision));
    write(
        &window, 887, "profiles",
        json!({"kind":"apply","revision":reopened.saved_revision,"expected":reopened.running_revision}),
    )
    .unwrap();
    assert!(!status().starts_with("HTTP/1.1 204"));
    block_on(service.shutdown()).unwrap();
    echo.abort();
}

#[test]
#[ignore = "requires the verified Core sidecar"]
fn network_overrides_change_the_live_listener_and_hosts_only_after_apply() {
    use std::io::{BufRead, BufReader};

    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let old_reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let new_reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let old_listener = old_reservation.local_addr().unwrap();
    let new_listener = new_reservation.local_addr().unwrap();
    let (dns, dns_task) = dns_records::dns_fixture();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().join("unused-profile"),
        selections: Default::default(),
    });
    let (app, window, service) =
        profile_window_with_core(home.path(), core.clone(), dialogs.clone());
    let base = format!(
        "mixed-port: {}\ndns: {{enable: true, enhanced-mode: redir-host, use-hosts: true, use-system-hosts: false, nameserver: [127.0.0.1]}}\nrules: ['MATCH,DIRECT']",
        old_listener.port()
    );
    let imported = write(&window, 921, "profiles", json!({"kind":"import","items":[
        {"kind":"text", "content":base}
    ]})).unwrap();
    let id = &imported["reply"]["results"][0]["profile"]["id"];
    write(&window, 922, "profiles", json!({"kind":"setEnabled","ids":[id]})).unwrap();
    let initial = block_on(service.snapshot()).unwrap().state.config.saved_revision.unwrap();
    write(&window, 923, "profiles", json!({"kind":"apply","revision":initial,"expected":initial})).unwrap();
    drop(old_reservation);
    write(&window, 924, "runtime", json!({"kind":"setConnection","running":true})).unwrap();

    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    let status = |proxy, authority: &str| {
        let mut stream = TcpStream::connect_timeout(&proxy, WAIT).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        write!(stream, "GET http://{authority}/ HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n").unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        line
    };
    assert!(status(old_listener, &target.to_string()).starts_with("HTTP/1.1 204"));

    let settings = read(&window, "settings", json!({"kind":"get"})).unwrap();
    let save = |id, overrides| write(&window, id, "settings", json!({
        "kind":"save", "expected":settings["settings"]["revision"],
        "patch":{"network":{"overrides":overrides}},
    }));
    let invalid = save(925, json!({"mixedPort":0})).unwrap_err();
    assert_eq!(invalid["field"], "overrides.mixedPort");
    let overrides = json!({
        "mixedPort": new_listener.port(), "ipv6": false,
        "dns": {"servers":[dns.to_string()],"hosts":[{"domain":"rewrite-network.test","addresses":["127.0.0.1"]}]}
    });
    assert_eq!(save(926, overrides.clone()).unwrap()["reply"]["receipt"]["effect"], "draftOnly");
    let saved = read(&window, "settings", json!({"kind":"get"})).unwrap();
    assert_eq!(saved["settings"]["network"]["overrides"], overrides);
    let pending = block_on(service.snapshot()).unwrap().state.config;
    assert_eq!(pending.running_revision.as_ref(), Some(&initial));
    assert_ne!(pending.saved_revision, pending.running_revision);
    drop(new_reservation);
    assert!(TcpStream::connect_timeout(&new_listener, WAIT).is_err());
    assert!(status(old_listener, &target.to_string()).starts_with("HTTP/1.1 204"));
    write(&window, 927, "profiles", json!({
        "kind":"apply","revision":pending.saved_revision,"expected":pending.running_revision,
    })).unwrap();
    assert!(TcpStream::connect_timeout(&old_listener, WAIT).is_err());
    let hostname = format!("rewrite-network.test:{}", target.port());
    let upstream_hostname = format!("dns-fixture.test:{}", target.port());
    assert!(status(new_listener, &hostname).starts_with("HTTP/1.1 204"));
    assert!(status(new_listener, &upstream_hostname).starts_with("HTTP/1.1 204"));
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));

    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    write(&window, 928, "runtime", json!({"kind":"setConnection","running":true})).unwrap();
    assert!(status(new_listener, &hostname).starts_with("HTTP/1.1 204"));
    assert!(status(new_listener, &upstream_hostname).starts_with("HTTP/1.1 204"));
    block_on(service.shutdown()).unwrap();
    echo.abort();
    dns_task.abort();
}

fn peer(probe_started: mpsc::Sender<()>) -> (SocketAddr, tauri::async_runtime::JoinHandle<()>) {
    let listener = block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let address = listener.local_addr().unwrap();
    let worker = spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let probe_started = probe_started.clone();
            tokio::spawn(async move {
                let mut bytes = [0; 4096];
                while let Ok(count) = stream.read(&mut bytes).await {
                    if count == 0 {
                        break;
                    }
                    if bytes.starts_with(b"GET /slow ") {
                        let _ = probe_started.send(());
                        tokio::time::sleep(Duration::from_secs(8)).await;
                    }
                    let reply = if bytes.starts_with(b"GET ") {
                        b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .as_slice()
                    } else {
                        &bytes[..count]
                    };
                    if stream.write_all(reply).await.is_err() || bytes.starts_with(b"GET ") {
                        break;
                    }
                }
            });
        }
    });
    (address, worker)
}

fn verify_background_reattach(service: &DesktopService, proxy: SocketAddr, target: SocketAddr) {
    let mut stream = tunnel(proxy, target);
    let (original, next) = block_on(async {
        let background = service.background();
        let server = IpcServer::listen_background(background.clone())
            .await
            .unwrap();
        let first = server.endpoint();
        let claim = AttachRequest {
            expected: background.status().window,
            client_id: Uuid::new_v4(),
        };
        let BackgroundReply::Attached { session: original } = first
            .background_exchange(&BackgroundRequest::Attach { request: claim })
            .await
            .unwrap()
        else {
            panic!("initial window must attach to the running host");
        };
        assert!(original.core_pid.is_some());

        let refused = background.detach(original.window, false);
        assert_eq!(refused.disposition, DetachDisposition::TrayUnavailable);
        assert!(refused.status.attached);
        let detached = background.detach(original.window, true);
        assert_eq!(detached.disposition, DetachDisposition::Detached);

        let reopened = server.endpoint();
        let claim = AttachRequest {
            expected: detached.status.window,
            client_id: Uuid::new_v4(),
        };
        let BackgroundReply::Attached { session: next } = reopened
            .background_exchange(&BackgroundRequest::Attach { request: claim })
            .await
            .unwrap()
        else {
            panic!("reopened window must attach");
        };
        assert_eq!(next.core_pid, original.core_pid);
        assert_eq!(next.cursor.session_id, original.cursor.session_id);
        let status = background.status();
        let old_exit = BackgroundRequest::Action {
            credential: original.credential,
            action: TrayAction {
                window: status.window,
                fence: status.fence,
                request_id: RequestId(Uuid::new_v4()),
                intent: HostIntent::Exit,
            },
        };
        assert!(matches!(
            first.background_exchange(&old_exit).await.unwrap(),
            BackgroundReply::Error { error } if error.code == ErrorCode::PermissionDenied
        ));
        (original, next)
    });
    let readiness = ViewerReadiness::default();
    readiness.opened(next.credential);
    let app = register_app_commands(
        mock_builder()
            .manage(service.background())
            .manage(readiness),
        Arc::new(service.clone()),
    )
    .build(mock_context(noop_assets()))
    .unwrap();
    let main = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let stop = json!({"request":{"requestId":Uuid::new_v4(),"action":{"kind":"runtime","action":{"kind":"setConnection","running":false}}}});
    assert_eq!(
        invoke_as(&main, WRITE_COMMAND, stop, Some(original.credential)).unwrap_err()["code"],
        "stale_session"
    );
    let snapshot = invoke_as(&main, SNAPSHOT_COMMAND, json!({}), Some(next.credential)).unwrap();
    assert_eq!(snapshot["state"]["phase"]["kind"], "running");
    assert_eq!(
        snapshot["cursor"]["sessionId"],
        serde_json::to_value(next.cursor.session_id).unwrap()
    );
    stream.write_all(b"still-running").unwrap();
    let mut echo = [0; 13];
    stream.read_exact(&mut echo).unwrap();
    assert_eq!(&echo, b"still-running");
}

#[test]
fn startup_settings_persist_without_starting_an_empty_host() {
    let home = tempfile::tempdir().unwrap();
    let executable = home.path().join("unused-core");
    let open = |safe_mode| Arc::new(
        block_on(async { DesktopService::open(executable.clone(), home.path().into(), safe_mode) }).unwrap(),
    );
    let (app, window, service) = service_window(open(false));
    let initial = read(&window, "settings", json!({"kind":"get"})).unwrap();
    assert_eq!(initial["settings"]["desktop"]["autoConnect"], false);
    assert!(initial["settings"].get("loginLaunchStatus").is_none());
    assert_eq!(
        write(&window, 7004, "settings", json!({
            "kind":"setLaunchAtLogin","enabled":true,
        })).unwrap_err()["code"],
        "unsupported_config",
    );
    assert_eq!(
        write(&window, 7004, "settings", json!({
            "kind":"setLaunchAtLogin","enabled":false,
        })).unwrap_err()["code"],
        "validation_failed",
    );
    assert!(!service.starts_hidden());
    assert!(service.admit_startup_connection().unwrap().is_none());
    write(&window, 7001, "settings", json!({
        "kind":"save","expected":initial["settings"]["revision"],"patch":{"desktop":{
            "autoConnect":true,
        }},
    })).unwrap();
    if cfg!(any(windows, target_os = "macos")) {
        let current = read(&window, "settings", json!({"kind":"get"})).unwrap();
        assert_eq!(current["settings"]["desktop"]["runInBackground"], true);
        assert_eq!(current["settings"]["desktop"]["silentStart"], false);
        write(&window, 7002, "settings", json!({
            "kind":"save","expected":current["settings"]["revision"],"patch":{"desktop":{
                "runInBackground":false,
                "silentStart":true,
            }},
        })).unwrap();
        assert!(!service.keeps_running_on_close());
        assert!(!service.starts_hidden());
    } else {
        let current = read(&window, "settings", json!({"kind":"get"})).unwrap();
        assert!(current["settings"]["desktop"].get("silentStart").is_none());
        let error = write(&window, 7002, "settings", json!({
            "kind":"save","expected":current["settings"]["revision"],
            "patch":{"desktop":{"silentStart":true}},
        })).unwrap_err();
        assert_eq!(error["code"], "unsupported_config");
    }
    assert!(service.admit_startup_connection().unwrap().is_none());
    block_on(service.shutdown()).unwrap();
    drop((window, app, service));

    let (app, window, service) = service_window(open(false));
    let saved = read(&window, "settings", json!({"kind":"get"})).unwrap();
    assert_eq!(saved["settings"]["desktop"]["autoConnect"], true);
    if cfg!(any(windows, target_os = "macos")) {
        assert_eq!(saved["settings"]["desktop"]["runInBackground"], false);
        assert_eq!(saved["settings"]["desktop"]["silentStart"], true);
        assert!(!service.keeps_running_on_close());
        assert!(service.starts_hidden());
    }
    assert!(service.admit_startup_connection().unwrap().is_none());
    block_on(service.shutdown()).unwrap();
    drop((window, app, service));

    let safe = open(true);
    assert!(!safe.starts_hidden());
    assert!(safe.admit_startup_connection().unwrap().is_none());
    block_on(safe.shutdown()).unwrap();
}

#[test]
#[ignore = "requires the verified R1.2 Core sidecar"]
fn startup_settings_connect_local_proxy_once_after_reopening() {
    let executable = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = listener.local_addr().unwrap();
    std::fs::write(home.path().join("profile.yaml"), format!(
        "mixed-port: {}\ndns: {{enable: false}}\nrules: ['MATCH,DIRECT']\n", proxy.port(),
    )).unwrap();
    let open = |safe_mode| Arc::new(
        block_on(async { DesktopService::open(executable.clone(), home.path().into(), safe_mode) }).unwrap(),
    );
    let (app, window, service) = service_window(open(false));
    assert!(service.admit_startup_connection().unwrap().is_none());
    let settings = read(&window, "settings", json!({"kind":"get"})).unwrap();
    write(&window, 7003, "settings", json!({
        "kind":"save","expected":settings["settings"]["revision"],"patch":{"desktop":{"autoConnect":true}},
    })).unwrap();
    block_on(service.shutdown()).unwrap();
    drop((window, app, service));

    let safe = open(true);
    assert!(safe.admit_startup_connection().unwrap().is_none());
    block_on(safe.shutdown()).unwrap();
    drop(safe);
    drop(listener);

    let (app, window, service) = service_window(open(false));
    let ticket = service.admit_startup_connection().unwrap().expect("enabled on startup");
    assert!(service.admit_startup_connection().unwrap().is_none());
    block_on(ticket).unwrap();
    let state = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(state["state"]["phase"]["kind"], "running");
    assert_eq!(state["state"]["takeover"]["localListener"], "on");
    assert_eq!(state["state"]["takeover"]["systemProxy"], "off");
    let (probe, _) = mpsc::channel();
    let (target, _) = peer(probe);
    let mut stream = tunnel(proxy, target);
    stream.write_all(b"startup").unwrap();
    let mut result = [0; 7];
    stream.read_exact(&mut result).unwrap();
    assert_eq!(&result, b"startup");
    block_on(service.shutdown()).unwrap();
    drop((window, app, service));
}

#[test]
#[ignore = "requires the verified R1.2 Core sidecar"]
fn invalid_startup_profile_can_be_replaced_without_reopening_the_app() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("profile.yaml"),
        "proxy-groups: [{name: exit, type: select, proxies: [missing]}]\n",
    )
    .unwrap();
    let service = Arc::new(
        block_on(async { DesktopService::open(core, home.path().into(), false) }).unwrap(),
    );
    let (_app, window, service) = service_window(service);
    let snapshot = || invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    let start = json!({"kind":"setConnection","running":true});
    let error = write(&window, 7250, "runtime", start.clone()).unwrap_err();
    assert_eq!(error["code"], "validation_failed", "{error}");
    assert_eq!(error["field"], "proxy-groups", "{error}");
    assert_eq!(error["profile_id"], "1", "{error}");
    assert_eq!(snapshot()["state"]["phase"]["error"], error);

    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reserved.local_addr().unwrap();
    let content = format!("mixed-port: {}\nrules: ['MATCH,DIRECT']\n", proxy.port());
    let imported = write(
        &window,
        7251,
        "profiles",
        json!({"kind":"import","items":[{"kind":"text","content":content}]}),
    )
    .unwrap();
    let id = &imported["reply"]["results"][0]["profile"]["id"];
    assert!(id.is_string(), "{imported}");
    write(&window, 7252, "profiles", json!({"kind":"setEnabled","ids":[id]})).unwrap();
    let revision = snapshot()["state"]["config"]["savedRevision"].clone();
    write(
        &window,
        7253,
        "profiles",
        json!({"kind":"apply","expected":revision,"revision":revision}),
    )
    .unwrap();
    drop(reserved);
    write(&window, 7254, "runtime", start).unwrap();
    assert_eq!(snapshot()["state"]["phase"]["kind"], "running");
    assert_eq!(snapshot()["state"]["config"]["runningRevision"], revision);
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    drop(tunnel(proxy, target));
    echo.abort();
    block_on(service.shutdown()).unwrap();
}

#[test]
#[ignore = "requires the verified R1.2 Core sidecar"]
fn occupied_proxy_port_retries_with_a_temporary_listener() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let original = occupied.local_addr().unwrap();
    std::fs::write(home.path().join("profile.yaml"), format!(
        "mixed-port: {}\ndns: {{enable: false}}\nrules: ['MATCH,DIRECT']\n", original.port(),
    )).unwrap();
    let service = Arc::new(
        block_on(async { DesktopService::open(core, home.path().into(), false) }).unwrap(),
    );
    let (_app, window, service) = service_window(service);
    let settings = || read(&window, "settings", json!({"kind":"get"})).unwrap();
    let initial_settings = settings();
    let start = json!({"kind":"setConnection","running":true});
    let error = write(&window, 7200, "runtime", start.clone()).unwrap_err();
    assert_eq!(error["code"], "port_in_use");
    assert_eq!(error["port_conflict"]["port"], original.port());
    let suggestion = |error: &Value| {
        u16::try_from(error["port_conflict"]["suggestedPort"].as_u64().unwrap()).unwrap()
    };
    let retry = |id, port| write(&window, id, "runtime", json!({
        "kind":"retryWithPort","port":port,"systemProxy":false,
    }));
    let first = suggestion(&error);
    assert_eq!(retry(7201, original.port()).unwrap_err()["code"], "version_conflict");
    let new_occupant = TcpListener::bind((original.ip(), first)).unwrap();
    let retry_error = retry(7202, first).unwrap_err();
    assert_eq!(retry_error["code"], "port_in_use");
    assert_eq!(retry_error["port_conflict"]["port"], first);
    let second = suggestion(&retry_error);
    retry(7203, second).unwrap();
    let runtime = || read(&window, "runtime", json!({"kind":"detail"})).unwrap();
    let temporary = SocketAddr::new(original.ip(), second);
    assert_eq!(runtime()["detail"]["localProxy"], temporary.to_string());
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    drop(tunnel(temporary, target));
    echo.abort();
    assert_eq!(settings(), initial_settings);

    write(&window, 7204, "runtime", json!({"kind":"setConnection","running":false})).unwrap();
    assert!(TcpStream::connect(temporary).is_err());
    drop((occupied, new_occupant));
    write(&window, 7205, "runtime", start).unwrap();
    assert_eq!(runtime()["detail"]["localProxy"], original.to_string());
    block_on(service.shutdown()).unwrap();
}

#[test]
#[ignore = "requires the verified R1.2 Core sidecar"]
fn real_core_stays_owned_by_the_composed_host() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let (probe_started, slow_probes) = mpsc::channel();
    let (target, echo) = peer(probe_started);
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reservation.local_addr().unwrap();
    std::fs::write(home.path().join("profile.yaml"), format!(
        "mixed-port: {}\nconnection-notes: true\ndelay-test-timeout: 5000\ndns: {{enable: false}}\n\
         proxy-groups:\n- {{name: Exit, type: select, proxies: [DIRECT, REJECT]}}\n\
         - {{name: Probe, type: url-test, url: 'http://{target}/generate_204', interval: 0, lazy: true, proxies: [DIRECT, REJECT]}}\n\
         - {{name: Slow, type: url-test, url: 'http://{target}/slow', interval: 0, lazy: true, proxies: [DIRECT]}}\n\
         rules: ['MATCH,Exit']\n", proxy.port(),
    )).unwrap();
    let service =
        block_on(async { DesktopService::open(core, home.path().into(), false) }).unwrap();
    let app = register_app_commands(mock_builder(), Arc::new(service.clone()))
        .build(mock_context(noop_assets()))
        .unwrap();
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let (sender, events) = mpsc::channel();
    window.listen_any(RUNTIME_EVENT, move |event| {
        let event: AppEvent = serde_json::from_str(event.payload()).unwrap();
        let _ = sender.send(event);
    });
    let handle = app.handle().clone();
    let feed = service.events();
    let publisher = spawn(async move { forward_runtime_events(&handle, feed).await.unwrap() });
    let before = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(before["state"]["config"]["primaryProfile"], "1");

    let start = json!({"kind":"setConnection", "running":true});
    drop(reservation);
    let started = write(&window, 1, "runtime", start.clone()).unwrap();
    assert_eq!(started["reply"]["receipt"]["disposition"], "applied");
    assert_eq!(write(&window, 1, "runtime", start).unwrap(), started);
    let running = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(running["state"]["phase"]["kind"], "running");
    assert_eq!(running["state"]["takeover"]["localListener"], "on");
    assert_eq!(running["state"]["takeover"]["systemProxy"], "off");
    verify_background_reattach(&service, proxy, target);

    let groups = read(&window, "runtime", json!({"kind":"detail"})).unwrap();
    let group = groups["detail"]["groups"][0]["group"].clone();
    assert_eq!(group["name"], "Exit");
    let select = |id, name| {
        write(
            &window,
            id,
            "runtime",
            json!({"kind":"selectNode","node":{"group":group,"name":name}}),
        )
    };
    assert_eq!(
        select(2, "REJECT").unwrap()["reply"]["reply"]["node"]["name"],
        "REJECT"
    );
    assert_eq!(
        select(3, "DIRECT").unwrap()["reply"]["reply"]["node"]["name"],
        "DIRECT"
    );
    let reply = write(
        &window,
        4,
        "runtime",
        json!({"kind":"testDelay",
        "target":{"kind":"node","node":{"group":{"sourceId":"1","name":"Probe"},"name":"DIRECT"}}}),
    )
    .unwrap();
    assert!(
        reply["reply"]["reply"]["samples"][0]["delayMs"]
            .as_u64()
            .unwrap()
            > 0
    );
    let group_delay = write(
        &window,
        9,
        "runtime",
        json!({"kind":"testDelay",
        "target":{"kind":"group","group":{"sourceId":"1","name":"Probe"}}}),
    )
    .unwrap();
    assert_eq!(
        group_delay["reply"]["reply"]["samples"][0]["node"]["name"],
        "DIRECT"
    );
    let slow = json!({"kind":"testDelay", "target":{"kind":"node","node":{
        "group":{"sourceId":"1","name":"Slow"}, "name":"DIRECT",
    }}});
    assert_eq!(
        write(&window, 10, "runtime", slow.clone()).unwrap_err()["code"],
        "network_unavailable"
    );
    slow_probes.recv_timeout(WAIT).unwrap();
    let after_timeout = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(after_timeout["state"]["phase"]["kind"], "running");
    assert_eq!(
        after_timeout["state"]["core"]["nodeCount"],
        running["state"]["core"]["nodeCount"]
    );

    let mut first = tunnel(proxy, target);
    let mut second = tunnel(proxy, target);
    let initial = page(&window, Value::Null, 1).unwrap();
    assert_eq!(initial["completeness"], "complete");
    let row = &initial["rows"][0];
    assert_eq!(row["destination"], target.to_string());
    assert_eq!(row["uploaded"], "4");
    assert_eq!(row["downloaded"], "4");
    assert_eq!(row["active"], true);
    assert_eq!(row["chains"][0]["name"], "DIRECT");
    assert!(!row["rule"].as_str().unwrap_or_default().is_empty());
    let id = row["id"].clone();
    let detail = read(&window, "records", json!({"kind":"detail","id":id})).unwrap();
    assert_eq!(&detail["reply"]["row"], row);
    assert_eq!(
        write(&window, 5, "records", json!({"kind":"close","id":id})).unwrap()["reply"]["kind"],
        "closed"
    );
    assert_eq!(
        write(&window, 6, "records", json!({"kind":"close","id":id})).unwrap_err()["code"],
        "validation_failed"
    );
    let closed = read(&window, "records", json!({"kind":"detail","id":id})).unwrap();
    assert_eq!(closed["reply"]["row"]["active"], false);
    assert_eq!(closed["reply"]["row"]["chains"], row["chains"]);
    assert_eq!(closed["reply"]["row"]["rule"], row["rule"]);
    let recent = read(
        &window,
        "records",
        json!({"kind":"page","query":{
            "feed":"recent","filters":{"outbound":"DIRECT","network":"tcp"},
            "sort":"newest","cursor":null,"limit":40,
        }}),
    )
    .unwrap();
    assert!(
        recent["reply"]["page"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|candidate| candidate["id"] == id)
    );
    let continuation = page(&window, initial["cursor"].clone(), 1).unwrap();
    assert_ne!(continuation["rows"][0]["id"], id);
    assert_eq!(continuation["cursor"], Value::Null);
    assert_eq!(
        write(&window, 7, "records", json!({"kind":"closeAll"})).unwrap()["reply"]["kind"],
        "closedAll"
    );
    for stream in [&mut first, &mut second] {
        let mut byte = [0];
        let error = stream.read_exact(&mut byte).unwrap_err();
        assert!(matches!(
            error.kind(),
            ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset
        ));
    }
    assert_eq!(
        write(&window, 8, "records", json!({"kind":"clearDns"})).unwrap()["reply"]["kind"],
        "dnsCleared"
    );

    let mut cursor = before["cursor"]["sequence"].clone();
    let end = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    while cursor != end["cursor"]["sequence"] {
        let next = serde_json::to_value(events.recv_timeout(WAIT).unwrap()).unwrap();
        assert_eq!(next["cursor"]["sessionId"], before["cursor"]["sessionId"]);
        assert_eq!(next["previousSequence"], cursor);
        cursor = next["cursor"]["sequence"].clone();
    }
    let probe_window = window.clone();
    let pending_probe = std::thread::spawn(move || write(&probe_window, 11, "runtime", slow));
    slow_probes.recv_timeout(WAIT).unwrap();
    let stopped = write(
        &window,
        12,
        "runtime",
        json!({"kind":"setConnection","running":false}),
    )
    .unwrap();
    assert_eq!(stopped["reply"]["receipt"]["disposition"], "applied");
    assert_eq!(
        pending_probe.join().unwrap().unwrap_err()["code"],
        "stale_session"
    );
    block_on(service.shutdown()).unwrap();
    assert_eq!(
        page(&window, initial["cursor"].clone(), 1).unwrap_err()["code"],
        "stale_session"
    );
    assert!(TcpStream::connect_timeout(&proxy, WAIT).is_err());
    publisher.abort();
    echo.abort();
}
