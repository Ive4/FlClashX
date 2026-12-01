use super::*;

#[test]
fn selected_archive_previews_plain_and_age_caches_then_confirms_once() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let database = legacy_database(source.path());
    let plain_id = 9007199254740995_i64;
    let db = rusqlite::Connection::open(&database).unwrap();
    db.execute(
        "INSERT INTO profiles VALUES (?1,'url','Plain subscription','https://example.invalid/plain',NULL,NULL,0,3600000,NULL,1)",
        [plain_id],
    ).unwrap();
    drop(db);
    let plain = b"mixed-port: 17892\nrules: ['MATCH,DIRECT']\n";
    let archive = source.path().join("legacy.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    let settings = br#"{"version":1,"currentProfileId":9007199254740995,"patchClashConfig":{"global-ua":"Isolated/9.1"}}"#;
    let backed_up = std::fs::read(&database).unwrap();
    for (name, content) in [
        ("database.sqlite", backed_up.as_slice()),
        ("config.json", settings.as_slice()),
        ("profiles/9007199254740993.yaml", CLASSIC),
        ("profiles/9007199254740997.yaml", CLASSIC),
        ("profiles/9007199254740995.yaml", plain.as_slice()),
        (
            "scripts/42.js",
            b"function main(c) { return c; }".as_slice(),
        ),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
    let original = std::fs::read(&archive).unwrap();

    let dialogs = Arc::new(TestDialogs {
        path: archive.clone(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let grant = write(&window, 1321, "native", json!({"kind":"selectFile"})).unwrap();
    let preview = write(
        &window,
        1322,
        "backup",
        preview_action(&grant["reply"]["grant"]),
    )
    .unwrap()["reply"]["preview"]
        .clone();
    assert_eq!(preview["compatibleProfileIds"].as_array().unwrap().len(), 3);
    assert!(
        preview["compatibleProfileIds"]
            .as_array()
            .unwrap()
            .contains(&json!(plain_id.to_string()))
    );
    assert!(
        preview["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["field"] == "legacyScripts")
    );
    assert!(
        read(&window, "profiles", json!({"kind":"list"})).unwrap()["reply"]["list"]["profiles"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let restore = restore_action(&preview);
    let completed = write(&window, 1323, "backup", restore.clone()).unwrap();
    assert!(
        completed["reply"]["receipt"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["field"] == "legacyScripts")
    );
    assert_eq!(
        completed["reply"]["receipt"]["restoredProfileIds"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(write(&window, 1323, "backup", restore).unwrap(), completed);
    let db = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    let (stored, enabled): (Vec<u8>, Option<i64>) = db.query_row(
        "SELECT c.original, p.enabled_order FROM profile_cache AS c JOIN profiles AS p ON p.id = c.profile_id WHERE p.id = ?1",
        [plain_id], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(stored, plain);
    assert_eq!(
        read(&window, "settings", json!({"kind":"get"})).unwrap()["settings"]["network"]["subscriptionUserAgent"],
        json!({"kind":"default"})
    );
    assert_eq!(enabled, Some(0));
    assert_eq!(std::fs::read(&archive).unwrap(), original);
    assert_eq!(std::fs::read(&database).unwrap(), backed_up);
    block_on(service.shutdown()).unwrap();
}

#[test]
fn archive_user_agent_is_opt_in_revision_fenced_and_replayed() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let database = legacy_database(source.path());
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute_batch("PRAGMA user_version=97")
        .unwrap();
    let archive = source.path().join("legacy-settings.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    let backed_up = std::fs::read(&database).unwrap();
    let config = br#"{
        "version":1,
        "patchClashConfig":{"global-ua":"  LegacyAgent/4.2  "},
        "appSettingProps":{"userAgents":["clash-verge/v2.4.2", "LegacyPreset/2.0"]}
    }"#;
    for (name, content) in [
        ("database.sqlite", backed_up.as_slice()),
        ("config.json", config.as_slice()),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();

    let dialogs = Arc::new(TestDialogs {
        path: archive,
        selections: Default::default(),
    });
    let (app, window, service) = profile_window(home.path(), dialogs.clone());
    let settings = |window: &WebviewWindow<MockRuntime>| {
        read(window, "settings", json!({"kind":"get"})).unwrap()["settings"].clone()
    };
    let custom = |value| json!({"kind":"custom","value":value});
    let default = json!({"kind":"default"});
    let get = || settings(&window);
    let prepare = |id| {
        let grant = write(&window, id, "native", json!({"kind":"selectFile"})).unwrap();
        let mut action = preview_action(&grant["reply"]["grant"]);
        action["scope"] = json!({"profiles":false,"settings":true,"applicationRules":false});
        write(&window, id + 1, "backup", action).unwrap()["reply"]["preview"].clone()
    };
    let change = |id, value| {
        write(
            &window,
            id,
            "settings",
            json!({
                "kind":"save","expected":get()["revision"],
                "patch":{"network":{"subscriptionUserAgent":value}}
            }),
        )
        .unwrap();
    };
    let first_revision = get()["revision"].clone();
    let first = prepare(1360);
    assert!(first["compatibleProfileIds"].as_array().unwrap().is_empty());
    assert!(
        first["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["field"] == "legacyUserAgentPresets")
    );
    assert_eq!(get()["revision"], first_revision);
    assert_eq!(get()["network"]["subscriptionUserAgent"], default);

    change(1362, custom("Destination/1.0"));
    let local = get();
    assert_eq!(
        write(&window, 1363, "backup", restore_action(&first)).unwrap_err()["field"],
        "previewId"
    );
    let kept = prepare(1364);
    let receipt = write(&window, 1366, "backup", restore_action(&kept)).unwrap();
    assert!(
        receipt["reply"]["receipt"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["field"] == "legacyUserAgentExisting")
    );
    assert_eq!(get(), local);

    change(1367, default);
    let before = get();
    let selected = prepare(1368);
    let restore = restore_action(&selected);
    let result = write(&window, 1370, "backup", restore.clone()).unwrap();
    let restored = get();
    assert_ne!(restored["revision"], before["revision"]);
    assert_eq!(
        restored["network"]["subscriptionUserAgent"],
        custom("LegacyAgent/4.2")
    );
    assert!(
        result["reply"]["receipt"]["restoredProfileIds"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        result["reply"]["receipt"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["field"] == "legacyUserAgentPresets")
    );
    assert_eq!(
        write(&window, 1370, "backup", restore.clone()).unwrap(),
        result
    );
    assert_eq!(get(), restored);
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));

    let (_app, window, service) = profile_window(home.path(), dialogs);
    assert_eq!(settings(&window), restored);
    assert_eq!(write(&window, 1370, "backup", restore).unwrap(), result);

    use std::io::{BufRead, BufReader};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://{}/restored-settings",
        listener.local_addr().unwrap()
    );
    let origin = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let agent = BufReader::new(&stream)
            .lines()
            .map(Result::unwrap)
            .take_while(|line| !line.is_empty())
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("User-Agent")
                    .then(|| value.trim().to_owned())
            })
            .unwrap();
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nmode: rule",
            )
            .unwrap();
        agent
    });
    let imported = write(
        &window,
        1371,
        "profiles",
        json!({
            "kind":"import","items":[{"kind":"url","url":url}]
        }),
    )
    .unwrap();
    assert!(imported["reply"]["results"][0]["profile"]["id"].is_string());
    assert_eq!(origin.join().unwrap(), "LegacyAgent/4.2");
    block_on(service.shutdown()).unwrap();
}

#[test]
fn selecting_settings_alone_requires_an_archive() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: legacy_database(source.path()),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let grant = write(&window, 1372, "native", json!({"kind":"selectFile"})).unwrap();
    let mut action = preview_action(&grant["reply"]["grant"]);
    action["scope"] = json!({"profiles":false,"settings":true,"applicationRules":false});
    assert_eq!(
        write(&window, 1373, "backup", action).unwrap_err()["field"],
        "legacySettingsArchive"
    );
    assert_eq!(
        write(
            &window,
            1374,
            "backup",
            preview_action(&grant["reply"]["grant"])
        )
        .unwrap()["reply"]["preview"]["compatibleProfileIds"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    block_on(service.shutdown()).unwrap();
}

#[test]
fn settings_only_archive_without_agent_reports_the_preserved_default() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let archive = source.path().join("settings-only.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file("config.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(br#"{"version":1}"#).unwrap();
    zip.finish().unwrap();

    let dialogs = Arc::new(TestDialogs {
        path: archive,
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let grant = write(&window, 1390, "native", json!({"kind":"selectFile"})).unwrap();
    let mut action = preview_action(&grant["reply"]["grant"]);
    action["scope"] = json!({"profiles":false,"settings":true,"applicationRules":false});
    let preview = write(&window, 1391, "backup", action).unwrap()["reply"]["preview"].clone();
    assert_eq!(preview["issues"][0]["field"], "legacyUserAgentMissing");
    let receipt = write(&window, 1392, "backup", restore_action(&preview)).unwrap();
    assert_eq!(
        receipt["reply"]["receipt"]["issues"][0]["field"],
        "legacyUserAgentMissing"
    );
    assert_eq!(
        read(&window, "settings", json!({"kind":"get"})).unwrap()["settings"]["network"]["subscriptionUserAgent"],
        json!({"kind":"default"})
    );
    block_on(service.shutdown()).unwrap();
}
