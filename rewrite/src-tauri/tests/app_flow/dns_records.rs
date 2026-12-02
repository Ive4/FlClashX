use super::*;
use tokio::net::UdpSocket;

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn dns_records_follow_actual_loopback_resolution_and_clear() {
    let home = tempfile::tempdir().unwrap();
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let dialogs = Arc::new(TestDialogs {
        path: home.path().into(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let (dns, dns_task) = dns_fixture();
    let origin = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin_address = origin.local_addr().unwrap();
    origin.set_nonblocking(true).unwrap();
    let origin_task = spawn(async move {
        let origin = tokio::net::TcpListener::from_std(origin).unwrap();
        let (mut request, _) = origin.accept().await.unwrap();
        let mut headers = [0; 1024];
        assert!(request.read(&mut headers).await.unwrap() > 0);
        request
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nDNS")
            .await
            .unwrap();
    });
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reservation.local_addr().unwrap();
    drop(reservation);
    let document = format!(
        "mixed-port: {}\nrules: ['MATCH,DIRECT']\ndns:\n  enable: true\n  enhanced-mode: redir-host\n  nameserver: ['{dns}']\n  use-system-hosts: false\n",
        proxy.port()
    );
    let dns_page = |domain: &str| {
        read(&window, "records", json!({"kind":"page","query":{
            "feed":"dns","filters":{"search":domain},"sort":"newest","cursor":null,"limit":30
        }})).unwrap()["reply"]["page"].clone()
    };
    assert_eq!(dns_page("dns-fixture.test")["completeness"], "unavailable");
    let imported = write(
        &window,
        2601,
        "profiles",
        json!({"kind":"import","items":[{"kind":"text","content":document}]}),
    )
    .unwrap();
    let id = &imported["reply"]["results"][0]["profile"]["id"];
    write(
        &window,
        2602,
        "profiles",
        json!({"kind":"setEnabled","ids":[id]}),
    )
    .unwrap();
    let revision =
        invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"]["savedRevision"]
            .clone();
    write(
        &window,
        2603,
        "profiles",
        json!({"kind":"apply","expected":revision,"revision":revision}),
    )
    .unwrap();
    write(
        &window,
        2604,
        "runtime",
        json!({"kind":"setConnection","running":true}),
    )
    .unwrap();

    let mut request = TcpStream::connect_timeout(&proxy, WAIT).unwrap();
    request.set_read_timeout(Some(WAIT)).unwrap();
    request.write_all(format!("GET http://dns-fixture.test:{}/ HTTP/1.1\r\nHost: dns-fixture.test\r\nConnection: close\r\n\r\n", origin_address.port()).as_bytes()).unwrap();
    let mut response = String::new();
    request.read_to_string(&mut response).unwrap();
    assert!(response.ends_with("DNS"), "{response}");
    let request_records = |rules: Value| {
        read(&window, "records", json!({"kind":"page","query":{
            "feed":"recent","filters":{"rules":rules},"sort":"newest","cursor":null,"limit":30,
            "includeRuleOptions":true
        }})).unwrap()["reply"]["page"].clone()
    };
    let rule = json!(["MATCH"]);
    let incoming = request_records(rule.clone());
    assert_eq!(incoming["ruleOptions"], rule);
    assert_eq!(incoming["rows"].as_array().unwrap().len(), 1);
    assert!(incoming["rows"][0]["destination"].as_str().unwrap().starts_with("dns-fixture.test:"));
    assert_eq!(request_records(json!(["Domain(dns-fixture.test)"]))["rows"], json!([]));

    let page = dns_page("dns-fixture.test");
    assert_eq!(page["completeness"], "partial");
    let row = &page["rows"][0];
    assert_eq!(row["domain"], "dns-fixture.test");
    assert_eq!(row["answers"], json!(["127.0.0.1"]));
    assert!(row["initiator"].is_null());
    assert!(row["upstream"].as_str().is_some_and(|upstream| upstream.contains(&dns.to_string())), "{row}");
    assert!(row["ttlSeconds"].as_u64().is_some_and(|ttl| ttl > 0), "{row}");
    let detail = || read(&window, "records", json!({"kind":"detail","id":row["id"]}));
    assert_eq!(detail().unwrap()["reply"]["row"], *row);
    let missing_domain = "missing-dns-fixture.test";
    let mut missing_request = TcpStream::connect_timeout(&proxy, WAIT).unwrap();
    missing_request.set_read_timeout(Some(WAIT)).unwrap();
    missing_request.write_all(format!(
        "GET http://{missing_domain}:{}/ HTTP/1.1\r\nHost: {missing_domain}\r\nConnection: close\r\n\r\n",
        origin_address.port(),
    ).as_bytes()).unwrap();
    let mut missing_response = String::new();
    missing_request.read_to_string(&mut missing_response).unwrap();
    let missing = dns_page(missing_domain);
    assert_eq!(missing["rows"][0]["domain"], missing_domain);
    assert_eq!(missing["rows"][0]["answers"], json!([]));
    assert!(missing["rows"][0]["ttlSeconds"].is_u64());

    write(&window, 2605, "records", json!({"kind":"clearDns"})).unwrap();
    assert_eq!(dns_page("dns-fixture.test")["rows"], json!([]));
    assert_eq!(detail().unwrap_err()["code"], "validation_failed");
    write(
        &window,
        2606,
        "runtime",
        json!({"kind":"setConnection","running":false}),
    )
    .unwrap();
    assert!(request_records(rule)["rows"].as_array().unwrap().contains(&incoming["rows"][0]));

    block_on(service.shutdown()).unwrap();
    block_on(origin_task).unwrap();
    dns_task.abort();
}

pub(super) fn dns_fixture() -> (SocketAddr, tauri::async_runtime::JoinHandle<()>) {
    let socket = block_on(UdpSocket::bind("127.0.0.1:0")).unwrap();
    let address = socket.local_addr().unwrap();
    let task = spawn(async move {
        let mut wire = [0_u8; 512];
        loop {
            let (size, peer) = socket.recv_from(&mut wire).await.unwrap();
            let query = &wire[..size];
            let mut name_end = 12;
            while query[name_end] != 0 {
                name_end += 1 + usize::from(query[name_end]);
            }
            let question_end = name_end + 5;
            let mut reply = query[..question_end].to_vec();
            reply[2..12].copy_from_slice(&[0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0]);
            let missing_label = b"missing-dns-fixture";
            if usize::from(query[12]) == missing_label.len()
                && query.get(13..13 + missing_label.len()) == Some(missing_label)
            {
                reply[3] = 0x83;
            } else if query[name_end + 1..name_end + 3] == [0, 1] {
                reply[7] = 1;
                reply.extend([0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 127, 0, 0, 1]);
            }
            socket.send_to(&reply, peer).await.unwrap();
        }
    });
    (address, task)
}
