use std::io::{BufRead, BufReader};

use super::*;
use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};

#[test]
#[ignore = "requires the verified Core sidecar"]
fn running_core_routes_remote_subscriptions_and_keeps_loopback_direct() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reservation.local_addr().unwrap();
    let origin = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin_address = origin.local_addr().unwrap();
    let (observed, requests) = mpsc::channel();
    let server = std::thread::spawn(move || {
        for mut stream in origin.incoming().take(3).map(Result::unwrap) {
            stream.set_read_timeout(Some(WAIT)).unwrap();
            let headers = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>();
            observed.send(headers).unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nmode: rule",
                )
                .unwrap();
        }
    });
    std::fs::write(
        home.path().join("profile.yaml"),
        format!(
            "mixed-port: {}\nhosts:\n  fixture.subscription.invalid: 127.0.0.1\ndns:\n  enable: true\n  use-hosts: true\nrules: ['DOMAIN,fixture.subscription.invalid,DIRECT','MATCH,REJECT']\n",
            proxy.port()
        ),
    )
    .unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().into(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let import = |request, host: &str, path: &str| {
        write(
            &window,
            request,
            "profiles",
            json!({"kind":"import","items":[{
                "kind":"url",
                "url":format!("http://{host}:{}/{path}", origin_address.port())
            }]}),
        )
        .unwrap()["reply"]["results"][0]
            .clone()
    };
    let stopped = import(1970, "127.0.0.1", "stopped");
    assert!(stopped["profile"]["id"].is_string(), "{stopped}");
    assert_eq!(
        requests.recv_timeout(WAIT).unwrap()[0],
        "GET /stopped HTTP/1.1"
    );
    drop(reservation);
    write(
        &window,
        1971,
        "runtime",
        json!({"kind":"setConnection","running":true}),
    )
    .unwrap();
    let proxied = import(1972, "fixture.subscription.invalid", "via-core");
    assert!(proxied["profile"]["id"].is_string(), "{proxied}");
    let request = requests.recv_timeout(WAIT).unwrap();
    assert_eq!(request[0], "GET /via-core HTTP/1.1");
    assert!(request.iter().any(|header| {
        header
            .to_ascii_lowercase()
            .starts_with("host: fixture.subscription.invalid:")
    }));
    let direct = import(1973, "127.0.0.1", "while-running");
    assert!(direct["profile"]["id"].is_string(), "{direct}");
    assert_eq!(
        requests.recv_timeout(WAIT).unwrap()[0],
        "GET /while-running HTTP/1.1"
    );
    block_on(service.shutdown()).unwrap();
    server.join().unwrap();
}

#[test]
#[ignore = "requires the verified Core sidecar"]
fn http_and_https_subscriptions_authenticate_without_forwarding_proxy_credentials() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reservation.local_addr().unwrap();
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let https = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = "fixture.subscription.invalid";
    let http_url = format!("http://{host}:{}/plain", http.local_addr().unwrap().port());
    let https_url = format!(
        "https://{host}:{}/secure",
        https.local_addr().unwrap().port()
    );
    let rcgen::CertifiedKey { cert, key_pair } =
        rcgen::generate_simple_self_signed(vec![host.into()]).unwrap();
    let tls =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivatePkcs8KeyDer::from(key_pair.serialize_der()).into(),
            )
            .unwrap();
    let http_origin = std::thread::spawn(move || {
        let (socket, _) = http.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        origin_without_proxy_credentials(socket, "/plain");
    });
    let https_origin = std::thread::spawn(move || {
        let (socket, _) = https.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let connection = ServerConnection::new(Arc::new(tls)).unwrap();
        origin_without_proxy_credentials(StreamOwned::new(connection, socket), "/secure");
    });
    std::fs::write(
        home.path().join("profile.yaml"),
        format!(
            "mixed-port: {}\nauthentication: ['fixture:overridden', 'fixture:only:for-this-test']\nhosts:\n  {host}: 127.0.0.1\ndns:\n  enable: true\n  use-hosts: true\nrules: ['DOMAIN,{host},DIRECT','MATCH,REJECT']\n",
            proxy.port()
        ),
    )
    .unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().into(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    drop(reservation);
    write(
        &window,
        1974,
        "runtime",
        json!({"kind":"setConnection","running":true}),
    )
    .unwrap();
    let mut connection = TcpStream::connect(proxy).unwrap();
    connection.set_read_timeout(Some(WAIT)).unwrap();
    connection
        .write_all(b"CONNECT fixture.subscription.invalid:443 HTTP/1.1\r\nHost: fixture.subscription.invalid:443\r\n\r\n")
        .unwrap();
    let mut line = String::new();
    BufReader::new(connection).read_line(&mut line).unwrap();
    assert!(line.starts_with("HTTP/1.1 407 "), "{line}");
    let settings = read(&window, "settings", json!({"kind":"get"})).unwrap();
    write(
        &window,
        1975,
        "settings",
        json!({"kind":"save","expected":settings["settings"]["revision"],"patch":{"network":{"subscriptionCheckCertificate":false}}}),
    )
    .unwrap();
    for (request, url) in [(1976, http_url), (1977, https_url)] {
        let result = write(
            &window,
            request,
            "profiles",
            json!({"kind":"import","items":[{"kind":"url","url":url}]}),
        )
        .unwrap();
        assert_eq!(
            result["reply"]["results"][0]["kind"], "imported",
            "{result}"
        );
    }
    block_on(service.shutdown()).unwrap();
    http_origin.join().unwrap();
    https_origin.join().unwrap();
}

fn origin_without_proxy_credentials(socket: impl Read + Write, path: &str) {
    let mut reader = BufReader::new(socket);
    let mut request = String::new();
    reader.read_line(&mut request).unwrap();
    assert_eq!(request.trim_end(), format!("GET {path} HTTP/1.1"));
    for header in reader
        .by_ref()
        .lines()
        .map(Result::unwrap)
        .take_while(|line| !line.is_empty())
    {
        assert!(
            !header
                .to_ascii_lowercase()
                .starts_with("proxy-authorization:")
        );
    }
    reader
        .get_mut()
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nmode: rule")
        .unwrap();
    reader.get_mut().flush().unwrap();
}
