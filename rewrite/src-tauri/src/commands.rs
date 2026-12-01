use std::sync::Arc;

use async_trait::async_trait;
use flclash_contracts::{
    model::{AppError, ErrorCode},
    runtime::AppSnapshot,
    wire::{
        NativeAction, NativeReply, ReadReply, ReadRequest, WriteAction, WriteReply, WriteRequest,
    },
};
use flclash_desktop_host::{AttachmentCredential, BackgroundHost};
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

    async fn write_attached(
        &self,
        _request: WriteRequest,
        _viewer: AttachmentCredential,
    ) -> Result<WriteReply, AppError> {
        Err(AppError::new(ErrorCode::StaleSession))
    }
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
    builder.invoke_handler(tauri::generate_handler![app_snapshot, app_read, app_write])
}

struct Viewer(Option<(BackgroundHost, AttachmentCredential)>);

impl Viewer {
    fn authorize(&self) -> Result<Option<AttachmentCredential>, AppError> {
        match &self.0 {
            None => Ok(None),
            Some((host, credential)) if host.authorizes_viewer(*credential) => {
                Ok(Some(*credential))
            }
            Some(_) => Err(AppError::new(ErrorCode::StaleSession)),
        }
    }
}

impl<'de, R: Runtime> CommandArg<'de, R> for Viewer {
    fn from_command(item: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        let view = item.message.webview_ref();
        let Some(host) = view.try_state::<BackgroundHost>() else {
            return Ok(Self(None));
        };
        let credential = item
            .message
            .headers()
            .get("x-flclash-viewer")
            .filter(|_| view.label() == "main")
            .and_then(|header| header.to_str().ok())
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
        Ok(Self(Some((host.inner().clone(), credential))))
    }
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
    viewer: Viewer,
    service: State<'_, Arc<dyn AppCommandService>>,
) -> Result<AppSnapshot, AppError> {
    viewer.authorize()?;
    service.snapshot().await
}

#[tauri::command]
async fn app_read(
    viewer: Viewer,
    service: State<'_, Arc<dyn AppCommandService>>,
    request: RequestArg<ReadRequest>,
) -> Result<ReadReply, AppError> {
    viewer.authorize()?;
    service.read(request.0).await
}

#[tauri::command]
async fn app_write<R: Runtime>(
    viewer: Viewer,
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
    let reply = match viewer.authorize()? {
        Some(credential) => service.write_attached(request.0, credential).await?,
        None => service.write(request.0).await?,
    };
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
