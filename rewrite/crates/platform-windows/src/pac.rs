use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use flclash_contracts::model::SessionId;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

use crate::ProxyConfig;

const MAX_HEADER: usize = 8 * 1024;
const MAX_SCRIPT: usize = 256 * 1024;
const MAX_CONNECTIONS: usize = 8;
const DEADLINE: Duration = Duration::from_secs(3);

pub(crate) fn path(session: &SessionId) -> String {
    format!("/flclash.pac?v={}", session.0)
}

pub struct PacServer {
    endpoint: SocketAddr,
    task: JoinHandle<()>,
}

impl PacServer {
    pub async fn bind(session: &SessionId, script: impl Into<String>) -> io::Result<Self> {
        let script = script.into();
        if script.is_empty() || script.len() > MAX_SCRIPT || session.0.is_nil() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let endpoint = listener.local_addr()?;
        let body: Arc<str> = script.into();
        let path: Arc<str> = path(session).into();
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    _ = connections.join_next(), if !connections.is_empty() => {}
                    accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                        let Ok((stream, _)) = accepted else { return };
                        let (path, body) = (path.clone(), body.clone());
                        connections.spawn(async move {
                            let _ = timeout(DEADLINE, respond(stream, &path, &body)).await;
                        });
                    }
                }
            }
        });
        Ok(Self { endpoint, task })
    }

    pub fn config(&self) -> ProxyConfig {
        ProxyConfig::Pac {
            endpoint: self.endpoint,
        }
    }
}

impl Drop for PacServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn respond(mut stream: TcpStream, path: &str, script: &str) -> io::Result<()> {
    let mut request = [0u8; MAX_HEADER];
    let mut used = 0;
    let line = loop {
        let read = stream.read(&mut request[used..]).await?;
        if read == 0 {
            return Ok(());
        }
        let start = used.saturating_sub(3);
        used += read;
        if request[start..used]
            .windows(4)
            .any(|window| window == b"\r\n\r\n")
        {
            let line_end = request[..used]
                .iter()
                .position(|byte| *byte == b'\r')
                .ok_or(io::ErrorKind::InvalidData)?;
            break std::str::from_utf8(&request[..line_end]).map_err(io::Error::other)?;
        }
    };
    let mut parts = line.split(' ');
    let method = parts.next().ok_or(io::ErrorKind::InvalidData)?;
    let target = parts.next().ok_or(io::ErrorKind::InvalidData)?;
    let version = parts.next().ok_or(io::ErrorKind::InvalidData)?;
    let (status, extra, length, body) = if !matches!(version, "HTTP/1.1" | "HTTP/1.0")
        || parts.next().is_some()
    {
        ("400 Bad Request", "", 0, "")
    } else if target != path {
        ("404 Not Found", "", 0, "")
    } else if matches!(method, "GET" | "HEAD") {
        (
            "200 OK",
            "Content-Type: application/x-ns-proxy-autoconfig; charset=utf-8\r\nCache-Control: no-store\r\n",
            script.len(),
            if method == "GET" { script } else { "" },
        )
    } else {
        ("405 Method Not Allowed", "Allow: GET, HEAD\r\n", 0, "")
    };
    let headers = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {length}\r\n{extra}\r\n"
    );
    stream.write_all(headers.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await
}
