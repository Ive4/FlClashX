use std::sync::{Arc, Mutex};

use flclash_contracts::{
    model::{Sequence, SessionId},
    runtime::{AppEvent, BRIDGE_VERSION, EventCursor, RUNTIME_EVENT, RuntimeDelta, RuntimePhase},
};
use flclash_tauri::forward_runtime_events;
use serde_json::Value;
use tauri::{
    App, Listener, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    test::{MockRuntime, mock_builder, mock_context, noop_assets},
};
use tokio::sync::broadcast;

fn window(app: &App<MockRuntime>, label: &str) -> WebviewWindow<MockRuntime> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .build()
        .unwrap()
}

fn observe(window: &WebviewWindow<MockRuntime>) -> Arc<Mutex<Vec<Value>>> {
    let payloads = Arc::new(Mutex::new(Vec::new()));
    let received = Arc::clone(&payloads);
    window.listen(RUNTIME_EVENT, move |event| {
        received
            .lock()
            .unwrap()
            .push(serde_json::from_str(event.payload()).unwrap());
    });
    payloads
}

fn frame(sequence: u64, phase: RuntimePhase) -> AppEvent {
    AppEvent {
        version: BRIDGE_VERSION,
        cursor: EventCursor {
            session_id: SessionId("00000000-0000-4000-8000-000000000005".parse().unwrap()),
            sequence: Sequence(sequence.to_string()),
        },
        previous_sequence: Sequence((sequence - 1).to_string()),
        delta: RuntimeDelta::Phase { phase },
    }
}

#[test]
fn forwards_the_original_stream_to_main_in_order() {
    let app = mock_builder().build(mock_context(noop_assets())).unwrap();
    let main = window(&app, "main");
    let auxiliary = window(&app, "auxiliary");
    let observed = observe(&main);
    let other = observe(&auxiliary);
    let (sender, events) = broadcast::channel(4);
    let frames = [
        frame(1, RuntimePhase::Starting {}),
        frame(2, RuntimePhase::Running {}),
    ];
    for event in &frames {
        sender.send(event.clone()).unwrap();
    }
    drop(sender);

    tauri::async_runtime::block_on(forward_runtime_events(app.handle(), events)).unwrap();

    assert_eq!(
        *observed.lock().unwrap(),
        frames.map(|event| serde_json::to_value(event).unwrap()),
    );
    assert!(other.lock().unwrap().is_empty());
}

#[test]
fn retains_the_host_cursor_when_resuming_after_lag() {
    let app = mock_builder().build(mock_context(noop_assets())).unwrap();
    let main = window(&app, "main");
    let observed = observe(&main);
    let (sender, events) = broadcast::channel(2);
    for sequence in 1..=5 {
        sender
            .send(frame(sequence, RuntimePhase::Stopped {}))
            .unwrap();
    }
    drop(sender);

    tauri::async_runtime::block_on(forward_runtime_events(app.handle(), events)).unwrap();

    let observed = observed.lock().unwrap();
    assert_eq!(observed.len(), 2);
    assert_eq!(observed[0]["previousSequence"], "3");
    assert_eq!(observed[0]["cursor"]["sequence"], "4");
    assert_eq!(observed[1]["previousSequence"], "4");
    assert_eq!(observed[1]["cursor"]["sequence"], "5");
}
