use super::*;
use rusqlite::{Connection, params};
use std::{path::Path, time::Instant};
use tokio::sync::{mpsc as async_mpsc, oneshot};

struct Request {
    path: String,
    user_agent: String,
    respond: oneshot::Sender<(u16, &'static [u8])>,
}

struct Server {
    url: String,
    requests: async_mpsc::UnboundedReceiver<Request>,
    task: tauri::async_runtime::JoinHandle<()>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let (send, requests) = async_mpsc::unbounded_channel();
        let task = spawn(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    header.push(stream.read_u8().await.unwrap());
                }
                let headers = String::from_utf8(header).unwrap();
                let path = headers.split_whitespace().nth(1).unwrap().into();
                let user_agent = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
                    .unwrap()
                    .1
                    .trim()
                    .to_owned();
                let (respond, response) = oneshot::channel();
                send.send(Request {
                    path,
                    user_agent,
                    respond,
                })
                .unwrap();
                let (code, body) = response.await.unwrap();
                let header = format!(
                    "HTTP/1.1 {code} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(header.as_bytes()).await.unwrap();
                stream.write_all(body).await.unwrap();
            }
        });
        Self {
            url,
            requests,
            task,
        }
    }

    async fn next(&mut self, path: &str) -> oneshot::Sender<(u16, &'static [u8])> {
        self.next_with_agent(path, "FlClashX").await
    }

    async fn next_with_agent(
        &mut self,
        path: &str,
        agent: &str,
    ) -> oneshot::Sender<(u16, &'static [u8])> {
        let request = eventually(|| self.requests.try_recv().ok()).await;
        assert_eq!(request.path, path);
        assert_eq!(request.user_agent, agent);
        request.respond
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn eventually<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "scheduler did not reach the expected state"
        );
        tokio::task::yield_now().await;
    }
}

fn open(home: &Path, safe_mode: bool) -> DesktopService {
    DesktopService::open(home.join("unused-core.exe"), home.into(), safe_mode).unwrap()
}

async fn database(home: &Path) -> Connection {
    let service = open(home, false);
    service.shutdown().await.unwrap();
    drop(service);
    Connection::open(home.join("profiles.sqlite3")).unwrap()
}

fn remote(db: &Connection, server: &Server, id: i64, enabled: bool, automatic: bool, elapsed: i64) {
    db.execute(
        "INSERT INTO profiles(id,position,enabled_order,label,kind,url,auto_update,interval_seconds,last_success)
         VALUES(?1,?1,?2,?1,1,?3,?4,3600,unixepoch()-?5)",
        params![id, enabled.then_some(id), format!("{}/{id}", server.url), automatic, elapsed],
    ).unwrap();
}

fn attempts(db: &Connection, id: i64) -> i64 {
    db.query_row(
        "SELECT refresh_attempt FROM profiles WHERE id=?1",
        [id],
        |r| r.get(0),
    )
    .unwrap()
}

async fn finished(db: &Connection, id: i64) {
    eventually(|| {
        db.query_row(
            "SELECT refresh_attempt>0 AND refresh_owner IS NULL FROM profiles WHERE id=?1",
            [id],
            |r| r.get::<_, bool>(0),
        )
        .unwrap()
        .then_some(())
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn startup_recovers_enabled_missing_and_only_polls_elapsed_automatic_sources_every_twenty_minutes()
 {
    let home = tempfile::tempdir().unwrap();
    let db = database(home.path()).await;
    let mut server = Server::start();
    remote(&db, &server, 1, true, false, 0);
    remote(&db, &server, 2, false, true, 3601);
    remote(&db, &server, 3, false, true, 0);
    remote(&db, &server, 4, false, false, 3601);
    let key = TestSecret::new(CLASSIC_IDENTITY);
    db.execute(
        "UPDATE profiles SET age_credential=?1 WHERE id=1",
        [serde_json::to_string(&key.reference).unwrap()],
    )
    .unwrap();
    let service = open(home.path(), false);
    let response = server.next("/1").await;
    let background = service.background();
    for _ in 0..2 {
        let session = background
            .attach(AttachRequest {
                expected: background.status().window,
                client_id: Uuid::new_v4(),
            })
            .unwrap();
        background.detach(session.window, true);
    }
    let stop = serde_json::from_value(json!({"requestId":Uuid::new_v4(),"action":{"kind":"runtime","action":{"kind":"setConnection","running":false}}})).unwrap();
    service.write(stop).await.unwrap();
    response.send((200, CLASSIC)).unwrap();
    finished(&db, 1).await;
    let saved = db
        .query_row(
            "SELECT saved_revision FROM profile_config_versions",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        .to_string();
    let apply = serde_json::from_value(json!({"requestId":Uuid::new_v4(),"action":{"kind":"profiles","action":{"kind":"apply","expected":saved,"revision":saved}}})).unwrap();
    service.write(apply).await.unwrap();
    let setting = serde_json::from_value(json!({"requestId":Uuid::new_v4(),"action":{
        "kind":"settings","action":{"kind":"save","expected":"1","patch":{"network":{
            "subscriptionUserAgent":{"kind":"custom","value":"Scheduler/1"}}}}}}))
    .unwrap();
    service.write(setting).await.unwrap();
    tokio::time::advance(Duration::from_secs(1199)).await;
    assert_eq!(attempts(&db, 2), 0);
    tokio::time::advance(Duration::from_secs(1)).await;
    server
        .next_with_agent("/2", "Scheduler/1")
        .await
        .send((200, b"mode: rule\n"))
        .unwrap();
    finished(&db, 2).await;
    let list = serde_json::from_value(json!({"kind":"profiles","query":{"kind":"list"}})).unwrap();
    let listed = serde_json::to_value(service.read(list).await.unwrap()).unwrap();
    let expected = listed["reply"]["list"]["subscriptionSchedules"].as_array().unwrap()
        .iter().find(|entry| entry["id"] == "1").unwrap();
    assert_eq!(expected["autoUpdate"], false);
    let schedule = serde_json::from_value(json!({"requestId":Uuid::new_v4(),"action":{
        "kind":"profiles","action":{"kind":"saveSubscriptionSchedule","expected":expected,
        "autoUpdate":true,"intervalSeconds":"2700"}}})).unwrap();
    let scheduled = serde_json::to_value(service.write(schedule).await.unwrap()).unwrap();
    assert_eq!(scheduled["reply"]["schedule"]["intervalSeconds"], "2700");
    let revisions = service.snapshot().await.unwrap().state.config;
    assert_eq!(revisions.saved_revision.as_ref().map(|revision| revision.0.as_str()), Some(saved.as_str()));
    db.execute("UPDATE profiles SET last_success=0 WHERE id=1", []).unwrap();
    for (code, body, field) in [(503, &[][..], None), (200, HYBRID, Some("ageCredential"))] {
        tokio::time::sleep(Duration::from_millis(1)).await;
        if code == 200 {
            tokio::time::advance(Duration::from_secs(1199)).await;
            tokio::time::sleep(Duration::from_millis(1)).await;
            assert_eq!(
                attempts(&db, 1),
                2,
                "failed source retried before a full interval elapsed"
            );
            tokio::time::advance(Duration::from_secs(1)).await;
        } else {
            tokio::time::advance(Duration::from_secs(1200)).await;
        }
        let response = server.next_with_agent("/1", "Scheduler/1").await;
        if code == 503 {
            tokio::time::advance(Duration::from_secs(3600)).await;
        }
        response.send((code, body)).unwrap();
        finished(&db, 1).await;
        let error: String = db
            .query_row("SELECT last_error FROM profiles WHERE id=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let error: AppError = serde_json::from_str(&error).unwrap();
        if let Some(field) = field {
            assert_eq!(error.field.as_deref(), Some(field));
        } else {
            assert_eq!(error.code, ErrorCode::NetworkUnavailable);
        }
    }
    drop(key);
    tokio::time::sleep(Duration::from_millis(1)).await;
    tokio::time::advance(Duration::from_secs(1200)).await;
    server
        .next_with_agent("/1", "Scheduler/1")
        .await
        .send((200, CLASSIC))
        .unwrap();
    finished(&db, 1).await;
    let (error, original, applied): (String, Vec<u8>, Vec<u8>) = db.query_row(
        "SELECT last_error, c.original, a.original FROM profiles p JOIN current_profile_cache c ON c.profile_id=p.id JOIN profile_applied_sources a ON a.id=p.id WHERE p.id=1",
        [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).unwrap();
    assert_eq!(
        serde_json::from_str::<AppError>(&error)
            .unwrap()
            .field
            .as_deref(),
        Some("ageCredential")
    );
    assert_eq!(original, CLASSIC);
    assert_eq!(applied, CLASSIC);
    assert_eq!([1, 2, 3, 4].map(|id| attempts(&db, id)), [4, 1, 0, 0]);
    service.shutdown().await.unwrap();
}

#[test]
fn confirmed_migration_starts_only_the_enabled_missing_download_through_tauri() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let mut server = Server::start();
    let path = legacy_database(source.path());
    let legacy = Connection::open(&path).unwrap();
    legacy
        .execute("UPDATE profiles SET url=?1 || '/' || id", [&server.url])
        .unwrap();
    drop(legacy);
    std::fs::remove_file(source.path().join("profiles/9007199254740993.yaml")).unwrap();
    let dialogs = Arc::new(TestDialogs {
        path,
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let saved = read(&window, "settings", json!({"kind":"get"})).unwrap();
    write(
        &window,
        869,
        "settings",
        json!({"kind":"save","expected":saved["settings"]["revision"],"patch":{
        "network":{"subscriptionUserAgent":{"kind":"custom","value":"Migration/2"}}}}),
    )
    .unwrap();
    let pick = write(&window, 870, "native", json!({"kind":"selectFile"})).unwrap();
    let preview = write(
        &window,
        871,
        "backup",
        preview_action(&pick["reply"]["grant"]),
    )
    .unwrap();
    let action = restore_action(&preview["reply"]["preview"]);
    let restored = write(&window, 872, "backup", action.clone()).unwrap();
    let _identity = migrated_identity(home.path());
    let response = block_on(server.next_with_agent("/9007199254740993", "Migration/2"));
    assert_eq!(write(&window, 872, "backup", action).unwrap(), restored);
    response.send((200, CLASSIC)).unwrap();
    let db = Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    block_on(finished(&db, 9007199254740993));
    assert_eq!(attempts(&db, 9007199254740997), 0);
    let (original, applied): (Vec<u8>, Option<i64>) = db.query_row(
        "SELECT original, applied_revision FROM current_profile_cache CROSS JOIN profile_config_versions WHERE profile_id=9007199254740993",
        [], |r| Ok((r.get(0)?,r.get(1)?)),
    ).unwrap();
    assert_eq!(original, CLASSIC);
    assert_eq!(applied, None);
    block_on(service.shutdown()).unwrap();
}

#[tokio::test(start_paused = true)]
async fn reopen_recovers_enabled_manual_only_source_after_the_previous_hosts_download_finishes() {
    let home = tempfile::tempdir().unwrap();
    let db = database(home.path()).await;
    let mut server = Server::start();
    remote(&db, &server, 1, true, false, 0);
    remote(&db, &server, 2, true, false, 0);
    let first = open(home.path(), false);
    let old = server.next("/1").await;
    first.shutdown().await.unwrap();
    drop(first);
    let reopened = open(home.path(), false);
    eventually(|| (attempts(&db, 2) == 1).then_some(())).await;
    assert_eq!(attempts(&db, 1), 1);
    old.send((200, b"mode: global\n")).unwrap();
    finished(&db, 1).await;
    server
        .next("/2")
        .await
        .send((200, b"mode: rule\n"))
        .unwrap();
    finished(&db, 2).await;
    tokio::time::sleep(Duration::from_millis(1)).await;
    tokio::time::advance(Duration::from_secs(5)).await;
    server
        .next("/1")
        .await
        .send((200, b"mode: rule\n"))
        .unwrap();
    finished(&db, 1).await;
    let original: Vec<u8> = db
        .query_row(
            "SELECT original FROM current_profile_cache WHERE profile_id=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(original, b"mode: rule\n");
    assert_eq!(attempts(&db, 2), 1);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn diagnostic_mode_and_explicit_exit_discard_inflight_download_and_release_only_its_claim() {
    for exit in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let db = database(home.path()).await;
        let mut server = Server::start();
        remote(&db, &server, 1, true, false, 0);
        remote(&db, &server, 2, true, false, 0);
        let safe = open(home.path(), true);
        safe.shutdown().await.unwrap();
        drop(safe);
        assert_eq!(attempts(&db, 1), 0);
        std::fs::write(home.path().join("profile.yaml"), "mode: rule").unwrap();
        let service = open(home.path(), false);
        let response = server.next("/1").await;
        let action = if exit {
            json!({"kind":"native","action":{"kind":"exit"}})
        } else {
            json!({"kind":"runtime","action":{"kind":"setConnection","running":true}})
        };
        let request =
            serde_json::from_value(json!({"requestId":Uuid::new_v4(),"action":action})).unwrap();
        let result = tokio::time::timeout(WAIT, service.write(request))
            .await
            .unwrap();
        assert_eq!(result.is_ok(), exit);
        response.send((200, b"mode: rule\n")).unwrap();
        finished(&db, 1).await;
        assert_eq!(attempts(&db, 2), 0);
        assert_eq!(
            db.query_row("SELECT count(*) FROM profile_cache", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        service.shutdown().await.unwrap();
        drop(service);
        let reopened = open(home.path(), false);
        server
            .next("/1")
            .await
            .send((200, b"mode: rule\n"))
            .unwrap();
        server
            .next("/2")
            .await
            .send((200, b"mode: rule\n"))
            .unwrap();
        finished(&db, 2).await;
        reopened.shutdown().await.unwrap();
    }
}
