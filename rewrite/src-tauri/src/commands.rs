use std::sync::Arc;

use async_trait::async_trait;
use flclash_contracts::{
    model::{AppError, ErrorCode},
    runtime::AppSnapshot,
    wire::{
        NativeAction, NativeReply, ProfileQuery, ReadReply, ReadRequest, RecordQuery, WriteAction, WriteReply,
        WriteRequest,
    },
};
use flclash_desktop_host::{AttachmentCredential, BackgroundHost};
use serde::Deserialize;
use tauri::{
    AppHandle, Builder, Manager, Runtime, State, WebviewWindowBuilder,
    ipc::{CommandArg, CommandItem, InvokeError, Request},
    webview::PageLoadEvent,
};
use uuid::Uuid;

use crate::editor::{EditorDocuments, EditorNavigation, EditorWindow};

/// The composed host owns write idempotency for repeated request IDs.
#[async_trait]
pub trait AppCommandService: Send + Sync + 'static {
    async fn snapshot(&self) -> Result<AppSnapshot, AppError>;
    async fn read(&self, request: ReadRequest) -> Result<ReadReply, AppError>;
    async fn write(&self, request: WriteRequest) -> Result<WriteReply, AppError>;

    async fn read_record_detail_with_network(&self, id: String) -> Result<ReadReply, AppError> {
        self.read(ReadRequest::Records {
            query: RecordQuery::Detail { id },
        })
        .await
    }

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

#[derive(Clone, Copy, Eq, PartialEq)]
enum WindowReadiness {
    Closed,
    Opening(AttachmentCredential),
    Open(AttachmentCredential),
}

#[derive(Clone)]
pub struct ViewerReadiness {
    state: tokio::sync::watch::Sender<WindowReadiness>,
    documents: EditorDocuments,
}

impl Default for ViewerReadiness {
    fn default() -> Self {
        Self {
            state: tokio::sync::watch::channel(WindowReadiness::Closed).0,
            documents: EditorDocuments::default(),
        }
    }
}

impl ViewerReadiness {
    pub fn opening(&self, credential: AttachmentCredential) {
        self.documents.open(Some(credential));
        self.state
            .send_replace(WindowReadiness::Opening(credential));
    }

    pub fn opened(&self, credential: AttachmentCredential) {
        self.state.send_replace(WindowReadiness::Open(credential));
    }

    pub fn opened_local(&self) {
        self.documents.open(None);
    }

    pub fn clear(&self) {
        self.documents.close();
        self.state.send_replace(WindowReadiness::Closed);
    }

    pub fn editor_navigation_started(&self, viewer: Option<AttachmentCredential>) {
        self.documents.navigation_started(viewer);
    }

    pub fn editor_navigation(
        &self,
        viewer: Option<AttachmentCredential>,
    ) -> Option<EditorNavigation> {
        self.documents.navigation(viewer)
    }

    async fn ready(&self, credential: AttachmentCredential, wait: bool) -> bool {
        let open = WindowReadiness::Open(credential);
        if !wait {
            return *self.state.borrow() == open;
        }
        let mut state = self.state.subscribe();
        state
            .wait_for(|value| *value != WindowReadiness::Opening(credential))
            .await
            .is_ok_and(|value| *value == open)
    }
}

pub fn with_editor_pages<R: Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'_, R, M>,
    readiness: ViewerReadiness,
    viewer: Option<AttachmentCredential>,
) -> WebviewWindowBuilder<'_, R, M> {
    builder
        .initialization_script(
            "Object.defineProperty(window, '__FLCLASH_EDITOR_PAGE__', {value: crypto.randomUUID()});",
        )
        .on_page_load(move |window, load| {
            if load.event() == PageLoadEvent::Started {
                readiness.editor_navigation_started(viewer);
                return;
            }
            let dev = window.app_handle().config().build.dev_url.clone();
            if !editor_origin(load.url(), dev.as_ref()) {
                return;
            }
            let Some(navigation) = readiness.editor_navigation(viewer) else {
                return;
            };
            let webview = window.clone();
            let _ = window.eval_with_callback(
                "[location.href, window.__FLCLASH_EDITOR_PAGE__]",
                move |value| {
                    let Ok((url, page)) = serde_json::from_str::<(String, Uuid)>(&value) else {
                        return;
                    };
                    if url::Url::parse(&url).is_ok_and(|url| editor_origin(&url, dev.as_ref()))
                        && navigation.attest(page)
                    {
                        let _ = webview.eval(format!(
                            "if (window.__FLCLASH_EDITOR_PAGE__ === '{page}') {{\
                             window.__FLCLASH_EDITOR_READY__ = true;\
                             window.dispatchEvent(new Event('flclash:editor-ready')); }}"
                        ));
                    }
                },
            );
        })
}

fn editor_origin(url: &url::Url, dev: Option<&url::Url>) -> bool {
    (url.port().is_none()
        && matches!(
            (url.scheme(), url.host_str()),
            ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
        ))
        || (!cfg!(feature = "custom-protocol")
            && dev.is_some_and(|dev| url.origin() == dev.origin()))
}

struct Viewer(
    Option<(BackgroundHost, AttachmentCredential, ViewerReadiness)>,
    Option<Uuid>,
);

impl Viewer {
    fn editor<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        credential: Option<AttachmentCredential>,
    ) -> Result<EditorWindow, AppError> {
        let page = self
            .1
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
        app.try_state::<ViewerReadiness>()
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?
            .documents
            .window(credential, page)
    }

    async fn authorize(&self, wait: bool) -> Result<Option<AttachmentCredential>, AppError> {
        let Some((host, credential, readiness)) = &self.0 else {
            return Ok(None);
        };
        if readiness.ready(*credential, wait).await && host.authorizes_viewer(*credential) {
            Ok(Some(*credential))
        } else {
            Err(AppError::new(ErrorCode::StaleSession))
        }
    }
}

impl<'de, R: Runtime> CommandArg<'de, R> for Viewer {
    fn from_command(item: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        let view = item.message.webview_ref();
        let main = view.label() == "main";
        let page = item
            .message
            .headers()
            .get("x-flclash-editor-page")
            .filter(|_| main)
            .and_then(|header| header.to_str().ok())
            .and_then(|value| value.parse().ok());
        let Some(host) = view.try_state::<BackgroundHost>() else {
            return Ok(Self(None, page));
        };
        let credential = item
            .message
            .headers()
            .get("x-flclash-viewer")
            .filter(|_| main)
            .and_then(|header| header.to_str().ok())
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
        let readiness = view
            .try_state::<ViewerReadiness>()
            .ok_or_else(|| AppError::new(ErrorCode::StaleSession))?;
        Ok(Self(
            Some((host.inner().clone(), credential, readiness.inner().clone())),
            page,
        ))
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
    viewer.authorize(true).await?;
    service.snapshot().await
}

#[tauri::command]
async fn app_read<R: Runtime>(
    viewer: Viewer,
    app: AppHandle<R>,
    service: State<'_, Arc<dyn AppCommandService>>,
    request: RequestArg<ReadRequest>,
    ipc: Request<'_>,
) -> Result<ReadReply, AppError> {
    let credential = viewer.authorize(true).await?;
    if let ReadRequest::Editor { query } = request.0 {
        let reply = viewer.editor(&app, credential)?.read(query).await?;
        viewer.authorize(true).await?;
        return Ok(ReadReply::Editor { reply });
    }
    if ipc
        .headers()
        .get("x-flclash-record-network")
        .is_some_and(|value| value == "1")
        && let ReadRequest::Records {
            query: RecordQuery::Detail { id },
        } = request.0
    {
        return service.read_record_detail_with_network(id).await;
    }
    let preview = matches!(request.0, ReadRequest::Profiles { query: ProfileQuery::Preview { .. } });
    let reply = service.read(request.0).await?;
    if preview {
        viewer.authorize(true).await?;
    }
    Ok(reply)
}

#[tauri::command]
async fn app_write<R: Runtime>(
    viewer: Viewer,
    app: AppHandle<R>,
    service: State<'_, Arc<dyn AppCommandService>>,
    request: RequestArg<WriteRequest>,
) -> Result<WriteReply, AppError> {
    let credential = viewer.authorize(false).await?;
    if let WriteAction::Editor { action } = request.0.action {
        let reply = viewer
            .editor(&app, credential)?
            .write(service.inner().as_ref(), request.0.request_id, action)
            .await?;
        viewer.authorize(false).await?;
        return Ok(WriteReply::Editor { reply });
    }
    let exit = matches!(
        request.0.action,
        WriteAction::Native {
            action: NativeAction::Exit {}
        }
    );
    let reply = match credential {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DesktopService;
    use flclash_desktop_host::AttachRequest;
    use std::{future::poll_fn, pin::pin, task::Poll};
    use tauri::test::{mock_builder, mock_context, noop_assets};
    use uuid::Uuid;

    #[tokio::test]
    async fn first_snapshot_waits_for_open_and_includes_changes_while_the_window_was_building() {
        let home = tempfile::tempdir().unwrap();
        let service =
            DesktopService::open(home.path().join("unused-core"), home.path().into(), false)
                .unwrap();
        let background = service.background();
        let session = background
            .attach(AttachRequest {
                expected: background.status().window,
                client_id: Uuid::new_v4(),
            })
            .unwrap();
        let readiness = ViewerReadiness::default();
        let viewer = || {
            Viewer(
                Some((background.clone(), session.credential, readiness.clone())),
                None,
            )
        };
        let app = mock_builder()
            .manage(Arc::new(service.clone()) as Arc<dyn AppCommandService>)
            .build(mock_context(noop_assets()))
            .unwrap();
        readiness.opening(session.credential);
        assert_eq!(
            viewer().authorize(false).await.unwrap_err().code,
            ErrorCode::StaleSession
        );
        let mut initial = pin!(app_snapshot(viewer(), app.state()));
        poll_fn(|cx| {
            assert!(initial.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        let request = |action| {
            serde_json::from_value(serde_json::json!({
                "requestId": Uuid::new_v4(), "action": {"kind":"profiles","action":action}
            }))
            .unwrap()
        };
        let imported = service
            .write(request(serde_json::json!({
                "kind":"import","items":[{"kind":"text","content":"mode: rule"}]
            })))
            .await
            .unwrap();
        let profile =
            &serde_json::to_value(imported).unwrap()["reply"]["results"][0]["profile"]["id"];
        service
            .write(request(
                serde_json::json!({"kind":"setEnabled","ids":[profile]}),
            ))
            .await
            .unwrap();
        let changed = service.snapshot().await.unwrap();
        assert!(changed.cursor.sequence > session.cursor.sequence);
        readiness.opened(session.credential);
        assert_eq!(initial.await.unwrap().cursor, changed.cursor);

        readiness.opening(session.credential);
        let mut cancelled = pin!(app_snapshot(viewer(), app.state()));
        poll_fn(|cx| {
            assert!(cancelled.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        readiness.clear();
        assert_eq!(cancelled.await.unwrap_err().code, ErrorCode::StaleSession);
        service.shutdown().await.unwrap();
    }
}
