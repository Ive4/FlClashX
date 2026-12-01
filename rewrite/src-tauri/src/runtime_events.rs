use flclash_contracts::runtime::{AppEvent, RUNTIME_EVENT};
use tauri::{AppHandle, Emitter, EventTarget, Runtime};
use tokio::sync::broadcast::{Receiver, error::RecvError};

/// Forward the composed host's event stream with its original sequence numbers.
pub async fn forward_runtime_events<R: Runtime>(
    app: &AppHandle<R>,
    mut events: Receiver<AppEvent>,
) -> tauri::Result<()> {
    let target = EventTarget::webview_window("main");
    loop {
        match events.recv().await {
            Ok(event) => app.emit_to(target.clone(), RUNTIME_EVENT, event)?,
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return Ok(()),
        }
    }
}
