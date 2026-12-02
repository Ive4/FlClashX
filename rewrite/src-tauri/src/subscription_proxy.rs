use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use flclash_config_data::SourceAccessError;
use flclash_contracts::model::{AppError, ErrorCode, ProfileRevision};
use flclash_contracts::runtime::{RuntimePhase, TakeoverStatus};
use flclash_core_adapter::CoreRpc;
use flclash_desktop_host::{DesktopHost, HostStateEvent};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpSocket, TcpStream},
    task::JoinHandle,
};
use url::{Host, Url};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::sidecar::Sidecar;

const PROXY_HELLO: &[u8] = b"\0FCLASH-SUB\x01";
const PROOF_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct SubscriptionProxy {
    pub(crate) host: DesktopHost,
    pub(crate) core: Arc<Sidecar>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyEndpoint {
    address: SocketAddr,
    key: [u8; 32],
    authentication: Option<ProxyCredentials>,
}

pub(crate) async fn local_proxy_endpoint(
    rpc: &impl CoreRpc,
    revision: &ProfileRevision,
) -> Result<(SocketAddr, bool), AppError> {
    let response = rpc.call("getSubscriptionProxy", json!({"revision":revision})).await?;
    let mut endpoint: ProxyEndpoint = serde_json::from_value(response)
        .map_err(|_| AppError::new(ErrorCode::NetworkUnavailable))?;
    endpoint.key.zeroize();
    if !endpoint.address.ip().is_loopback() || endpoint.address.port() == 0 {
        return Err(AppError::new(ErrorCode::NetworkUnavailable));
    }
    Ok((endpoint.address, endpoint.authentication.is_some()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyCredentials {
    user: String,
    password: String,
}

impl Drop for ProxyCredentials {
    fn drop(&mut self) {
        self.user.zeroize();
        self.password.zeroize();
    }
}

struct VerifiedProxy {
    stream: TcpStream,
    authentication: Option<ProxyCredentials>,
}

impl SubscriptionProxy {
    pub(crate) async fn relay(
        &self,
        url: &Url,
    ) -> Result<Option<DownloadRelay>, SourceAccessError> {
        if is_loopback(url) || self.host.is_safe_mode() {
            return Ok(None);
        }
        let _mutation = self.core.mutations.lock().await;
        if !matches!(self.host.snapshot().state.phase, RuntimePhase::Running {}) {
            return Ok(None);
        }
        let live = self.host.live_core().map_err(unavailable)?;
        let revision = live.snapshot.state.config.running_revision.as_ref();
        if live.snapshot.state.takeover.local_listener != TakeoverStatus::On || revision.is_none() {
            return Err(SourceAccessError::Unavailable);
        }
        let rpc = self
            .core
            .rpc(Some(live.lease.pid))
            .await
            .map_err(unavailable)?;
        let result = rpc
            .call("getSubscriptionProxy", json!({"revision":revision}))
            .await;
        if rpc.disconnected() {
            self.host
                .observe(HostStateEvent::CoreDisconnected(live.lease.clone()));
        }
        let endpoint: ProxyEndpoint =
            serde_json::from_value(result.map_err(unavailable)?).map_err(unavailable)?;
        self.host.confirm_core(&live, None).map_err(unavailable)?;
        let verified = tokio::time::timeout(PROOF_TIMEOUT, authenticate(endpoint))
            .await
            .map_err(unavailable)??;
        self.host.confirm_core(&live, None).map_err(unavailable)?;
        DownloadRelay::start(verified)
            .map(Some)
            .map_err(unavailable)
    }
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback())
        }
        Some(Host::Domain(domain)) => {
            let domain = domain.trim_end_matches('.');
            domain == "localhost" || domain.ends_with(".localhost")
        }
        None => false,
    }
}

async fn authenticate(endpoint: ProxyEndpoint) -> Result<VerifiedProxy, SourceAccessError> {
    let key = Zeroizing::new(endpoint.key);
    if endpoint.address.port() == 0
        || !(endpoint.address.ip() == Ipv4Addr::LOCALHOST
            || endpoint.address.ip() == Ipv6Addr::LOCALHOST)
    {
        return Err(SourceAccessError::Unavailable);
    }
    let mut stream = TcpStream::connect(endpoint.address)
        .await
        .map_err(unavailable)?;
    let nonce = Uuid::new_v4();
    stream.write_all(PROXY_HELLO).await.map_err(unavailable)?;
    stream
        .write_all(nonce.as_bytes())
        .await
        .map_err(unavailable)?;
    let mut actual = [0; 32];
    stream.read_exact(&mut actual).await.map_err(unavailable)?;
    let mut expected =
        Hmac::<sha2::Sha256>::new_from_slice(key.as_ref()).expect("HMAC accepts any key length");
    expected.update(PROXY_HELLO);
    expected.update(nonce.as_bytes());
    expected.verify_slice(&actual).map_err(unavailable)?;
    Ok(VerifiedProxy {
        stream,
        authentication: endpoint.authentication,
    })
}

pub(crate) struct DownloadRelay {
    address: SocketAddr,
    authentication: Option<ProxyCredentials>,
    _listener: Arc<TcpListener>,
    task: JoinHandle<()>,
}

impl DownloadRelay {
    fn start(proxy: VerifiedProxy) -> io::Result<Self> {
        let socket = TcpSocket::new_v4()?;
        exclusive_bind(&socket)?;
        socket.bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        let listener = Arc::new(socket.listen(1)?);
        let address = listener.local_addr()?;
        let accepting = listener.clone();
        let task = tokio::spawn(async move {
            let mut upstream = proxy.stream;
            if let Ok((mut client, _)) = accepting.accept().await {
                let _ = copy_bidirectional(&mut client, &mut upstream).await;
            }
        });
        Ok(Self {
            address,
            authentication: proxy.authentication,
            _listener: listener,
            task,
        })
    }

    pub(crate) fn proxy(&self) -> reqwest::Proxy {
        let url = format!("http://{}", self.address);
        let proxy = reqwest::Proxy::custom(move |_| Some(url.clone()));
        match &self.authentication {
            Some(auth) => proxy.basic_auth(&auth.user, &auth.password),
            None => proxy,
        }
    }
}

impl Drop for DownloadRelay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn exclusive_bind(socket: &TcpSocket) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        SO_EXCLUSIVEADDRUSE, SOCKET_ERROR, SOL_SOCKET, WSAGetLastError, setsockopt,
    };

    let enabled = 1i32;
    // Keep this relay's port exclusive while reqwest may still open its connection.
    let status = unsafe {
        setsockopt(
            socket.as_raw_socket() as usize,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            std::ptr::from_ref(&enabled).cast(),
            size_of::<i32>() as i32,
        )
    };
    if status == SOCKET_ERROR {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    Ok(())
}

#[cfg(not(windows))]
fn exclusive_bind(_: &TcpSocket) -> io::Result<()> {
    Ok(())
}

fn unavailable(_: impl Sized) -> SourceAccessError {
    SourceAccessError::Unavailable
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_targets_include_literal_and_reserved_localhost_names() {
        for host in [
            "localhost.",
            "demo.localhost",
            "127.0.0.2",
            "[::1]",
            "[::ffff:127.0.0.1]",
        ] {
            assert!(
                is_loopback(&Url::parse(&format!("http://{host}")).unwrap()),
                "{host}"
            );
        }
        for host in ["localhost.example", "192.0.2.1", "[2001:db8::1]"] {
            assert!(
                !is_loopback(&Url::parse(&format!("http://{host}")).unwrap()),
                "{host}"
            );
        }
    }

    #[tokio::test]
    async fn listener_with_a_different_key_receives_no_subscription_request() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let peer = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut proof_request = [0; PROXY_HELLO.len() + 16];
            stream.read_exact(&mut proof_request).await.unwrap();
            assert_eq!(&proof_request[..PROXY_HELLO.len()], PROXY_HELLO);
            stream.write_all(&[0; 32]).await.unwrap();
            assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
        });
        let result = authenticate(ProxyEndpoint {
            address,
            key: [1; 32],
            authentication: Some(ProxyCredentials {
                user: "synthetic-user".to_owned(),
                password: "synthetic-password".to_owned(),
            }),
        })
        .await;
        assert!(matches!(result, Err(SourceAccessError::Unavailable)));
        peer.await.unwrap();
    }
}
