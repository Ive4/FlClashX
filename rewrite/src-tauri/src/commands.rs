use std::sync::Arc;

use async_trait::async_trait;
use flclash_contracts::{
    model::{AppError, ErrorCode},
    runtime::AppSnapshot,
    wire::{
        NativeAction, NativeReply, ReadReply, ReadRequest, WriteAction, WriteReply, WriteRequest,
    },
};
use serde::Deserialize;
use tauri::{
    AppHandle, Builder, Manager, Runtime, State,
    ipc::{CommandArg, CommandItem, InvokeError},
};

/// The composed host owns write idempotency for repeated request IDs.
#[async_trait]
pub trait AppCommandService: Send + Sync + 'static {
    async fn snapshot(&self) -> Result<AppSnapshot, AppError>;
    async fn read(&self, request: ReadRequest) -> Result<ReadReply, AppError>;
    async fn write(&self, request: WriteRequest) -> Result<WriteReply, AppError>;
}

/// Wire the host's ordered `AppEvent`s to `main` in `Builder::setup` using
/// [`RUNTIME_EVENT`](flclash_contracts::runtime::RUNTIME_EVENT).
pub fn register_app_commands<R: Runtime>(
    builder: Builder<R>,
    service: Arc<dyn AppCommandService>,
) -> Builder<R> {
    app_command_handlers(builder.manage(service))
}

pub fn app_command_handlers<R: Runtime>(builder: Builder<R>) -> Builder<R> {
    let handle: fn(tauri::ipc::Invoke<R>) -> bool = tauri::generate_handler![app_snapshot, app_read, app_write];
    builder.invoke_handler(move |invoke| {
        let view = invoke.message.webview_ref();
        if let Some(host) = view.try_state::<flclash_desktop_host::BackgroundHost>() {
            let credential = invoke
                .message
                .headers()
                .get("x-flclash-viewer")
                .and_then(|header| header.to_str().ok())
                .and_then(|value| {
                    serde::Deserialize::deserialize(serde::de::value::StrDeserializer::<
                        serde::de::value::Error,
                    >::new(value))
                    .ok()
                });
            if view.label() != "main"
                || !credential.is_some_and(|value| host.authorizes_viewer(value))
            {
                invoke
                    .resolver
                    .reject(AppError::new(ErrorCode::StaleSession));
                return true;
            }
        }
        handle(invoke)
    })
}

struct RequestArg<T>(T);

impl<'de, R: Runtime, T: Deserialize<'de>> CommandArg<'de, R> for RequestArg<T> {
    fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        T::deserialize(command)
            .map(Self)
            .map_err(|_| AppError::new(ErrorCode::ValidationFailed).into())
    }
}

#[tauri::command]
async fn app_snapshot(
    service: State<'_, Arc<dyn AppCommandService>>,
) -> Result<AppSnapshot, AppError> {
    service.snapshot().await
}

#[tauri::command]
async fn app_read(
    service: State<'_, Arc<dyn AppCommandService>>,
    request: RequestArg<ReadRequest>,
) -> Result<ReadReply, AppError> {
    service.read(request.0).await
}

#[tauri::command]
async fn app_write<R: Runtime>(
    app: AppHandle<R>,
    service: State<'_, Arc<dyn AppCommandService>>,
    request: RequestArg<WriteRequest>,
) -> Result<WriteReply, AppError> {
    let exit = matches!(
        request.0.action,
        WriteAction::Native {
            action: NativeAction::Exit {}
        }
    );
    let reply = service.write(request.0).await?;
    if exit
        && matches!(
            reply,
            WriteReply::Native {
                reply: NativeReply::Ack { ref receipt }
            } if receipt.disposition != flclash_contracts::runtime::IntentDisposition::Superseded
        )
    {
        app.exit(0);
    }
    Ok(reply)
}
