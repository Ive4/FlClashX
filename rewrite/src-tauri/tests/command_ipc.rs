use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use async_trait::async_trait;
use flclash_contracts::{
    config::ProfilePreview,
    model::AppError,
    runtime::{AppSnapshot, HostReceipt, IntentDisposition},
    wire::{
        ProfileQuery, ProfileReadReply, READ_COMMAND, ReadReply, ReadRequest, RuntimeAction,
        RuntimeWriteReply, SNAPSHOT_COMMAND, WRITE_COMMAND, WriteAction, WriteReply, WriteRequest,
    },
};
use flclash_tauri::{AppCommandService, register_app_commands};
use serde_json::{Value, json};
use tauri::{
    App, WebviewWindow, WebviewWindowBuilder,
    async_runtime::{Mutex as AsyncMutex, Receiver, channel},
    ipc::{CallbackFn, InvokeResponse},
    test::{INVOKE_KEY, MockRuntime, mock_builder, mock_context, noop_assets},
    webview::InvokeRequest,
};

const TIMEOUT: Duration = Duration::from_secs(10);
const START_ID: &str = "00000000-0000-4000-8000-000000000070";
const STOP_ID: &str = "00000000-0000-4000-8000-000000000071";

#[derive(Default)]
struct Calls {
    reads: Vec<Value>,
    writes: Vec<Value>,
}

struct PendingStart {
    entered: mpsc::Sender<()>,
    resume: AsyncMutex<Receiver<()>>,
}

struct TestHost {
    snapshot: AppSnapshot,
    failure: Option<AppError>,
    pending_start: Option<PendingStart>,
    calls: Mutex<Calls>,
}

impl TestHost {
    fn new(snapshot: &Value) -> Self {
        Self {
            snapshot: serde_json::from_value(snapshot.clone()).unwrap(),
            failure: None,
            pending_start: None,
            calls: Mutex::default(),
        }
    }
}

#[async_trait]
impl AppCommandService for TestHost {
    async fn snapshot(&self) -> Result<AppSnapshot, AppError> {
        if let Some(error) = &self.failure {
            return Err(error.clone());
        }
        Ok(self.snapshot.clone())
    }

    async fn read(&self, request: ReadRequest) -> Result<ReadReply, AppError> {
        self.calls
            .lock()
            .unwrap()
            .reads
            .push(serde_json::to_value(&request).unwrap());
        if let Some(error) = &self.failure {
            return Err(error.clone());
        }
        let ReadRequest::Profiles {
            query: ProfileQuery::Preview { id, revision },
        } = request
        else {
            panic!("expected a profile preview request");
        };
        Ok(ReadReply::Profiles {
            reply: ProfileReadReply::Preview {
                preview: ProfilePreview {
                    id,
                    revision,
                    redacted_yaml: "mode: rule".into(),
                    issues: Vec::new(),
                },
            },
        })
    }

    async fn write(&self, request: WriteRequest) -> Result<WriteReply, AppError> {
        self.calls
            .lock()
            .unwrap()
            .writes
            .push(serde_json::to_value(&request).unwrap());
        if let Some(error) = &self.failure {
            return Err(error.clone());
        }
        let WriteAction::Runtime {
            action: RuntimeAction::SetConnection { running },
        } = request.action
        else {
            panic!("expected a connection request");
        };
        if running && let Some(pending) = &self.pending_start {
            pending.entered.send(()).unwrap();
            pending.resume.lock().await.recv().await;
        }
        Ok(WriteReply::Runtime {
            reply: RuntimeWriteReply::Host {
                receipt: HostReceipt {
                    request_id: request.request_id,
                    disposition: IntentDisposition::Applied,
                },
            },
        })
    }
}

fn snapshot_fixture() -> Value {
    let scenarios: Value =
        serde_json::from_str(include_str!("../../fixtures/v1/scenarios.json")).unwrap();
    scenarios["noConfiguration"].clone()
}

fn preview_request() -> Value {
    json!({
        "kind": "profiles",
        "query": {"kind": "preview", "id": "9007199254740993", "revision": "9007199254740997"}
    })
}

fn connection_request(id: &str, running: bool) -> Value {
    json!({
        "requestId": id,
        "action": {"kind": "runtime", "action": {"kind": "setConnection", "running": running}}
    })
}

fn receipt(id: &str) -> Value {
    json!({
        "kind": "runtime",
        "reply": {"kind": "host", "receipt": {"requestId": id, "disposition": "applied"}}
    })
}

fn app_window(service: Arc<TestHost>) -> (App<MockRuntime>, WebviewWindow<MockRuntime>) {
    let app = register_app_commands(mock_builder(), service)
        .build(mock_context(noop_assets()))
        .unwrap();
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    (app, window)
}

fn dispatch(
    window: &WebviewWindow<MockRuntime>,
    command: &str,
    args: Value,
    callback: u32,
) -> mpsc::Receiver<Result<Value, Value>> {
    let (send, receive) = mpsc::channel();
    window.as_ref().clone().on_message(
        InvokeRequest {
            cmd: command.into(),
            callback: CallbackFn(callback),
            error: CallbackFn(callback + 1),
            url: if cfg!(any(windows, target_os = "android")) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: args.into(),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        },
        Box::new(move |_, _, response, _, _| {
            let result = match response {
                InvokeResponse::Ok(body) => Ok(body.deserialize().unwrap()),
                InvokeResponse::Err(error) => Err(error.0),
            };
            let _ = send.send(result);
        }),
    );
    receive
}

fn invoke(window: &WebviewWindow<MockRuntime>, command: &str, args: Value) -> Result<Value, Value> {
    dispatch(window, command, args, 0)
        .recv_timeout(TIMEOUT)
        .expect("IPC response")
}

#[test]
fn app_snapshot_resolves_to_the_v1_snapshot() {
    let snapshot = snapshot_fixture();
    let (_app, window) = app_window(Arc::new(TestHost::new(&snapshot)));
    assert_eq!(invoke(&window, SNAPSHOT_COMMAND, json!({})), Ok(snapshot));
}

#[test]
fn app_read_forwards_the_nested_request_without_rounding_ids() {
    let host = Arc::new(TestHost::new(&snapshot_fixture()));
    let (_app, window) = app_window(host.clone());
    let request = preview_request();
    assert_eq!(
        invoke(&window, READ_COMMAND, json!({"request": request})),
        Ok(json!({
            "kind": "profiles",
            "reply": {
                "kind": "preview",
                "preview": {
                    "id": "9007199254740993",
                    "revision": "9007199254740997",
                    "redactedYaml": "mode: rule",
                    "issues": []
                }
            }
        }))
    );
    assert_eq!(host.calls.lock().unwrap().reads, [request]);
}

#[test]
fn concurrent_writes_each_dispatch_once_and_keep_their_own_receipt() {
    let (entered, start_entered) = mpsc::channel();
    let (resume_start, resume) = channel(1);
    let host = Arc::new(TestHost {
        pending_start: Some(PendingStart {
            entered,
            resume: AsyncMutex::new(resume),
        }),
        ..TestHost::new(&snapshot_fixture())
    });
    let (_app, window) = app_window(host.clone());
    let start = connection_request(START_ID, true);
    let stop = connection_request(STOP_ID, false);

    let start_reply = dispatch(&window, WRITE_COMMAND, json!({"request": start}), 0);
    start_entered.recv_timeout(TIMEOUT).expect("start entered");
    let stop_reply = dispatch(&window, WRITE_COMMAND, json!({"request": stop}), 2);
    assert_eq!(
        stop_reply.recv_timeout(TIMEOUT).unwrap(),
        Ok(receipt(STOP_ID))
    );
    resume_start.try_send(()).unwrap();
    assert_eq!(
        start_reply.recv_timeout(TIMEOUT).unwrap(),
        Ok(receipt(START_ID))
    );
    assert_eq!(host.calls.lock().unwrap().writes, [start, stop]);
}

#[test]
fn service_failures_reject_with_app_error_and_a_failed_write_is_not_retried() {
    let error = json!({
        "code": "network_unavailable",
        "field": "subscription",
        "profile_id": "9007199254740995",
        "retryable": true
    });
    let host = Arc::new(TestHost {
        failure: Some(serde_json::from_value(error.clone()).unwrap()),
        ..TestHost::new(&snapshot_fixture())
    });
    let (_app, window) = app_window(host.clone());
    let read = preview_request();
    let write = connection_request(START_ID, true);
    for (command, args) in [
        (SNAPSHOT_COMMAND, json!({})),
        (READ_COMMAND, json!({"request": read})),
        (WRITE_COMMAND, json!({"request": write})),
    ] {
        assert_eq!(invoke(&window, command, args), Err(error.clone()));
    }
    let calls = host.calls.lock().unwrap();
    assert_eq!(calls.reads, [read]);
    assert_eq!(calls.writes, [write]);
}

#[test]
fn malformed_requests_reject_before_dispatching_to_the_host() {
    let host = Arc::new(TestHost::new(&snapshot_fixture()));
    let (_app, window) = app_window(host.clone());
    let mut bad_read = preview_request();
    bad_read["query"]["id"] = json!(9_007_199_254_740_993_u64);
    let mut bad_write = connection_request(START_ID, true);
    bad_write["requestId"] = json!("invalid-id");
    let error = json!({
        "code": "validation_failed", "field": null, "profile_id": null, "retryable": false
    });

    for (command, args) in [
        (READ_COMMAND, preview_request()),
        (READ_COMMAND, json!({"request": bad_read})),
        (
            WRITE_COMMAND,
            json!({"payload": connection_request(START_ID, true)}),
        ),
        (WRITE_COMMAND, json!({"request": bad_write})),
    ] {
        assert_eq!(invoke(&window, command, args), Err(error.clone()));
    }
    let calls = host.calls.lock().unwrap();
    assert!(calls.reads.is_empty());
    assert!(calls.writes.is_empty());
}
