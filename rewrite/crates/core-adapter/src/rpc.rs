use async_trait::async_trait;
use flclash_contracts::model::{AppError, ErrorCode, ProfileId};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex as SyncMutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, WriteHalf},
    sync::{Mutex, Semaphore, oneshot},
    task::JoinHandle,
    time::timeout,
};

const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug)]
pub enum RpcError {
    Transport,
    Protocol,
    Remote { code: String, details: Value },
}

impl From<RpcError> for AppError {
    fn from(error: RpcError) -> Self {
        let RpcError::Remote { code, details } = error else {
            return Self {
                retryable: true,
                ..Self::new(ErrorCode::NetworkUnavailable)
            };
        };
        let code = match code.as_str() {
            "unsupported_config" => ErrorCode::UnsupportedConfig,
            "permission_denied" => ErrorCode::PermissionDenied,
            "version_conflict" => ErrorCode::VersionConflict,
            "not_initialized" => ErrorCode::StaleSession,
            "port_in_use" => ErrorCode::PortInUse,
            "request_error" | "request_bad_response" | "config_rollback_failed" | "tun_default_route_missing"
            | "dns_bootstrap_failed" => {
                ErrorCode::NetworkUnavailable
            }
            _ => ErrorCode::ValidationFailed,
        };
        Self {
            code,
            field: details["path"].as_str().map(str::to_owned),
            profile_id: details["profileId"].as_str().map(|id| ProfileId(id.into())),
            retryable: matches!(code, ErrorCode::NetworkUnavailable | ErrorCode::PortInUse)
                || (code == ErrorCode::PermissionDenied && details["path"] == "tun"),
            port_conflict: (code == ErrorCode::PortInUse)
                .then(|| serde_json::from_value(details["portConflict"].clone()).ok())
                .flatten(),
        }
    }
}

#[async_trait]
pub trait CoreRpc: Send + Sync {
    async fn call(&self, method: &'static str, arguments: Value) -> Result<Value, RpcError>;
}

/// Uses an already connected private Core stream. The host owns process and peer validation.
pub struct FramedCoreRpc<S> {
    writer: Arc<Mutex<WriteHalf<S>>>,
    pending: Arc<PendingReplies>,
    reader: JoinHandle<()>,
    responses: PathBuf,
    deadline: Duration,
    next_id: AtomicU64,
}

type ReplyMap = HashMap<String, oneshot::Sender<Response>>;

struct PendingReplies {
    replies: SyncMutex<Option<ReplyMap>>,
    capacity: Semaphore,
}

impl PendingReplies {
    fn close(&self) {
        self.replies.lock().unwrap().take();
        self.capacity.close();
    }

    fn deliver(&self, mut response: Response) {
        let Some(id) = response.id.take() else { return };
        let reply = self
            .replies
            .lock()
            .unwrap()
            .as_mut()
            .and_then(|replies| replies.remove(&id));
        if let Some(reply) = reply {
            let _ = reply.send(response);
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> FramedCoreRpc<S> {
    pub fn new(stream: S, home: &Path, deadline: Duration) -> Self {
        let (mut reader, writer) = tokio::io::split(stream);
        let pending = Arc::new(PendingReplies {
            replies: SyncMutex::new(Some(HashMap::new())),
            capacity: Semaphore::new(32),
        });
        let incoming = pending.clone();
        let reader = tokio::spawn(async move {
            while let Ok(response) = read_response(&mut reader).await {
                incoming.deliver(response);
            }
            incoming.close();
        });
        Self {
            writer: Arc::new(Mutex::new(writer)),
            pending,
            reader,
            responses: home.join("responses"),
            deadline,
            next_id: AtomicU64::new(0),
        }
    }

    pub async fn call_with_deadline(
        &self,
        method: &'static str,
        arguments: Value,
        reply_deadline: Duration,
    ) -> Result<Value, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        let writer = self.writer.clone();
        let pending = self.pending.clone();
        let responses = self.responses.clone();
        let write_deadline = self.deadline;
        // Once admitted, settle the exchange even if the invoking view goes away.
        tokio::spawn(async move {
            let _permit = pending
                .capacity
                .acquire()
                .await
                .map_err(|_| RpcError::Transport)?;
            let payload =
                serde_json::to_vec(&json!({"id":id,"method":method,"arguments":arguments}))
                    .map_err(|_| RpcError::Protocol)?;
            if payload.len() > MAX_FRAME_BYTES {
                return Err(RpcError::Remote {
                    code: "invalid_arguments".into(),
                    details: json!({"path":"content"}),
                });
            }
            let (sender, reply) = oneshot::channel();
            {
                let mut writer = writer.lock().await;
                pending
                    .replies
                    .lock()
                    .unwrap()
                    .as_mut()
                    .ok_or(RpcError::Transport)?
                    .insert(id.clone(), sender);
                if !matches!(
                    timeout(write_deadline, write_frame(&mut *writer, &payload)).await,
                    Ok(Ok(()))
                ) {
                    pending.close();
                    return Err(RpcError::Transport);
                }
            }
            let response = match timeout(reply_deadline, reply).await {
                Ok(Ok(response)) => response,
                _ => {
                    pending.close();
                    return Err(RpcError::Transport);
                }
            };
            response.result(&id, &responses).await
        })
        .await
        .map_err(|_| RpcError::Transport)?
    }
}

impl<S> Drop for FramedCoreRpc<S> {
    fn drop(&mut self) {
        self.pending.close();
        self.reader.abort();
    }
}

#[async_trait]
impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> CoreRpc for FramedCoreRpc<S> {
    async fn call(&self, method: &'static str, arguments: Value) -> Result<Value, RpcError> {
        self.call_with_deadline(method, arguments, self.deadline)
            .await
    }
}

#[derive(Deserialize)]
struct Response {
    id: Option<String>,
    #[serde(default)]
    result: Value,
    error: Option<RemoteError>,
    file: Option<PathBuf>,
}

#[derive(Deserialize)]
struct RemoteError {
    code: String,
    details: Value,
    message: Option<String>,
}

impl From<RemoteError> for RpcError {
    fn from(error: RemoteError) -> Self {
        if error.code == "core_error"
            && error.message.as_deref().is_some_and(|message| {
                message.contains("cannot resolve '") && message.contains("' via bootstrap nameserver:")
            })
        {
            return Self::Remote {
                code: "dns_bootstrap_failed".into(),
                details: json!({"path":"dnsBootstrap"}),
            };
        }
        Self::Remote { code: error.code, details: error.details }
    }
}

impl Response {
    async fn result(self, id: &str, responses: &Path) -> Result<Value, RpcError> {
        let reply = if let Some(file) = self.file {
            let mut reply: Self = read_spill(&file, responses).await?;
            if reply.id.as_deref() != Some(id) || reply.file.take().is_some() {
                return Err(RpcError::Protocol);
            }
            reply
        } else {
            self
        };
        match reply.error {
            Some(error) => Err(error.into()),
            None => Ok(reply.result),
        }
    }
}

async fn write_frame(
    writer: &mut (impl AsyncWrite + Unpin),
    payload: &[u8],
) -> std::io::Result<()> {
    writer.write_u32_le(payload.len() as u32).await?;
    writer.write_all(payload).await?;
    writer.flush().await
}

async fn read_response(reader: &mut (impl AsyncRead + Unpin)) -> Result<Response, RpcError> {
    let length = reader
        .read_u32_le()
        .await
        .map_err(|_| RpcError::Transport)? as usize;
    if !(1..=MAX_FRAME_BYTES).contains(&length) {
        return Err(RpcError::Protocol);
    }
    let mut bytes = vec![0; length];
    reader
        .read_exact(&mut bytes)
        .await
        .map_err(|_| RpcError::Transport)?;
    serde_json::from_slice(&bytes).map_err(|_| RpcError::Protocol)
}

async fn read_spill(file: &Path, responses: &Path) -> Result<Response, RpcError> {
    if file.parent() != Some(responses) || file.extension() != Some("json".as_ref()) {
        return Err(RpcError::Protocol);
    }
    let root = tokio::fs::canonicalize(responses)
        .await
        .map_err(|_| RpcError::Transport)?;
    let path = tokio::fs::canonicalize(file)
        .await
        .map_err(|_| RpcError::Transport)?;
    if path.parent() != Some(&root) || path.file_name() != file.file_name() {
        return Err(RpcError::Protocol);
    }
    let metadata = tokio::fs::symlink_metadata(file)
        .await
        .map_err(|_| RpcError::Transport)?;
    if !metadata.is_file() || metadata.len() > MAX_FRAME_BYTES as u64 {
        return Err(RpcError::Protocol);
    }
    let mut handle = tokio::fs::File::open(&path)
        .await
        .map_err(|_| RpcError::Transport)?
        .take(MAX_FRAME_BYTES as u64 + 1);
    let mut bytes = Vec::new();
    handle
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| RpcError::Transport)?;
    drop(handle);
    let _ = tokio::fs::remove_file(path).await;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(RpcError::Protocol);
    }
    serde_json::from_slice(&bytes).map_err(|_| RpcError::Protocol)
}
