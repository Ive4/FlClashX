use super::*;

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn live_apply_commits_new_relay_and_rolls_back_a_failed_receipt() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().join("unused-profile"),
        selections: Default::default(),
    });
    let listeners: Vec<_> = (0..3)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let addresses: Vec<_> = listeners
        .iter()
        .map(|listener| listener.local_addr().unwrap())
        .collect();
    let [old, new, rejected] = addresses.as_slice() else {
        unreachable!()
    };
    drop(listeners);
    let document =
        |address: &SocketAddr| format!("mixed-port: {}\nrules: ['MATCH,DIRECT']\n", address.port());
    let (app, window, service) =
        profile_window_with_core(home.path(), core.clone(), dialogs.clone());
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    let config =
        || invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"].clone();
    let imported = write(
        &window,
        1301,
        "profiles",
        json!({
            "kind":"import","items":[{"kind":"text","content":document(old)}]
        }),
    )
    .unwrap();
    let profile = &imported["reply"]["results"][0]["profile"];
    let id = &profile["id"];
    let mut draft = profile["draftRevision"].clone();
    write(
        &window,
        1302,
        "profiles",
        json!({"kind":"setEnabled","ids":[id]}),
    )
    .unwrap();
    let before = config()["savedRevision"].clone();
    let apply = |expected: &Value, revision: &Value| {
        json!({
            "kind":"apply","expected":expected,"revision":revision
        })
    };
    write(&window, 1303, "profiles", apply(&before, &before)).unwrap();
    let start = json!({"kind":"setConnection","running":true});
    write(&window, 1304, "runtime", start.clone()).unwrap();
    drop(tunnel(*old, target));

    let mut save =
        |request, content| {
            let saved = write(&window, request, "profiles", json!({
            "kind":"saveDraft","id":id,"expected":draft,
            "draft":{"format":"yaml","label":"Live fixture","content":content,"resources":[]}
        })).unwrap();
            draft = saved["reply"]["profile"]["draftRevision"].clone();
            config()["savedRevision"].clone()
        };
    let after = save(1305, document(new));
    let approved = write(&window, 1306, "profiles", apply(&before, &after)).unwrap();
    assert_eq!(approved["reply"]["receipt"]["runningRevision"], after);
    assert_eq!(config()["runningRevision"], after);
    drop(tunnel(*new, target));
    assert!(TcpStream::connect(old).is_err());
    assert_eq!(
        write(&window, 1306, "profiles", apply(&before, &after)).unwrap(),
        approved
    );

    let pending = save(1307, document(rejected));
    let sqlite = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    sqlite.execute_batch("CREATE TRIGGER fail_apply BEFORE UPDATE OF applied_revision ON profile_config_versions BEGIN SELECT RAISE(ABORT, 'fixture'); END;").unwrap();
    assert!(write(&window, 1308, "profiles", apply(&after, &pending)).is_err());
    assert_eq!(config()["runningRevision"], after);
    drop(tunnel(*new, target));
    assert!(TcpStream::connect(rejected).is_err());
    sqlite.execute_batch("DROP TRIGGER fail_apply").unwrap();
    drop(sqlite);

    let invalid = save(1309, format!("{}\nmode: bogus", document(rejected)));
    let error = write(&window, 1310, "profiles", apply(&after, &invalid)).unwrap_err();
    assert_eq!(error["code"], "validation_failed");
    assert_eq!(config()["runningRevision"], after);
    drop(tunnel(*new, target));

    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let boot = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(
        boot["state"]["config"]["latestApply"]["savedRevision"],
        after
    );
    assert!(boot["state"]["config"]["runningRevision"].is_null());
    write(&window, 1311, "runtime", start).unwrap();
    drop(tunnel(*new, target));
    block_on(service.shutdown()).unwrap();
    echo.abort();
}
