use flclash_contracts::runtime::{AppEvent, RUNTIME_EVENT};
use tauri::{AppHandle, Emitter, EventTarget, Runtime};
use tokio::sync::broadcast::{Receiver, error::RecvError};

/// Forward the composed host's event stream with its original sequence numbers.
pub async fn forward_runtime_events<R: Runtime>(
    app: &AppHandle<R>,
    events: Receiver<AppEvent>,
) -> tauri::Result<()> {
    let target = EventTarget::webview_window("main");
    consume_runtime_events(events, |event, _| {
        std::future::ready(app.emit_to(target.clone(), RUNTIME_EVENT, event))
    })
    .await
}

pub async fn consume_runtime_events<F: Future<Output = tauri::Result<()>>>(
    mut events: Receiver<AppEvent>,
    mut publish: impl FnMut(AppEvent, bool) -> F,
) -> tauri::Result<()> {
    let mut lagged = false;
    loop {
        match events.recv().await {
            Ok(event) => publish(event, std::mem::take(&mut lagged)).await?,
            Err(RecvError::Lagged(_)) => lagged = true,
            Err(RecvError::Closed) => return Ok(()),
        }
    }
}
