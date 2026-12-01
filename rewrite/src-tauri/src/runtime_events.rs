use flclash_contracts::runtime::{AppEvent, RUNTIME_EVENT};
use tauri::{AppHandle, Emitter, EventTarget, Runtime};
use tokio::sync::broadcast::{Receiver, error::RecvError};

/// Forward the composed host's event stream with its original sequence numbers.
pub async fn forward_runtime_events<R: Runtime>(
    app: &AppHandle<R>,
    events: Receiver<AppEvent>,
) -> tauri::Result<()> {
    forward_runtime_events_observing(app, events, || {}).await
}

pub async fn forward_runtime_events_observing<R: Runtime>(
    app: &AppHandle<R>,
    mut events: Receiver<AppEvent>,
    refresh_controls: impl Fn(),
) -> tauri::Result<()> {
    let target = EventTarget::webview_window("main");
    loop {
        match events.recv().await {
            Ok(event) => {
                if matches!(
                    event.delta,
                    flclash_contracts::runtime::RuntimeDelta::Phase { .. }
                ) {
                    refresh_controls();
                }
                app.emit_to(target.clone(), RUNTIME_EVENT, event)?;
            }
            Err(RecvError::Lagged(_)) => refresh_controls(),
            Err(RecvError::Closed) => return Ok(()),
        }
    }
}
