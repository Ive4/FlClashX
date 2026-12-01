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
    let settings = br#"{"version":1,"currentProfileId":9007199254740995}"#;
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
    assert_eq!(enabled, Some(0));
    assert_eq!(std::fs::read(&archive).unwrap(), original);
    assert_eq!(std::fs::read(&database).unwrap(), backed_up);
    block_on(service.shutdown()).unwrap();
}
