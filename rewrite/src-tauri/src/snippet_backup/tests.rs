use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use tauri::async_runtime::{block_on, spawn, spawn_blocking};
use url::Url;
use zeroize::Zeroizing;

use super::{SnippetBackup, SnippetClient, SnippetProvider};

const TOKEN: &str = "local-test-token";
const PASSWORD: &str = "local test archive password";
const ARCHIVE: &[u8] = b"test archive cleartext";
const NAME: &str = "flclashx-backup.json";
const DESCRIPTION: &str = "FlClashX configuration backup";

#[test]
fn github_backup_uses_owned_private_gists() {
    check_backup(SnippetProvider::Github);
}

#[test]
fn gitee_backup_uses_owned_private_gists() {
    check_backup(SnippetProvider::Gitee);
}

fn check_backup(provider: SnippetProvider) {
    let (base, state, listener) = mock(provider);
    let secret = || Zeroizing::new(PASSWORD.to_owned());
    let client =
        SnippetClient::with_endpoints(provider, Zeroizing::new(TOKEN.into()), base.clone(), base)
            .unwrap();
    block_on(async {
        let owner = client.identity().await.unwrap();
        assert_eq!((owner.id, owner.login.as_str()), (42, "fixture-account"));

        let created = client
            .upload(owner.id, None, ARCHIVE.to_vec(), secret(), None)
            .await
            .unwrap();
        assert_eq!(created.id, "backup1");
        assert_eq!(client.list(owner.id).await.unwrap(), [created.clone()]);
        let (archive, revision) = client.download(owner.id, &created, secret()).await.unwrap();
        assert_eq!(archive, ARCHIVE);
        assert_eq!(
            client
                .download(owner.id, &created, Zeroizing::new("incorrect".into()))
                .await
                .unwrap_err()
                .field
                .as_deref(),
            Some("snippetDecryption")
        );

        let invalid = SnippetBackup {
            id: "../user".into(),
            updated_at: created.updated_at.clone(),
        };
        assert_eq!(
            client
                .download(owner.id, &invalid, secret())
                .await
                .unwrap_err()
                .field
                .as_deref(),
            Some("snippetBackup")
        );
        state.lock().unwrap().descriptor = "modified";
        assert_eq!(
            client
                .upload(
                    owner.id,
                    Some(&created),
                    ARCHIVE.to_vec(),
                    secret(),
                    Some(&revision)
                )
                .await
                .unwrap_err()
                .field
                .as_deref(),
            Some("snippetBackupChanged"),
        );
        state.lock().unwrap().version = 2;
        assert_eq!(
            client
                .upload(owner.id, Some(&created), ARCHIVE.to_vec(), secret(), None)
                .await
                .unwrap_err()
                .field
                .as_deref(),
            Some("snippetBackupChanged")
        );
        let current = client.list(owner.id).await.unwrap().remove(0);
        let replaced = client
            .upload(owner.id, Some(&current), ARCHIVE.to_vec(), secret(), None)
            .await
            .unwrap();
        assert_eq!(replaced.id, created.id);
        assert_ne!(replaced.updated_at, current.updated_at);
        let state = state.lock().unwrap();
        assert_eq!((state.writes, state.raw_reads), (2, 2));
    });
    listener.abort();
}

#[derive(Default)]
struct Remote {
    version: u32,
    body: String,
    writes: u32,
    raw_reads: u32,
    descriptor: &'static str,
}

fn mock(
    provider: SnippetProvider,
) -> (
    Url,
    Arc<Mutex<Remote>>,
    tauri::async_runtime::JoinHandle<()>,
) {
    let tcp = block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let base = Url::parse(&format!("http://{}/", tcp.local_addr().unwrap())).unwrap();
    let state = Arc::new(Mutex::new(Remote::default()));
    let return_state = state.clone();
    let return_base = base.clone();
    let task = spawn(async move {
        while let Ok((stream, _)) = tcp.accept().await {
            let state = state.clone();
            let base = base.clone();
            let stream = stream.into_std().unwrap();
            spawn_blocking(move || mock_request(provider, stream, &base, state));
        }
    });
    (return_base, return_state, task)
}

fn mock_request(
    provider: SnippetProvider,
    mut stream: TcpStream,
    base: &Url,
    state: Arc<Mutex<Remote>>,
) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut read = BufReader::new(&mut stream);
    let mut request = String::new();
    read.read_line(&mut request).unwrap();
    let mut line = String::new();
    let mut headers = std::collections::HashMap::new();
    loop {
        line.clear();
        if read.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
    }
    let mut bytes = vec![
        0;
        headers
            .get("content-length")
            .map_or(0, |length| length.parse().unwrap())
    ];
    read.read_exact(&mut bytes).unwrap();
    let mut words = request.split_ascii_whitespace();
    let method = words.next().unwrap();
    let url = base.join(words.next().unwrap()).unwrap();
    let raw = url.path() == "/fixture-account/backup1/raw/a1/flclashx-backup.json";
    let mut payload: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    match provider {
        _ if raw => {
            assert!(!headers.contains_key("authorization"));
            assert!(!url.query_pairs().any(|(key, _)| key == "access_token"));
        }
        SnippetProvider::Github => {
            assert_eq!(headers["authorization"], format!("Bearer {TOKEN}"));
            assert!(!url.query_pairs().any(|(key, _)| key == "access_token"));
        }
        SnippetProvider::Gitee if method == "GET" => {
            assert!(
                url.query_pairs()
                    .any(|(key, value)| key == "access_token" && value == TOKEN)
            );
            assert!(!headers.contains_key("authorization"));
        }
        SnippetProvider::Gitee => {
            assert_eq!(
                payload.as_object_mut().unwrap().remove("access_token"),
                Some(json!(TOKEN))
            );
            assert!(!headers.contains_key("authorization"));
        }
    }
    let mut remote = state.lock().unwrap();
    let raw_url = base
        .join("fixture-account/backup1/raw/a1/flclashx-backup.json")
        .unwrap();
    let (status, response) = match (method, url.path()) {
        ("GET", "/user") => (
            "200 OK",
            json!({"id":42,"login":"fixture-account"}).to_string(),
        ),
        ("GET", "/gists") => {
            let page = url.query_pairs().find(|(key, _)| key == "page").unwrap().1;
            let rows = if page == "1" {
                vec![gist(provider, &remote, &raw_url, "foreign", 7, false); 100]
            } else {
                vec![
                    gist(provider, &remote, &raw_url, "public1", 42, true),
                    gist(provider, &remote, &raw_url, "backup1", 42, false),
                    json!({"id":"unrelated","owner":{"id":42},"public":false,"description":"other"}),
                ]
            };
            ("200 OK", json!(rows).to_string())
        }
        ("GET", "/gists/backup1") => (
            "200 OK",
            gist(provider, &remote, &raw_url, "backup1", 42, false).to_string(),
        ),
        ("GET", _) if raw => {
            remote.raw_reads += 1;
            ("200 OK", remote.body.clone())
        }
        ("POST", "/gists") | ("PATCH", "/gists/backup1") => {
            if method == "POST" {
                assert_eq!(payload["public"], false);
            } else {
                assert!(payload.get("public").is_none());
                assert_eq!(headers["if-match"], format!("\"{}\"", remote.version));
            }
            assert_eq!(payload["description"], DESCRIPTION);
            let encrypted = payload["files"][NAME]["content"].as_str().unwrap();
            assert!(!encrypted.contains(std::str::from_utf8(ARCHIVE).unwrap()));
            assert!(!encrypted.contains(PASSWORD));
            assert_eq!(
                serde_json::from_str::<Value>(encrypted).unwrap()["schema"],
                2
            );
            remote.body = encrypted.to_owned();
            remote.writes += 1;
            remote.version += 1;
            (
                if method == "POST" {
                    "201 Created"
                } else {
                    "200 OK"
                },
                gist(provider, &remote, &raw_url, "backup1", 42, false).to_string(),
            )
        }
        _ => panic!("unexpected provider request"),
    };
    let version = remote.version;
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nETag: \"{version}\"\r\nConnection: close\r\n\r\n{response}",
        response.len(),
    )
    .unwrap();
}

fn gist(
    provider: SnippetProvider,
    remote: &Remote,
    raw_url: &Url,
    id: &str,
    owner: u64,
    public: bool,
) -> Value {
    let files = json!({ NAME: { "truncated": true, "raw_url": raw_url.as_str(), "content": remote.descriptor } });
    let files = match provider {
        SnippetProvider::Github => files,
        SnippetProvider::Gitee => json!(files.to_string()),
    };
    json!({
        "id": id,
        "updated_at": format!("2026-01-01T00:00:{:02}Z", remote.version),
        "description": DESCRIPTION,
        "public": public,
        "owner": { "id": owner },
        "files": files,
    })
}
