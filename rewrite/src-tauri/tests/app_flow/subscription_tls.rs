use super::*;
use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};
use std::{
    io::{BufRead, BufReader},
    thread::{self, JoinHandle},
    time::Instant,
};

fn self_signed_subscription(
    downgrade_target: SocketAddr,
) -> (String, mpsc::Receiver<String>, JoinHandle<()>) {
    let rcgen::CertifiedKey { cert, key_pair } =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let server =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivatePkcs8KeyDer::from(key_pair.serialize_der()).into(),
            )
            .unwrap();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("https://{}", listener.local_addr().unwrap());
    let (send, observed) = mpsc::channel();
    let worker = thread::spawn(move || {
        let server = Arc::new(server);
        let deadline = Instant::now() + Duration::from_secs(15);
        for _ in 0..5 {
            let socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error)
                        if error.kind() == ErrorKind::WouldBlock && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("fixture listener: {error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket.set_read_timeout(Some(WAIT)).unwrap();
            socket.set_write_timeout(Some(WAIT)).unwrap();
            let connection = ServerConnection::new(server.clone()).unwrap();
            let mut reader = BufReader::new(StreamOwned::new(connection, socket));
            let mut request = String::new();
            if !reader.read_line(&mut request).is_ok_and(|read| read > 0) {
                continue;
            }
            let target = request.split_whitespace().nth(1).unwrap().to_owned();
            for line in reader.by_ref().lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            if target == "/downgrade" {
                write!(reader.get_mut(),
                    "HTTP/1.1 302 Found\r\nLocation: http://{downgrade_target}/subscription\r\nContent-Length: 0\r\n\r\n"
                ).unwrap();
            } else {
                reader.get_mut().write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nmode: rule",
                ).unwrap();
            }
            reader.get_mut().flush().unwrap();
            send.send(target).unwrap();
        }
    });
    (url, observed, worker)
}

#[test]
fn real_subscription_tls_defaults_strict_and_respects_explicit_changes_after_reopen() {
    let home = tempfile::tempdir().unwrap();
    let database = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    database.execute_batch(
        "CREATE TABLE subscription_settings (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1), revision INTEGER NOT NULL, user_agent TEXT
         );
         INSERT INTO subscription_settings VALUES (1, 9, 'Original/1');",
    ).unwrap();
    drop(database);
    let http = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    http.set_nonblocking(true).unwrap();
    let (url, observed, server) = self_signed_subscription(http.local_addr().unwrap());
    let dialogs = Arc::new(TestDialogs {
        path: home.path().into(),
        selections: Default::default(),
    });
    let get = |window: &WebviewWindow<MockRuntime>| {
        read(window, "settings", json!({"kind":"get"})).unwrap()["settings"].clone()
    };
    let import = |window: &WebviewWindow<MockRuntime>, id, suffix| {
        write(
            window,
            id,
            "profiles",
            json!({"kind":"import","items":[{"kind":"url","url":format!("{url}/{suffix}")}]}),
        )
        .unwrap()["reply"]["results"][0]
            .clone()
    };
    let set_verify = |window: &WebviewWindow<MockRuntime>, id, value| {
        let revision = get(window)["revision"].clone();
        let saved = write(window, id, "settings", json!({
            "kind":"save","expected":revision,"patch":{"network":{"subscriptionCheckCertificate":value}}
        })).unwrap();
        assert_eq!(saved["reply"]["receipt"]["effect"], "liveUpdate");
    };
    let (app, window, service) = profile_window(home.path(), dialogs.clone());
    assert_eq!(
        import(&window, 2110, "strict-default")["error"]["code"],
        "network_unavailable"
    );
    assert_eq!(
        get(&window)["network"]["subscriptionCheckCertificate"],
        true
    );
    assert_eq!(get(&window)["revision"], "9");
    assert_eq!(
        get(&window)["network"]["subscriptionUserAgent"]["value"],
        "Original/1"
    );

    set_verify(&window, 2111, false);
    assert_eq!(
        import(&window, 2112, "allowed-on-request")["kind"],
        "imported"
    );
    assert_eq!(observed.recv_timeout(WAIT).unwrap(), "/allowed-on-request");
    assert_eq!(
        import(&window, 2116, "downgrade")["error"]["code"],
        "validation_failed"
    );
    assert_eq!(observed.recv_timeout(WAIT).unwrap(), "/downgrade");
    assert_eq!(http.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));

    let (_app, window, service) = profile_window(home.path(), dialogs);
    assert_eq!(
        get(&window)["network"]["subscriptionCheckCertificate"],
        false
    );
    assert_eq!(
        import(&window, 2113, "allowed-after-reopen")["kind"],
        "imported"
    );
    assert_eq!(
        observed.recv_timeout(WAIT).unwrap(),
        "/allowed-after-reopen"
    );
    set_verify(&window, 2114, true);
    assert_eq!(
        import(&window, 2115, "strict-restored")["error"]["code"],
        "network_unavailable"
    );
    server.join().unwrap();
    assert!(observed.try_recv().is_err());
    block_on(service.shutdown()).unwrap();
}
