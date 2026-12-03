use crate::{
    AttachRequest, AttachedSession, AttachmentCredential, BackgroundHost, BackgroundStatus,
    DesktopHost, HostIntent, HostReceipt, RequestFence, TrayAction,
};
use flclash_contracts::{
    model::{AppError, ErrorCode, RequestId, SessionId},
    runtime::{AppSnapshot, EventCursor},
};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::Sha256;
use std::{
    io::{self, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

pub const MAX_FRAME_BYTES: usize = 256 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;
const MAX_CLIENTS: usize = 16;
const AUTH_AND_FRAME_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(not(windows))]
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
#[cfg(windows)]
const REQUEST_TIMEOUT: Duration =
    crate::session::WINDOWS_TUN_START_TIMEOUT.saturating_add(Duration::from_secs(3));
const TOKEN_BYTES: usize = 32;
const NONCE_BYTES: usize = 32;
const PROOF_BYTES: usize = 32;
const SERVER_PROOF: &[u8] = b"flclash-desktop-ipc-v1/server";
const CLIENT_PROOF: &[u8] = b"flclash-desktop-ipc-v1/client";

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum IpcRequest {
    Snapshot,
    Request {
        session_id: SessionId,
        request_id: RequestId,
        intent: HostIntent,
    },
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum IpcReply {
    Snapshot { snapshot: Box<AppSnapshot> },
    Receipt { receipt: HostReceipt },
    Error { error: AppError },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum BackgroundRequest {
    Status,
    Attach {
        request: AttachRequest,
    },
    Action {
        action: TrayAction,
        credential: AttachmentCredential,
    },
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum BackgroundReply {
    Status { status: BackgroundStatus },
    Attached { session: AttachedSession },
    Receipt { receipt: HostReceipt },
    Error { error: AppError },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Incoming {
    Compatible(IpcRequest),
    Fenced(FenceRequest),
    Background(BackgroundRequest),
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum FenceRequest {
    RequestFence,
    Submit {
        fence: RequestFence,
        request_id: RequestId,
        intent: HostIntent,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SnapshotResponse {
    Reply(IpcReply),
    Transfer(SnapshotTransfer),
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum SnapshotTransfer {
    SnapshotChunks { cursor: EventCursor, length: u32 },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum SnapshotPayload<'a> {
    Snapshot { snapshot: &'a AppSnapshot },
}

#[derive(Clone)]
pub struct LocalEndpoint {
    address: SocketAddr,
    token: [u8; TOKEN_BYTES],
}

impl LocalEndpoint {
    pub fn from_private_handoff(address: SocketAddr, token: [u8; TOKEN_BYTES]) -> io::Result<Self> {
        if !address.ip().is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "host IPC must use loopback",
            ));
        }
        Ok(Self { address, token })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Export only through a private channel, such as an inherited handle.
    pub fn private_token(&self) -> [u8; TOKEN_BYTES] {
        self.token
    }

    pub async fn exchange(&self, request: &IpcRequest) -> io::Result<IpcReply> {
        let mut stream = self.send(request).await?;
        timeout(REQUEST_TIMEOUT + AUTH_AND_FRAME_TIMEOUT, async {
            match request {
                IpcRequest::Snapshot => read_snapshot(&mut stream).await,
                IpcRequest::Request { .. } => read_frame(&mut stream).await,
            }
        })
        .await?
    }

    pub async fn background_exchange(
        &self,
        request: &BackgroundRequest,
    ) -> io::Result<BackgroundReply> {
        let mut stream = self.send(request).await?;
        timeout(
            REQUEST_TIMEOUT + AUTH_AND_FRAME_TIMEOUT,
            read_frame(&mut stream),
        )
        .await?
    }

    pub async fn request_fence(&self) -> io::Result<RequestFence> {
        let mut stream = self.send(&FenceRequest::RequestFence).await?;
        timeout(AUTH_AND_FRAME_TIMEOUT, read_frame(&mut stream)).await?
    }

    /// For a reconnect retry, submit the same fence, request ID and intent.
    pub async fn submit(
        &self,
        fence: &RequestFence,
        request_id: RequestId,
        intent: HostIntent,
    ) -> io::Result<IpcReply> {
        let mut stream = self
            .send(&FenceRequest::Submit {
                fence: fence.clone(),
                request_id,
                intent,
            })
            .await?;
        timeout(
            REQUEST_TIMEOUT + AUTH_AND_FRAME_TIMEOUT,
            read_frame(&mut stream),
        )
        .await?
    }

    async fn send(&self, request: &impl Serialize) -> io::Result<TcpStream> {
        timeout(AUTH_AND_FRAME_TIMEOUT, async {
            let mut stream = self.connect().await?;
            write_frame(&mut stream, request).await?;
            Ok(stream)
        })
        .await?
    }

    async fn connect(&self) -> io::Result<TcpStream> {
        let mut stream = TcpStream::connect(self.address).await?;
        stream.set_nodelay(true)?;
        let client_nonce = random_bytes()?;
        stream.write_all(&client_nonce).await?;
        let mut server_nonce = [0; NONCE_BYTES];
        let mut proof = [0; PROOF_BYTES];
        stream.read_exact(&mut server_nonce).await?;
        stream.read_exact(&mut proof).await?;
        proof_mac(&self.token, SERVER_PROOF, &client_nonce, &server_nonce)
            .verify_slice(&proof)
            .map_err(|_| invalid_proof())?;
        let proof = proof_mac(&self.token, CLIENT_PROOF, &client_nonce, &server_nonce).finalize();
        stream.write_all(&proof.into_bytes()).await?;
        Ok(stream)
    }
}

pub struct IpcServer {
    endpoint: LocalEndpoint,
    task: JoinHandle<()>,
}

#[derive(Clone)]
enum ListenerHost {
    Compatible(DesktopHost),
    Background(BackgroundHost),
}

impl ListenerHost {
    fn desktop_host(&self) -> &DesktopHost {
        match self {
            Self::Compatible(host) => host,
            Self::Background(host) => host.desktop_host(),
        }
    }
}

impl IpcServer {
    pub async fn listen(host: DesktopHost) -> io::Result<Self> {
        Self::listen_for(ListenerHost::Compatible(host)).await
    }

    pub async fn listen_background(host: BackgroundHost) -> io::Result<Self> {
        Self::listen_for(ListenerHost::Background(host)).await
    }

    async fn listen_for(host: ListenerHost) -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).await?;
        let token = random_bytes()?;
        let endpoint = LocalEndpoint::from_private_handoff(listener.local_addr()?, token)?;
        let task = tokio::spawn(async move {
            let mut clients = JoinSet::new();
            loop {
                tokio::select! {
                    _ = clients.join_next(), if !clients.is_empty() => {},
                    accepted = listener.accept(), if clients.len() < MAX_CLIENTS => {
                        let Ok((stream, peer)) = accepted else { break };
                        if peer.ip().is_loopback() {
                            let host = host.clone();
                            clients.spawn(async move { let _ = serve(stream, &token, host).await; });
                        }
                    },
                }
            }
        });
        Ok(Self { endpoint, task })
    }

    pub fn endpoint(&self) -> LocalEndpoint {
        self.endpoint.clone()
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(
    mut stream: TcpStream,
    token: &[u8; TOKEN_BYTES],
    listener_host: ListenerHost,
) -> io::Result<()> {
    stream.set_nodelay(true)?;
    let request: Incoming = timeout(AUTH_AND_FRAME_TIMEOUT, async {
        authenticate(&mut stream, token).await?;
        read_frame(&mut stream).await
    })
    .await??;

    let host = listener_host.desktop_host();
    let (fence, request_id, intent) = match request {
        Incoming::Compatible(IpcRequest::Snapshot) => {
            return timeout(
                AUTH_AND_FRAME_TIMEOUT,
                write_snapshot(&mut stream, host.snapshot_view()),
            )
            .await?;
        }
        Incoming::Fenced(FenceRequest::RequestFence) => {
            return timeout(
                AUTH_AND_FRAME_TIMEOUT,
                write_frame(&mut stream, &host.request_fence()),
            )
            .await?;
        }
        Incoming::Background(request) => {
            let ListenerHost::Background(background) = listener_host else {
                return Err(invalid_frame());
            };
            let reply = match request {
                BackgroundRequest::Status => BackgroundReply::Status {
                    status: background.status(),
                },
                BackgroundRequest::Attach { request } => match background.attach(request) {
                    Ok(session) => BackgroundReply::Attached { session },
                    Err(error) => BackgroundReply::Error { error },
                },
                BackgroundRequest::Action { action, credential } => {
                    match timeout(
                        REQUEST_TIMEOUT,
                        background.attached_action(action, credential),
                    )
                    .await?
                    {
                        Ok(receipt) => BackgroundReply::Receipt { receipt },
                        Err(error) => BackgroundReply::Error { error },
                    }
                }
            };
            return timeout(AUTH_AND_FRAME_TIMEOUT, write_frame(&mut stream, &reply)).await?;
        }
        Incoming::Compatible(IpcRequest::Request {
            session_id,
            request_id,
            intent,
        }) => (RequestFence::initial(session_id), request_id, intent),
        Incoming::Fenced(FenceRequest::Submit {
            fence,
            request_id,
            intent,
        }) => (fence, request_id, intent),
    };
    let reply = match listener_host {
        ListenerHost::Compatible(host) => {
            match timeout(
                REQUEST_TIMEOUT,
                host.request_fenced(&fence, request_id, intent),
            )
            .await?
            {
                Ok(receipt) => IpcReply::Receipt { receipt },
                Err(error) => IpcReply::Error { error },
            }
        }
        ListenerHost::Background(_) => IpcReply::Error {
            error: AppError::new(ErrorCode::PermissionDenied),
        },
    };
    timeout(AUTH_AND_FRAME_TIMEOUT, write_frame(&mut stream, &reply)).await?
}

async fn authenticate(stream: &mut TcpStream, token: &[u8; TOKEN_BYTES]) -> io::Result<()> {
    let mut client_nonce = [0; NONCE_BYTES];
    stream.read_exact(&mut client_nonce).await?;
    let server_nonce = random_bytes()?;
    let proof = proof_mac(token, SERVER_PROOF, &client_nonce, &server_nonce).finalize();
    stream.write_all(&server_nonce).await?;
    stream.write_all(&proof.into_bytes()).await?;
    let mut provided = [0; PROOF_BYTES];
    stream.read_exact(&mut provided).await?;
    proof_mac(token, CLIENT_PROOF, &client_nonce, &server_nonce)
        .verify_slice(&provided)
        .map_err(|_| invalid_proof())
}

fn proof_mac(
    token: &[u8; TOKEN_BYTES],
    role: &[u8],
    client_nonce: &[u8; NONCE_BYTES],
    server_nonce: &[u8; NONCE_BYTES],
) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(token).expect("HMAC accepts every key size");
    mac.update(role);
    mac.update(client_nonce);
    mac.update(server_nonce);
    mac
}

fn random_bytes<const LENGTH: usize>() -> io::Result<[u8; LENGTH]> {
    let mut bytes = [0; LENGTH];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes)
}

fn invalid_proof() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "invalid host IPC proof")
}

async fn read_frame<T: DeserializeOwned>(stream: &mut TcpStream) -> io::Result<T> {
    let size = read_frame_size(stream).await?;
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes).await?;
    serde_json::from_slice(&bytes).map_err(|_| invalid_frame())
}

async fn read_frame_size(stream: &mut TcpStream) -> io::Result<usize> {
    let size = stream.read_u32_le().await? as usize;
    if !(1..=MAX_FRAME_BYTES).contains(&size) {
        return Err(invalid_frame());
    }
    Ok(size)
}

async fn read_snapshot(stream: &mut TcpStream) -> io::Result<IpcReply> {
    let SnapshotTransfer::SnapshotChunks { cursor, length } = match read_frame(stream).await? {
        SnapshotResponse::Reply(reply) => return Ok(reply),
        SnapshotResponse::Transfer(transfer) => transfer,
    };
    let length = length as usize;
    if !(MAX_FRAME_BYTES + 1..=MAX_SNAPSHOT_BYTES).contains(&length) {
        return Err(invalid_frame());
    }
    let mut bytes = vec![0; length];
    for chunk in bytes.chunks_mut(MAX_FRAME_BYTES) {
        if read_frame_size(stream).await? != chunk.len() {
            return Err(invalid_frame());
        }
        stream.read_exact(chunk).await?;
    }
    let reply = serde_json::from_slice(&bytes).map_err(|_| invalid_frame())?;
    match &reply {
        IpcReply::Snapshot { snapshot } if snapshot.cursor == cursor => Ok(reply),
        _ => Err(invalid_frame()),
    }
}

async fn write_snapshot(stream: &mut TcpStream, snapshot: Arc<AppSnapshot>) -> io::Result<()> {
    let bytes = encode(
        &SnapshotPayload::Snapshot {
            snapshot: &snapshot,
        },
        MAX_SNAPSHOT_BYTES,
    );
    let cursor = snapshot.cursor.clone();
    drop(snapshot);
    let Ok(bytes) = bytes else {
        return write_frame(
            stream,
            &IpcReply::Error {
                error: AppError {
                    field: Some("snapshotSize".into()),
                    ..AppError::new(ErrorCode::ValidationFailed)
                },
            },
        )
        .await;
    };
    if bytes.len() <= MAX_FRAME_BYTES {
        return write_frame_bytes(stream, &bytes).await;
    }
    let header = SnapshotTransfer::SnapshotChunks {
        cursor,
        length: bytes.len() as u32,
    };
    write_frame(stream, &header).await?;
    for chunk in bytes.chunks(MAX_FRAME_BYTES) {
        write_frame_bytes(stream, chunk).await?;
    }
    Ok(())
}

async fn write_frame<T: Serialize>(stream: &mut TcpStream, value: &T) -> io::Result<()> {
    write_frame_bytes(stream, &encode(value, MAX_FRAME_BYTES)?).await
}

async fn write_frame_bytes(stream: &mut TcpStream, bytes: &[u8]) -> io::Result<()> {
    stream.write_u32_le(bytes.len() as u32).await?;
    stream.write_all(bytes).await
}

fn encode(value: &impl Serialize, limit: usize) -> io::Result<Vec<u8>> {
    let mut buffer = BoundedBuffer {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut buffer, value).map_err(|_| invalid_frame())?;
    Ok(buffer.bytes)
}

struct BoundedBuffer {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for BoundedBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(invalid_frame());
        }
        let required = self.bytes.len() + bytes.len();
        let current = self.bytes.capacity();
        if required > current {
            let capacity = (current * 2).clamp(required, self.limit);
            self.bytes
                .try_reserve_exact(capacity - self.bytes.len())
                .map_err(io::Error::other)?;
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn invalid_frame() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid host IPC frame")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_action_requires_attachment_credential() {
        let request = serde_json::json!({
            "kind": "action",
            "action": {
                "window": uuid::Uuid::new_v4(),
                "fence": {
                    "sessionId": uuid::Uuid::new_v4(),
                    "epoch": 0
                },
                "requestId": uuid::Uuid::new_v4(),
                "intent": "exit"
            }
        });
        assert!(serde_json::from_value::<Incoming>(request).is_err());
    }

    #[test]
    fn rejects_remote_detach_and_claims_with_tray_readiness() {
        let window = uuid::Uuid::new_v4();
        let mut request = serde_json::json!({
            "kind": "attach",
            "request": {
                "expected": window,
                "clientId": uuid::Uuid::new_v4()
            }
        });
        assert!(serde_json::from_value::<Incoming>(request.clone()).is_ok());
        request["request"]["trayReady"] = serde_json::json!(true);
        assert!(serde_json::from_value::<Incoming>(request).is_err());
        assert!(
            serde_json::from_value::<Incoming>(serde_json::json!({
                "kind": "detach",
                "window": window,
                "trayReady": true
            }))
            .is_err()
        );
    }

    #[tokio::test]
    async fn rejects_an_invalid_client_proof_before_reading_a_frame() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let token = random_bytes().unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let error = authenticate(&mut stream, &token).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        });
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream.write_all(&[0; NONCE_BYTES]).await.unwrap();
        stream
            .read_exact(&mut [0; NONCE_BYTES + PROOF_BYTES])
            .await
            .unwrap();
        stream.write_all(&[0; PROOF_BYTES]).await.unwrap();
        timeout(AUTH_AND_FRAME_TIMEOUT, server)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn authenticates_then_rejects_an_oversized_frame_from_just_its_header() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let token = random_bytes().unwrap();
        let endpoint =
            LocalEndpoint::from_private_handoff(listener.local_addr().unwrap(), token).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            authenticate(&mut stream, &token).await.unwrap();
            let error = read_frame::<IpcRequest>(&mut stream).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        });
        let mut stream = endpoint.connect().await.unwrap();
        stream
            .write_u32_le(MAX_FRAME_BYTES as u32 + 1)
            .await
            .unwrap();
        timeout(AUTH_AND_FRAME_TIMEOUT, server)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn rejects_chunked_snapshot_with_a_different_cursor() {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("../../../fixtures/v1/platforms.json")).unwrap();
        let mut snapshot: AppSnapshot =
            serde_json::from_value(fixtures["windows"].clone()).unwrap();
        let cursor = snapshot.cursor.clone();
        snapshot.cursor.session_id = SessionId(uuid::Uuid::new_v4());
        snapshot.state.core.selected_nodes[0].name = "x".repeat(MAX_FRAME_BYTES);
        let bytes = encode(
            &SnapshotPayload::Snapshot {
                snapshot: &snapshot,
            },
            MAX_SNAPSHOT_BYTES,
        )
        .unwrap();

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let token = random_bytes().unwrap();
        let endpoint =
            LocalEndpoint::from_private_handoff(listener.local_addr().unwrap(), token).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            authenticate(&mut stream, &token).await.unwrap();
            assert!(matches!(
                read_frame(&mut stream).await.unwrap(),
                IpcRequest::Snapshot
            ));
            write_frame(
                &mut stream,
                &SnapshotTransfer::SnapshotChunks {
                    cursor,
                    length: bytes.len() as u32,
                },
            )
            .await
            .unwrap();
            for chunk in bytes.chunks(MAX_FRAME_BYTES) {
                write_frame_bytes(&mut stream, chunk).await.unwrap();
            }
        });
        let error = endpoint.exchange(&IpcRequest::Snapshot).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        timeout(AUTH_AND_FRAME_TIMEOUT, server)
            .await
            .unwrap()
            .unwrap();
    }
}
