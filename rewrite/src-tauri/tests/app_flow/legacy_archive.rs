use super::*;

struct BackupRoundTripDialogs(PathBuf);

impl flclash_tauri::ProfileDialogs for BackupRoundTripDialogs {
    fn select_profile_file(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn select_script_file(&self, _: bool) -> Option<PathBuf> {
        Some(self.0.with_extension("js"))
    }

    fn select_backup_export(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn select_identity(&self, _: usize) -> Result<ImportIdentity, SourceAccessError> {
        Err(SourceAccessError::PermissionDenied)
    }
}

#[test]
fn local_export_round_trips_saved_yaml_and_preferences_through_preview() {
    let origin = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let archive = origin.path().join("local-backup.zip");
    let dialogs = Arc::new(BackupRoundTripDialogs(archive.clone()));
    let (_app, window, service) = profile_window(origin.path(), dialogs.clone());
    let yaml = "# saved profile\nrules: ['MATCH,DIRECT']\n";
    let imported = write(
        &window,
        5101,
        "profiles",
        json!({
            "kind":"import","items":[{"kind":"draft","draft":{
                "label":"Saved local YAML","format":"yaml","content":yaml,"resources":[]
            }}],
        }),
    )
    .unwrap();
    let id = &imported["reply"]["results"][0]["profile"]["id"];
    std::fs::write(
        archive.with_extension("js"),
        "function main(input) { return input; }",
    )
    .unwrap();
    let selected = write(
        &window,
        5107,
        "native",
        json!({"kind":"selectScriptFile","saveFor":id}),
    )
    .unwrap();
    write(
        &window,
        5108,
        "profiles",
        json!({
            "kind":"saveScript","id":id,"grant":selected["reply"]["grant"],
            "expected":imported["reply"]["results"][0]["profile"]["draftRevision"],
        }),
    )
    .unwrap();
    let settings = read(&window, "settings", json!({"kind":"get"})).unwrap();
    write(
        &window,
        5102,
        "settings",
        json!({
            "kind":"save","expected":settings["settings"]["revision"],
            "patch":{"appearance":{"theme":"dark"},"network":{
                "subscriptionUserAgent":{"kind":"custom","value":"BackupFixture/1"},
                "overrides":{"mixedPort":41234}
            }},
        }),
    )
    .unwrap();
    let exported = write(&window, 5103, "backup", json!({"kind":"exportLocal"})).unwrap();
    assert_eq!(exported["reply"]["receipt"]["writtenProfiles"], 1);
    assert_eq!(
        exported["reply"]["receipt"]["issues"][0]["field"],
        "backupSettingsOmitted"
    );
    assert!(std::fs::read(&archive).unwrap().starts_with(b"PK\x03\x04"));
    assert_eq!(
        write(&window, 5103, "backup", json!({"kind":"exportLocal"})).unwrap(),
        exported
    );
    block_on(service.shutdown()).unwrap();

    let (_app, restored, service) = profile_window(destination.path(), dialogs);
    let grant = write(&restored, 5104, "native", json!({"kind":"selectFile"})).unwrap();
    let mut action = preview_action(&grant["reply"]["grant"]);
    action["scope"]["settings"] = json!(true);
    let preview = write(&restored, 5105, "backup", action).unwrap()["reply"]["preview"].clone();
    assert_eq!(preview["compatibleProfileIds"], json!([id]));
    write(&restored, 5106, "backup", restore_action(&preview)).unwrap();
    let detail = read(&restored, "profiles", json!({"kind":"detail","id":id})).unwrap();
    assert_eq!(detail["reply"]["detail"]["draft"]["content"], yaml);
    assert_eq!(detail["reply"]["detail"]["savedScriptRevision"], "1");
    let settings = read(&restored, "settings", json!({"kind":"get"})).unwrap();
    assert_eq!(settings["settings"]["appearance"]["theme"], "dark");
    assert_eq!(
        settings["settings"]["network"]["subscriptionUserAgent"]["value"],
        "BackupFixture/1"
    );
    block_on(service.shutdown()).unwrap();
}

#[test]
fn local_export_cancels_cleanly_and_retries_after_a_failed_write() {
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().join("cancelled"),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let export = json!({"kind":"exportLocal"});
    assert_eq!(
        write(&window, 5110, "backup", export.clone()).unwrap()["reply"]["kind"],
        "exportCancelled"
    );
    block_on(service.shutdown()).unwrap();

    let home = tempfile::tempdir().unwrap();
    let target = home.path().join("existing.zip");
    std::fs::create_dir(&target).unwrap();
    let marker = target.join("keep");
    std::fs::write(&marker, "existing data").unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: target.clone(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    assert_eq!(
        write(&window, 5111, "backup", export.clone()).unwrap_err()["field"],
        "backupDestination"
    );
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "existing data");
    std::fs::remove_file(marker).unwrap();
    std::fs::remove_dir(&target).unwrap();
    assert_eq!(
        write(&window, 5112, "backup", export).unwrap()["reply"]["receipt"]["writtenProfiles"],
        0
    );
    assert!(target.is_file());
    block_on(service.shutdown()).unwrap();
}

#[test]
fn selected_archive_previews_remote_and_local_profiles_then_confirms_once() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let database = legacy_database(source.path());
    let plain_id = 9007199254740995_i64;
    let local_id = 9007199254740999_i64;
    let db = rusqlite::Connection::open(&database).unwrap();
    db.execute(
        "INSERT INTO profiles VALUES (?1,'url','Plain subscription','https://example.invalid/plain',NULL,NULL,0,3600000,NULL,1)",
        [plain_id],
    ).unwrap();
    db.execute(
        "INSERT INTO profiles VALUES (?1,'file','Local YAML','',NULL,NULL,0,3600000,NULL,2)",
        [local_id],
    )
    .unwrap();
    db.execute_batch(
        "ALTER TABLE profiles ADD COLUMN script_id INTEGER;
        CREATE TABLE scripts (id INTEGER PRIMARY KEY, label TEXT NOT NULL);
        INSERT INTO scripts VALUES (42, 'Archived script');",
    )
    .unwrap();
    db.execute(
        "UPDATE profiles SET script_id = 42 WHERE id = ?1",
        [local_id],
    )
    .unwrap();
    db.execute(
        "UPDATE profiles SET script_id = 43 WHERE id = ?1",
        [plain_id],
    )
    .unwrap();
    drop(db);
    let plain = b"mixed-port: 17892\nrules: ['MATCH,DIRECT']\n";
    let local = b"# preserved YAML\r\nrules: ['MATCH,DIRECT']\r\n";
    let archive = source.path().join("legacy.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    let settings = br#"{"version":1,"currentProfileId":9007199254740995,"patchClashConfig":{"global-ua":"Isolated/9.1"},"appSettingProps":{"userAgents":["OptInPreset/1.0"],"checkCertificate":false}}"#;
    let backed_up = std::fs::read(&database).unwrap();
    for (name, content) in [
        ("database.sqlite", backed_up.as_slice()),
        ("config.json", settings.as_slice()),
        ("profiles/9007199254740993.yaml", CLASSIC),
        ("profiles/9007199254740997.yaml", CLASSIC),
        ("profiles/9007199254740995.yaml", plain.as_slice()),
        ("profiles/9007199254740999.yaml", local.as_slice()),
        (
            "scripts/42.js",
            b"function main() { throw new Error('explicit invocation'); }".as_slice(),
        ),
        ("scripts/43.js", b"missing database record".as_slice()),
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
    assert_eq!(
        preview["compatibleProfileIds"].as_array().unwrap().len(),
        4,
        "{preview}"
    );
    assert!(
        preview["compatibleProfileIds"]
            .as_array()
            .unwrap()
            .contains(&json!(plain_id.to_string()))
    );
    assert!(
        preview["compatibleProfileIds"]
            .as_array()
            .unwrap()
            .contains(&json!(local_id.to_string()))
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
    assert!(
        !preview["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["field"] == "legacyCertificateConsent")
    );
    let mut unexpected = restore_action(&preview);
    unexpected["request"]["allowUnverifiedSubscriptionTls"] = json!(true);
    assert_eq!(
        write(&window, 1358, "backup", unexpected).unwrap_err()["field"],
        "subscriptionCertificateConsent"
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
        4
    );
    assert_eq!(write(&window, 1323, "backup", restore).unwrap(), completed);
    let db = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    let (stored, enabled): (Vec<u8>, Option<i64>) = db.query_row(
        "SELECT c.original, p.enabled_order FROM profile_cache AS c JOIN profiles AS p ON p.id = c.profile_id WHERE p.id = ?1",
        [plain_id], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(stored, plain);
    let persisted_local: (Vec<u8>, i64, Option<i64>, bool) = db.query_row(
        "SELECT c.original, p.kind, p.enabled_order, p.auto_update FROM profiles AS p JOIN profile_cache AS c ON c.profile_id = p.id WHERE p.id = ?1",
        [local_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).unwrap();
    assert_eq!(persisted_local, (local.to_vec(), 0, None, false));
    for (profile, revision) in [(local_id, json!("1")), (plain_id, Value::Null)] {
        let detail = read(
            &window,
            "profiles",
            json!({"kind":"detail","id":profile.to_string()}),
        )
        .unwrap();
        assert_eq!(detail["reply"]["detail"]["savedScriptRevision"], revision);
    }
    let local_detail = read(
        &window,
        "profiles",
        json!({"kind":"detail","id":local_id.to_string()}),
    )
    .unwrap();
    let draft = &local_detail["reply"]["detail"]["draft"];
    let preview_script = write(
        &window,
        1324,
        "profiles",
        json!({
            "kind":"previewSavedScript", "id":local_id.to_string(),
            "expected":local_detail["reply"]["detail"]["summary"]["draftRevision"], "scriptRevision":"1", "content":draft["content"]
        }),
    )
    .unwrap_err();
    assert_eq!(preview_script["field"], "script");
    let saved = read(&window, "settings", json!({"kind":"get"})).unwrap();
    let network = &saved["settings"]["network"];
    assert_eq!(network["subscriptionCheckCertificate"], true);
    assert_eq!(network["subscriptionUserAgent"], json!({"kind":"default"}));
    assert!(network.get("subscriptionUserAgentPresets").is_none());
    assert_eq!(enabled, Some(0));
    assert_eq!(std::fs::read(&archive).unwrap(), original);
    assert_eq!(std::fs::read(&database).unwrap(), backed_up);
    block_on(service.shutdown()).unwrap();
}

#[test]
fn archive_user_agent_and_presets_are_opt_in_revision_fenced_and_replayed() {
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
        "appSettingProps":{
            "userAgents":["clash-verge/v2.4.2", " LegacyPreset/2.0 ", "LegacyPreset/2.0", "ClashforWindows/0.19.23", "invalid\r\nline", 17, "LegacyPreset/1.0"],
            "customUserAgent":"Superseded/1.0", "checkCertificate":false
        }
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
            .any(|i| i["field"] == "legacyUserAgentPresetsInvalid")
    );
    assert!(
        first["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["field"] == "legacyCertificateConsent")
    );
    assert_eq!(get()["network"]["subscriptionCheckCertificate"], true);
    assert_eq!(get()["revision"], first_revision);
    assert_eq!(get()["network"]["subscriptionUserAgent"], default);
    assert!(
        get()["network"]
            .get("subscriptionUserAgentPresets")
            .is_none()
    );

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
    let kept = get();
    assert_eq!(kept["network"]["subscriptionCheckCertificate"], true);
    let presets = json!(["LegacyPreset/2.0", "LegacyPreset/1.0"]);
    assert_ne!(kept["revision"], local["revision"]);
    assert_eq!(
        kept["network"]["subscriptionUserAgent"],
        custom("Destination/1.0")
    );
    assert_eq!(kept["network"]["subscriptionUserAgentPresets"], presets);

    change(1367, default);
    let before = get();
    let selected = prepare(1368);
    let mut restore = restore_action(&selected);
    restore["request"]["allowUnverifiedSubscriptionTls"] = json!(true);
    let result = write(&window, 1370, "backup", restore.clone()).unwrap();
    let restored = get();
    assert_eq!(restored["network"]["subscriptionCheckCertificate"], false);
    assert_ne!(restored["revision"], before["revision"]);
    assert_eq!(
        restored["network"]["subscriptionUserAgent"],
        custom("LegacyAgent/4.2")
    );
    assert_eq!(restored["network"]["subscriptionUserAgentPresets"], presets);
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
            .any(|i| i["field"] == "legacyUserAgentPresetsInvalid")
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
fn legacy_archive_restores_appearance_without_overwriting_explicit_theme() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let archive = source.path().join("appearance.zip");
    let backup = |theme| {
        let config = serde_json::to_vec(&json!({
            "version":1, "themeProps":{"themeMode":theme}
        }))
        .unwrap();
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("config.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&config).unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        std::fs::write(&archive, &bytes).unwrap();
        bytes
    };
    let dialogs = Arc::new(TestDialogs {
        path: archive.clone(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs.clone());
    let prepare = |id| {
        let grant = write(&window, id, "native", json!({"kind":"selectFile"})).unwrap();
        let mut action = preview_action(&grant["reply"]["grant"]);
        action["scope"] = json!({"profiles":false,"settings":true,"applicationRules":false});
        write(&window, id + 1, "backup", action).unwrap()["reply"]["preview"].clone()
    };
    let settings = || read(&window, "settings", json!({"kind":"get"})).unwrap()["settings"].clone();
    let has_issue = |result: &Value, field: &str| {
        result["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["field"] == field)
    };
    assert!(settings()["appearance"]["theme"].is_null());
    backup("sepia");
    let invalid = prepare(4750);
    assert!(has_issue(&invalid, "legacyThemeInvalid"));
    write(&window, 4752, "backup", restore_action(&invalid)).unwrap();
    assert!(settings()["appearance"]["theme"].is_null());

    let dark = backup("dark");
    let preview = prepare(4753);
    assert!(has_issue(&preview, "legacyThemeAvailable"));
    assert!(settings()["appearance"]["theme"].is_null());
    let payload = restore_action(&preview);
    let restored = write(&window, 4755, "backup", payload.clone()).unwrap();
    assert!(has_issue(
        &restored["reply"]["receipt"],
        "legacyThemeRestored"
    ));
    assert_eq!(write(&window, 4755, "backup", payload).unwrap(), restored);
    assert_eq!(settings()["appearance"]["theme"], "dark");
    assert_eq!(std::fs::read(&archive).unwrap(), dark);

    backup("light");
    let stale = prepare(4756);
    write(&window, 4758, "settings", json!({
        "kind":"save","expected":settings()["revision"],"patch":{"appearance":{"theme":"system"}}
    }))
    .unwrap();
    assert_eq!(
        write(&window, 4759, "backup", restore_action(&stale)).unwrap_err()["field"],
        "previewId"
    );
    let before = settings();
    let preview = prepare(4760);
    assert!(has_issue(&preview, "legacyThemeExisting"));
    let kept = write(&window, 4762, "backup", restore_action(&preview)).unwrap();
    assert!(has_issue(&kept["reply"]["receipt"], "legacyThemeExisting"));
    assert_eq!(settings(), before);
    assert_eq!(settings()["appearance"]["theme"], "system");
    block_on(service.shutdown()).unwrap();
    drop(window);
    drop(_app);
    drop(service);
    let (_app, reopened, service) = profile_window(home.path(), dialogs);
    assert_eq!(
        read(&reopened, "settings", json!({"kind":"get"})).unwrap()["settings"]["appearance"]["theme"],
        "system"
    );
    block_on(service.shutdown()).unwrap();
}

#[test]
fn settings_only_archive_restores_the_legacy_single_preset_without_selecting_it() {
    let home = tempfile::tempdir().unwrap();
    rusqlite::Connection::open(home.path().join("profiles.sqlite3"))
        .unwrap()
        .execute_batch(
            "CREATE TABLE subscription_settings (
                singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                revision INTEGER NOT NULL,
                user_agent TEXT,
                toggle_connection_shortcut TEXT
            );
            INSERT INTO subscription_settings (singleton, revision) VALUES (1, 12);",
        )
        .unwrap();
    let source = tempfile::tempdir().unwrap();
    let archive = source.path().join("settings-only.zip");
    let write_archive = |config: &[u8]| {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        zip.start_file("config.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(config).unwrap();
        zip.finish().unwrap();
    };
    write_archive(br#"{"version":1,"appSettingProps":{"customUserAgent":"SinglePreset/1.0"}}"#);

    let dialogs = Arc::new(TestDialogs {
        path: archive.clone(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window(home.path(), dialogs);
    let prepare = |id| {
        let grant = write(&window, id, "native", json!({"kind":"selectFile"})).unwrap();
        let mut action = preview_action(&grant["reply"]["grant"]);
        action["scope"] = json!({"profiles":false,"settings":true,"applicationRules":false});
        write(&window, id + 1, "backup", action).unwrap()["reply"]["preview"].clone()
    };
    let settings = || read(&window, "settings", json!({"kind":"get"})).unwrap()["settings"].clone();
    assert_eq!(settings()["revision"], "12");
    let preview = prepare(1390);
    assert_eq!(preview["issues"][0]["field"], "legacyUserAgentMissing");
    let receipt = write(&window, 1392, "backup", restore_action(&preview)).unwrap();
    assert_eq!(
        receipt["reply"]["receipt"]["issues"][0]["field"],
        "legacyUserAgentMissing"
    );
    assert_eq!(
        settings()["network"]["subscriptionUserAgent"],
        json!({"kind":"default"})
    );
    assert_eq!(
        settings()["network"]["subscriptionUserAgentPresets"],
        json!(["SinglePreset/1.0"])
    );

    let long_preset = "A".repeat(512);
    write_archive(
        &serde_json::to_vec(&json!({"version":1,"appSettingProps":{
            "userAgents":["NextPreset/2.0","SinglePreset/1.0",long_preset],
        }}))
        .unwrap(),
    );
    write(&window, 1395, "backup", restore_action(&prepare(1393))).unwrap();
    let merged = settings();
    assert_eq!(merged["revision"], "14");
    assert_eq!(
        merged["network"]["subscriptionUserAgentPresets"],
        json!(["SinglePreset/1.0", "NextPreset/2.0", long_preset])
    );
    write(&window, 1398, "backup", restore_action(&prepare(1396))).unwrap();
    assert_eq!(settings(), merged);
    write(
        &window,
        1399,
        "settings",
        json!({"kind":"save",
            "expected":merged["revision"],
            "patch":{"network":{"subscriptionUserAgent":{"kind":"custom","value":long_preset}}},
        }),
    )
    .unwrap();
    assert_eq!(
        settings()["network"]["subscriptionUserAgent"]["value"],
        long_preset
    );
    block_on(service.shutdown()).unwrap();
}
