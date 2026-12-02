use super::*;
use std::io::{BufRead, BufReader};

#[test]
fn webdav_export_is_conditional_and_restore_confirms_the_downloaded_snapshot() {
    let (base, state, server) = server();
    let source = tempfile::tempdir().unwrap();
    let restore = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: source.path().join("unused"),
        selections: Default::default(),
    });
    let (app, window, service) = profile_window(source.path(), dialogs.clone());
    let add = write(&window, 6201, "profiles", json!({
        "kind":"import","items":[{"kind":"draft","draft":{
            "label":"WebDAV fixture","format":"yaml","content":"rules: ['MATCH,DIRECT']\n","resources":[]
        }}],
    })).unwrap();
    let profile = &add["reply"]["results"][0]["profile"]["id"];
    let binding = json!({"kind":"saveWebDav","input":{
        "baseUrl":base,"fileName":"backup.zip","username":"fixture","password":"test-password","expected":null,
    }});
    let account =
        write(&window, 6202, "backup", binding.clone()).unwrap()["reply"]["account"].clone();
    let target = json!({"kind":"cloudAccount","accountId":account["id"]});
    assert_eq!(account["hasPassword"], true);
    assert!(!account.to_string().contains("test-password"));
    let database = std::fs::read(source.path().join("profiles.sqlite3")).unwrap();
    assert!(
        !database
            .windows(b"test-password".len())
            .any(|bytes| bytes == b"test-password")
    );
    let mut moved = binding.clone();
    moved["input"]["expected"] = account["id"].clone();
    moved["input"]["baseUrl"] = json!("http://127.0.0.1:9/");
    moved["input"]["password"] = Value::Null;
    assert_eq!(
        write(&window, 6214, "backup", moved).unwrap_err()["field"],
        "webDavPassword"
    );
    let upload = |etag| json!({"kind":"export","destination":target,"expectedEtag":etag});
    let inspect = || read(&window, "settings", json!({"kind":"webDav"})).unwrap();
    assert_eq!(inspect()["account"], account);
    assert_eq!(
        write(
            &window,
            6203,
            "backup",
            json!({"kind":"inspectWebDav","account":account["id"]})
        )
        .unwrap()["reply"]["file"],
        Value::Null
    );
    let first = write(&window, 6204, "backup", upload(Value::Null)).unwrap();
    assert_eq!(first["reply"]["receipt"]["writtenProfiles"], 1);
    assert_eq!(
        write(&window, 6204, "backup", upload(Value::Null)).unwrap(),
        first
    );
    let snapshot = state.lock().unwrap().1.clone();
    assert!(snapshot.starts_with(b"PK\x03\x04"));
    assert_eq!(
        write(&window, 6205, "backup", upload(Value::Null)).unwrap_err()["code"],
        "version_conflict"
    );
    let checked = write(
        &window,
        6206,
        "backup",
        json!({"kind":"inspectWebDav","account":account["id"]}),
    )
    .unwrap();
    let etag = checked["reply"]["file"]["etag"].clone();
    assert_eq!(etag, "\"1\"");
    assert_eq!(
        write(&window, 6215, "backup", upload(json!("W/\"1\""))).unwrap_err()["field"],
        "webDavEtag"
    );
    state.lock().unwrap().0 += 1;
    assert_eq!(
        write(&window, 6207, "backup", upload(etag)).unwrap_err()["code"],
        "version_conflict"
    );
    assert_eq!(state.lock().unwrap().1, snapshot);
    write(&window, 6208, "backup", upload(json!("\"2\""))).unwrap();
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window(source.path(), dialogs.clone());
    assert_eq!(
        read(&window, "settings", json!({"kind":"webDav"})).unwrap()["account"],
        account
    );
    let inspected = write(
        &window,
        6216,
        "backup",
        json!({"kind":"inspectWebDav","account":account["id"]}),
    )
    .unwrap();
    assert_eq!(inspected["reply"]["file"]["etag"], "\"3\"");
    write(
        &window,
        6209,
        "backup",
        json!({"kind":"removeWebDav","account":account["id"]}),
    )
    .unwrap();
    block_on(service.shutdown()).unwrap();

    let (_app, window, service) = profile_window(restore.path(), dialogs);
    let destination = write(&window, 6210, "backup", binding).unwrap()["reply"]["account"].clone();
    let preview = write(&window, 6211, "backup", json!({
        "kind":"preview","source":{"kind":"cloudAccount","accountId":destination["id"]},
        "scope":{"profiles":true,"settings":false,"applicationRules":false},"policy":"keepExisting"
    })).unwrap()["reply"]["preview"].clone();
    assert_eq!(preview["compatibleProfileIds"], json!([profile]));
    state.lock().unwrap().1 = b"different file after preview".to_vec();
    write(&window, 6212, "backup", restore_action(&preview)).unwrap();
    let detail = read(&window, "profiles", json!({"kind":"detail","id":profile})).unwrap();
    assert_eq!(
        detail["reply"]["detail"]["draft"]["label"],
        "WebDAV fixture"
    );
    write(
        &window,
        6213,
        "backup",
        json!({"kind":"removeWebDav","account":destination["id"]}),
    )
    .unwrap();
    block_on(service.shutdown()).unwrap();
    server.abort();
}

type State = Arc<Mutex<(u32, Vec<u8>)>>;

fn server() -> (String, State, tauri::async_runtime::JoinHandle<()>) {
    let listener = block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let address = listener.local_addr().unwrap();
    let state: State = Arc::new(Mutex::new((0, Vec::new())));
    let shared = state.clone();
    let task = spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let state = shared.clone();
            let stream = stream.into_std().unwrap();
            tauri::async_runtime::spawn_blocking(move || handle(stream, state));
        }
    });
    (format!("http://{address}/dav/"), state, task)
}

fn handle(mut stream: TcpStream, state: State) {
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let mut read = BufReader::new(&mut stream);
    let mut request = String::new();
    read.read_line(&mut request).unwrap();
    let mut headers = std::collections::HashMap::new();
    loop {
        let mut line = String::new();
        if read.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
    }
    let mut body = vec![
        0;
        headers
            .get("content-length")
            .map_or(0, |length| length.parse().unwrap())
    ];
    std::io::Read::read_exact(&mut read, &mut body).unwrap();
    let mut snapshot = state.lock().unwrap();
    let mut request = request.split_ascii_whitespace();
    let (method, path) = (request.next().unwrap(), request.next().unwrap());
    let etag = format!("\"{}\"", snapshot.0);
    let (status, data) = if headers.get("authorization").map(String::as_str)
        != Some("Basic Zml4dHVyZTp0ZXN0LXBhc3N3b3Jk")
    {
        ("401 Unauthorized", &[][..])
    } else {
        match (method, path) {
            ("OPTIONS", "/dav/") => ("204 No Content", &[][..]),
            ("MKCOL", "/dav/FlClashX/") => ("201 Created", &[][..]),
            ("HEAD" | "GET", "/dav/FlClashX/backup.zip") if snapshot.1.is_empty() => {
                ("404 Not Found", &[][..])
            }
            ("HEAD", "/dav/FlClashX/backup.zip") => ("200 OK", &[][..]),
            ("GET", "/dav/FlClashX/backup.zip") => ("200 OK", snapshot.1.as_slice()),
            ("PUT", "/dav/FlClashX/backup.zip") => {
                let create = snapshot.1.is_empty()
                    && headers.get("if-none-match").is_some_and(|tag| tag == "*");
                if create || (!snapshot.1.is_empty() && headers.get("if-match") == Some(&etag)) {
                    snapshot.0 += 1;
                    snapshot.1 = body;
                    ("201 Created", &[][..])
                } else {
                    ("412 Precondition Failed", &[][..])
                }
            }
            _ => ("404 Not Found", &[][..]),
        }
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nETag: {etag}\r\nConnection: close\r\n\r\n",
        data.len()
    )
    .unwrap();
    stream.write_all(data).unwrap();
}
