use flclash_config_data::{
    Download, DownloadRequest, DownloadSettings, GrantedFile, ImportIdentity, LegacyAgeMigration,
    LegacyArchive, ProfileCodec, ProfileIo, ProfileStore, RefreshStatus, SourceAccessError,
    SourceKind,
};
use flclash_contracts::backup::{
    ApplicationRuleSyncMode, ConflictPolicy, RestorePreviewId, RestoreRequest, RestoreScope,
};
use flclash_contracts::model::{
    CredentialRef, ErrorCode, FileGrant, ProfileId, ProfileRevision, RequestId,
};
use rusqlite::{Connection, params};
use std::{
    collections::HashMap,
    fs,
    io::{Cursor, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::{TempDir, tempdir};
use url::Url;
use zeroize::Zeroizing;

const CLASSIC: &[u8] = include_bytes!("../../../../core/profile-codec/tests/fixtures/age/classic.age.armor");
const HYBRID: &[u8] = include_bytes!("../../../../core/profile-codec/tests/fixtures/age/hybrid.age.armor");
const CLASSIC_KEY: &str = include_str!("../../../../core/profile-codec/tests/fixtures/age/classic.key");
const HYBRID_KEY: &str = include_str!("../../../../core/profile-codec/tests/fixtures/age/hybrid.key");
const CLASSIC_ID: i64 = 9_007_199_254_740_993;
const HYBRID_ID: i64 = 9_007_199_254_740_997;
const SCHEMA_V23: &str = r#"
    PRAGMA user_version = 23;
    CREATE TABLE profiles (
        id INTEGER NOT NULL PRIMARY KEY,
        type TEXT NOT NULL,
        label TEXT NOT NULL,
        current_group_name TEXT,
        url TEXT NOT NULL,
        age_secret_key TEXT,
        last_update_date INTEGER,
        extend_type TEXT NOT NULL,
        script_id INTEGER,
        match_target TEXT,
        exit_targets TEXT NOT NULL DEFAULT '{}',
        auto_update_duration_millis INTEGER NOT NULL,
        subscription_info TEXT,
        auto_update INTEGER NOT NULL CHECK ("auto_update" IN (0, 1)),
        selected_map TEXT NOT NULL,
        unfold_set TEXT NOT NULL,
        "order" INTEGER,
        overrides TEXT
    );
"#;

#[derive(Default)]
struct Vault {
    entries: HashMap<CredentialRef, Zeroizing<String>>,
    writes: u8,
    fail_at: Option<u8>,
}

#[derive(Default)]
struct FixtureIo(Mutex<Vault>);

impl ProfileIo for FixtureIo {
    fn download_settings(&self, _: &Url) -> Result<DownloadSettings, SourceAccessError> {
        Ok(DownloadSettings::direct("legacy migration test".into()))
    }

    fn download(&self, request: DownloadRequest<'_>) -> Result<Download, SourceAccessError> {
        assert!(request.url.username().is_empty() && request.url.password().is_none());
        let bytes = match request.url.host_str() {
            Some("classic.example.invalid") => {
                assert_eq!(
                    request.authorization,
                    Some("Basic Zml4dHVyZTpsZWdhY3ktcGFzc3dvcmQ=")
                );
                CLASSIC
            }
            Some("hybrid.example.invalid") => HYBRID,
            _ => panic!("unexpected fixture download"),
        };
        Ok(Download {
            body: Box::new(Cursor::new(bytes)),
            disposition: None,
            subscription_userinfo: None,
            profile_title: None,
        })
    }

    fn open_grant(&self, _: &FileGrant) -> Result<GrantedFile, SourceAccessError> {
        Err(SourceAccessError::PermissionDenied)
    }

    fn age_identity(&self, id: &CredentialRef) -> Result<Zeroizing<String>, SourceAccessError> {
        self.resolve_credential(id)
    }

    fn store_credential(&self, value: &str) -> Result<CredentialRef, SourceAccessError> {
        let mut vault = self.0.lock().unwrap();
        vault.writes += 1;
        if vault.fail_at == Some(vault.writes) {
            return Err(SourceAccessError::Unavailable);
        }
        let reference = CredentialRef(request(vault.writes).0);
        vault
            .entries
            .insert(reference.clone(), Zeroizing::new(value.to_owned()));
        Ok(reference)
    }

    fn resolve_credential(
        &self,
        id: &CredentialRef,
    ) -> Result<Zeroizing<String>, SourceAccessError> {
        self.0
            .lock()
            .unwrap()
            .entries
            .get(id)
            .cloned()
            .ok_or(SourceAccessError::PermissionDenied)
    }

    fn discard_credential(&self, id: &CredentialRef) {
        self.0.lock().unwrap().entries.remove(id);
    }
}

fn request(n: u8) -> RequestId {
    serde_json::from_str(&format!("\"00000000-0000-0000-0000-0000000000{n:02x}\"")).unwrap()
}

fn id(n: i64) -> ProfileId {
    ProfileId(n.to_string())
}

fn store(path: &Path, io: &Arc<FixtureIo>) -> ProfileStore {
    ProfileStore::open(path, io.clone(), codec()).unwrap()
}

fn codec() -> ProfileCodec {
    ProfileCodec::new(
        flclash_profile_codec::parse,
        flclash_profile_codec::decrypt_bytes,
        flclash_profile_codec::links::decode_many,
    )
}

struct Legacy(TempDir);

impl Legacy {
    fn new() -> (Self, Connection) {
        Self::with_schema(SCHEMA_V23)
    }

    fn with_schema(schema: &str) -> (Self, Connection) {
        let directory = tempdir().unwrap();
        fs::create_dir(directory.path().join("profiles")).unwrap();
        let db = Connection::open(directory.path().join("database.sqlite")).unwrap();
        db.execute_batch(schema).unwrap();
        (Self(directory), db)
    }

    fn put(
        &self,
        db: &Connection,
        id: i64,
        label: &str,
        url: &str,
        key: Option<&str>,
        cache: Option<&[u8]>,
        order: i64,
    ) {
        db.execute(
            r#"INSERT INTO profiles (id, type, label, url, age_secret_key, last_update_date,
                   extend_type, auto_update_duration_millis, subscription_info, auto_update,
                   selected_map, unfold_set, "order")
               VALUES (?1, 'url', ?2, ?3, ?4, 1706040000, 'none', 7200000,
                    '{"upload":5,"download":10,"total":100}', 0, '{"Route":"Node"}', '[]', ?5)"#,
            params![id, label, url, key, order],
        )
        .unwrap();
        if let Some(cache) = cache {
            fs::write(
                self.0.path().join("profiles").join(format!("{id}.yaml")),
                cache,
            )
            .unwrap();
        }
    }

    fn classic(&self, db: &Connection) {
        self.put(
            db,
            CLASSIC_ID,
            "Classic 香港",
            "https://fixture:legacy-password@classic.example.invalid/age",
            Some(CLASSIC_KEY),
            Some(CLASSIC),
            0,
        );
    }

    fn hybrid(&self, db: &Connection, key: Option<&str>) {
        self.put(
            db,
            HYBRID_ID,
            "Hybrid",
            "https://hybrid.example.invalid/age",
            key,
            Some(HYBRID),
            1,
        );
    }

    fn stage(&self) -> LegacyAgeMigration {
        LegacyAgeMigration::stage(self.0.path(), codec()).unwrap()
    }

    fn database_bytes(&self) -> Vec<u8> {
        fs::read(self.0.path().join("database.sqlite")).unwrap()
    }
}

#[test]
fn two_legacy_key_types_survive_retry_and_refresh_after_reopen() {
    let (legacy, db) = Legacy::new();
    legacy.classic(&db);
    legacy.hybrid(&db, Some(HYBRID_KEY));
    legacy.put(
        &db,
        12,
        "Plain source",
        "https://plain.example.invalid",
        None,
        Some(b"rules: ['MATCH,DIRECT']"),
        2,
    );
    drop(db);
    fs::write(legacy.0.path().join("config.json"), format!(
        r#"{{"currentProfileId":{CLASSIC_ID},"profileRouting":{{"enabledProfileIds":[{HYBRID_ID},12,{CLASSIC_ID}]}}}}"#
    )).unwrap();
    let original_database = legacy.database_bytes();
    let staged = legacy.stage();
    let preview = staged.preview();
    assert_eq!(preview.source_schema, 23);
    assert_eq!(
        preview
            .profiles
            .iter()
            .map(|profile| &profile.id)
            .collect::<Vec<_>>(),
        [&id(CLASSIC_ID), &id(HYBRID_ID)]
    );
    assert_eq!(preview.enabled_ids, [id(HYBRID_ID), id(CLASSIC_ID)]);
    assert!(!format!("{preview:?}").contains("legacy-password"));

    let destination = tempdir().unwrap();
    let path = destination.path().join("profiles.sqlite3");
    let io = Arc::new(FixtureIo::default());
    let store_before = store(&path, &io);
    assert!(store_before.list().unwrap().is_empty());
    assert_eq!(io.0.lock().unwrap().writes, 0);
    let receipt = store_before
        .migrate_legacy_age_profiles(request(50), &staged)
        .unwrap();
    assert_eq!(receipt.migrated_ids, [id(CLASSIC_ID), id(HYBRID_ID)]);
    assert!(receipt.reauthorization.is_empty());
    assert_eq!(
        store_before.profile_list().unwrap().enabled_ids,
        preview.enabled_ids
    );
    assert!(store_before.metadata(&id(HYBRID_ID)).unwrap().primary);
    let classic = store_before.metadata(&id(CLASSIC_ID)).unwrap();
    assert_eq!(classic.summary.label, "Classic 香港");
    assert_eq!(classic.interval, Duration::from_secs(7200));
    assert_eq!(classic.usage.unwrap().download, 10);
    assert!(!classic.auto_update);
    assert_eq!(classic.last_success, Some(1_706_040_000));
    assert_eq!(
        store_before.share_url(&id(CLASSIC_ID)).unwrap().unwrap(),
        "https://fixture:legacy-password@classic.example.invalid/age"
    );
    for (n, original) in [(CLASSIC_ID, CLASSIC), (HYBRID_ID, HYBRID)] {
        assert_eq!(
            store_before.cache(&id(n)).unwrap().unwrap().original,
            original
        );
        assert!(
            store_before
                .config_source(&id(n))
                .unwrap()
                .unwrap()
                .content
                .contains("mixed-port: 17890")
        );
    }
    drop((store_before, staged));
    let reopened = store(&path, &io);
    let staged = legacy.stage();
    assert_eq!(
        reopened
            .migrate_legacy_age_profiles(request(50), &staged)
            .unwrap(),
        receipt
    );
    assert_eq!(io.0.lock().unwrap().writes, 3);
    let duplicate = reopened
        .migrate_legacy_age_profiles(request(51), &staged)
        .unwrap_err();
    assert_eq!(duplicate.code, ErrorCode::VersionConflict);
    assert_eq!(reopened.list().unwrap().len(), 2);
    assert_eq!(io.0.lock().unwrap().writes, 3);
    let refresh = reopened
        .refresh(vec![id(CLASSIC_ID), id(HYBRID_ID)])
        .unwrap();
    assert!(
        refresh
            .iter()
            .all(|entry| entry.status == RefreshStatus::Unchanged)
    );
    assert_eq!(legacy.database_bytes(), original_database);
    let destination_bytes = fs::read(&path).unwrap();
    for secret in [
        CLASSIC_KEY.trim(),
        HYBRID_KEY.trim(),
        "legacy-password",
        "mixed-port: 17890",
    ] {
        assert!(
            !destination_bytes
                .windows(secret.len())
                .any(|bytes| bytes == secret.as_bytes())
        );
    }
}

#[test]
fn missing_key_keeps_ciphertext_and_existing_manual_refresh_recovers() {
    let (legacy, db) = Legacy::new();
    legacy.hybrid(&db, None);
    drop(db);
    let config = format!(r#"{{"currentProfileId":{HYBRID_ID}}}"#);
    fs::write(
        legacy.0.path().join("shared_preferences.json"),
        serde_json::json!({"flutter.config": config}).to_string(),
    )
    .unwrap();
    let staged = legacy.stage();
    assert_eq!(staged.preview().enabled_ids, [id(HYBRID_ID)]);
    assert!(staged.preview().profiles[0].needs_age_identity);
    let destination = tempdir().unwrap();
    let path = destination.path().join("profiles.sqlite3");
    let io = Arc::new(FixtureIo::default());
    let store = store(&path, &io);
    let receipt = store
        .migrate_legacy_age_profiles(request(60), &staged)
        .unwrap();
    let id = id(HYBRID_ID);
    assert_eq!(receipt.reauthorization, [id.clone()]);
    let error = store.metadata(&id).unwrap().last_error.unwrap();
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    assert_eq!(error.field.as_deref(), Some("ageCredential"));
    assert_eq!(error.profile_id.as_ref(), Some(&id));
    assert_eq!(store.config_source(&id).err().unwrap(), error);
    assert_eq!(store.cache(&id).unwrap().unwrap().original, HYBRID);
    let detail = store.detail(&id).unwrap();
    assert_eq!(detail.issues, [error]);
    assert!(detail.draft.content.is_empty());

    let wrong = |_: usize| Ok(ImportIdentity::New(Zeroizing::new(CLASSIC_KEY.into())));
    let refresh = store
        .refresh_request_selecting_identity(request(61), vec![id.clone()], Some(&wrong))
        .unwrap();
    assert_eq!(refresh[0].status, RefreshStatus::Failed);
    assert!(io.0.lock().unwrap().entries.is_empty());
    assert_eq!(store.cache(&id).unwrap().unwrap().original, HYBRID);
    let right = |_: usize| Ok(ImportIdentity::New(Zeroizing::new(HYBRID_KEY.into())));
    let refresh = store
        .refresh_request_selecting_identity(request(61), vec![id.clone()], Some(&right))
        .unwrap();
    assert_eq!(refresh[0].status, RefreshStatus::Updated);
    assert!(store.metadata(&id).unwrap().last_error.is_none());
    assert_eq!(
        store
            .cache_at(&id, &ProfileRevision("1".into()))
            .unwrap()
            .unwrap()
            .original,
        HYBRID
    );
    assert!(
        store
            .config_source(&id)
            .unwrap()
            .unwrap()
            .content
            .contains("mixed-port: 17890")
    );
    assert_eq!(
        store
            .migrate_legacy_age_profiles(request(60), &staged)
            .unwrap(),
        receipt
    );
    assert!(store.metadata(&id).unwrap().last_error.is_none());
}

#[test]
fn local_backup_preserves_encrypted_subscriptions_without_shipping_identity_or_basic_credentials() {
    let (legacy, db) = Legacy::new();
    legacy.classic(&db);
    legacy.hybrid(&db, Some(HYBRID_KEY));
    drop(db);
    let origin = tempdir().unwrap();
    let origin_io = Arc::new(FixtureIo::default());
    let source = store(&origin.path().join("profiles.sqlite3"), &origin_io);
    source
        .migrate_legacy_age_profiles(request(140), &legacy.stage())
        .unwrap();

    let mut export = Cursor::new(Vec::new());
    let (written, issues) = source.write_local_backup(&mut export).unwrap();
    assert_eq!(written, 1);
    assert!(issues.iter().any(
        |issue| issue.field.as_deref() == Some("backupProfileOmitted")
            && issue.profile_id.as_ref() == Some(&id(CLASSIC_ID))
    ));
    assert!(
        issues
            .iter()
            .any(|issue| issue.field.as_deref() == Some("backupAgeIdentity")
                && issue.profile_id.as_ref() == Some(&id(HYBRID_ID)))
    );
    let bytes = export.into_inner();
    for secret in [
        CLASSIC_KEY.trim(),
        HYBRID_KEY.trim(),
        "legacy-password",
        "mixed-port: 17890",
    ] {
        assert!(
            !bytes
                .windows(secret.len())
                .any(|window| window == secret.as_bytes())
        );
    }
    for reference in origin_io.0.lock().unwrap().entries.keys() {
        let token = reference.0.to_string();
        assert!(
            !bytes
                .windows(token.len())
                .any(|window| window == token.as_bytes())
        );
    }
    let archive = LegacyArchive::read(Cursor::new(bytes)).unwrap();
    assert_eq!(
        fs::read(
            archive
                .directory()
                .join("profiles")
                .join(format!("{HYBRID_ID}.yaml"))
        )
        .unwrap(),
        HYBRID,
    );
    let staged = LegacyAgeMigration::stage_archive(&archive, codec()).unwrap();
    let preview = staged.preview();
    assert_eq!(preview.profiles.len(), 1);
    assert!(preview.profiles[0].needs_age_identity);

    let destination = tempdir().unwrap();
    let destination_io = Arc::new(FixtureIo::default());
    let restored = store(
        &destination.path().join("profiles.sqlite3"),
        &destination_io,
    );
    let revision = restored.profile_config_revisions().unwrap().0;
    let restore = RestoreRequest {
        preview_id: RestorePreviewId(request(141).0),
        policy: ConflictPolicy::KeepExisting,
        scope: RestoreScope {
            profiles: true,
            settings: false,
            application_rules: false,
        },
        application_rule_sync_mode: ApplicationRuleSyncMode::LocalOnly,
        allow_unverified_subscription_tls: false,
    };
    let receipt = restored
        .restore_legacy_age_profiles(request(142), &restore, &staged, Some(&revision), None)
        .unwrap();
    let id = id(HYBRID_ID);
    assert_eq!(receipt.restored_profile_ids, [id.clone()]);
    assert!(
        receipt
            .issues
            .iter()
            .any(|issue| issue.field.as_deref() == Some("ageCredential"))
    );
    assert!(destination_io.0.lock().unwrap().entries.is_empty());
    assert_eq!(restored.cache(&id).unwrap().unwrap().original, HYBRID);
    assert_eq!(
        restored
            .write_local_backup(Cursor::new(Vec::new()))
            .unwrap()
            .0,
        1
    );

    let key = |_: usize| Ok(ImportIdentity::New(Zeroizing::new(HYBRID_KEY.into())));
    let refresh = restored
        .refresh_request_selecting_identity(request(143), vec![id.clone()], Some(&key))
        .unwrap();
    assert_eq!(refresh[0].status, RefreshStatus::Updated);
    assert!(
        restored
            .config_source(&id)
            .unwrap()
            .unwrap()
            .content
            .contains("mixed-port: 17890")
    );
}

#[test]
fn snippet_envelope_accepts_existing_ciphertext_and_rejects_a_wrong_password() {
    use flclash_profile_codec::backup_envelope::{decrypt, encrypt};

    let old = br#"{"app":"FlClashX","schema":2,"compression":"tar+xz","cipher":"AES-256-GCM","kdf":"PBKDF2-SHA256","iterations":600000,"salt":"MlA5KNxNMyJBA+t0hrcAKg==","nonce":"ZN4RZpyWQ3Xad4zo","mac":"mjwHnpj5V8dEBQGfRLzODw==","ciphertext":"EXDrQJJqdRc2LRvmlzIRki92PLWnNDJfZqxB+8n5DbhB9zc="}"#;
    let plain = b"legacy backup compatibility fixture";
    let password = "local test fixture password";
    assert_eq!(decrypt(old, password).unwrap(), plain);
    assert_eq!(decrypt(old, "wrong fixture password"), Err("decryption"));
    let encrypted = encrypt(plain, password).unwrap();
    assert_eq!(decrypt(&encrypted, password).unwrap(), plain);
    assert_ne!(encrypted, encrypt(plain, password).unwrap());
}

#[test]
fn snippet_backup_writes_a_legacy_tar_xz_and_preserves_encrypted_subscriptions() {
    let (legacy, db) = Legacy::new();
    legacy.classic(&db);
    legacy.hybrid(&db, Some(HYBRID_KEY));
    drop(db);
    let origin = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let source = store(&origin.path().join("profiles.sqlite3"), &io);
    source
        .migrate_legacy_age_profiles(request(144), &legacy.stage())
        .unwrap();

    let mut bytes = Vec::new();
    let (written, issues) = source.write_snippet_backup(&mut bytes).unwrap();
    assert_eq!(written, 1);
    assert!(bytes.starts_with(b"\xfd7zXZ\0"));
    assert!(issues.iter().any(|issue| issue.field.as_deref() == Some("backupAgeIdentity")));
    let archive = LegacyArchive::read(Cursor::new(bytes)).unwrap();
    let database = Connection::open(archive.directory().join("database.sqlite")).unwrap();
    let (version, extend_type, selected_map, subscription_info): (i64, String, String, String) = database
        .query_row(
            "SELECT (SELECT user_version FROM pragma_user_version), extend_type, selected_map, subscription_info
             FROM profiles WHERE id = ?1",
            [HYBRID_ID],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (version, extend_type.as_str(), selected_map.as_str()),
        (23, "standard", "{}"),
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&subscription_info).unwrap(),
        serde_json::json!({"upload":5,"download":10,"total":100,"expire":0}),
    );
    drop(database);
    let staged = LegacyAgeMigration::stage_archive(&archive, codec()).unwrap();
    let preview = staged.preview();
    assert_eq!(preview.profiles.len(), 1);
    assert!(preview.profiles[0].needs_age_identity);
    assert_eq!(
        fs::read(archive.directory().join("profiles").join(format!("{HYBRID_ID}.yaml"))).unwrap(),
        HYBRID,
    );
}

#[test]
fn snippet_accounts_are_independent_and_store_credentials_in_the_vault() {
    use flclash_contracts::backup::SnippetProvider::{Gitee, Github};

    let home = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let path = home.path().join("profiles.sqlite3");
    let db = store(&path, &io);
    let github = db
        .save_snippet_account(request(153), Github, None, 42, "github-user".into(), "github-fixture-token")
        .unwrap();
    let gitee = db
        .save_snippet_account(request(154), Gitee, None, 77, "gitee-user".into(), "gitee-fixture-token")
        .unwrap();
    assert_eq!(db.snippet_account(Github).unwrap(), Some(github.clone()));
    assert_eq!(db.snippet_account(Gitee).unwrap(), Some(gitee.clone()));
    drop(db);
    let sqlite = fs::read(&path).unwrap();
    for token in ["github-fixture-token", "gitee-fixture-token"] {
        assert!(!sqlite.windows(token.len()).any(|bytes| bytes == token.as_bytes()));
    }
    let db = store(&path, &io);
    let (_, owner, token) = db.snippet_connection(&github.id).unwrap();
    assert_eq!((owner, token.as_str()), (42, "github-fixture-token"));
    assert_eq!(
        db.remove_snippet_account(request(155), Gitee, &github.id).unwrap_err().code,
        ErrorCode::VersionConflict,
    );
    let replacement = db
        .save_snippet_account(request(156), Github, Some(github.id.clone()), 42,
            "github-user".into(), "github-replaced-fixture-token")
        .unwrap();
    assert_eq!(db.snippet_connection(&github.id).unwrap_err().code, ErrorCode::VersionConflict);
    db.remove_snippet_account(request(157), Github, &replacement.id).unwrap();
    db.remove_snippet_account(request(157), Github, &replacement.id).unwrap();
    assert_eq!(db.snippet_account(Github).unwrap(), None);
    db.update_snippet_token(&gitee.id, "gitee-refreshed-fixture-token").unwrap();
    assert_eq!(db.snippet_connection(&gitee.id).unwrap().2.as_str(), "gitee-refreshed-fixture-token");
    assert_eq!(db.snippet_account(Gitee).unwrap(), Some(gitee));
    assert_eq!(io.0.lock().unwrap().entries.len(), 1);
}

#[test]
fn failed_vault_or_receipt_does_not_replace_usable_rows_and_can_retry() {
    let (previous, db) = Legacy::new();
    previous.classic(&db);
    drop(db);
    let destination = tempdir().unwrap();
    let path = destination.path().join("profiles.sqlite3");
    let io = Arc::new(FixtureIo::default());
    let store = store(&path, &io);
    store
        .migrate_legacy_age_profiles(request(70), &previous.stage())
        .unwrap();
    let existing = store.metadata(&id(CLASSIC_ID)).unwrap();

    let (legacy, db) = Legacy::new();
    legacy.hybrid(&db, Some(HYBRID_KEY));
    legacy.put(
        &db,
        99,
        "Second",
        "https://other.example.invalid/age",
        Some(HYBRID_KEY),
        Some(HYBRID),
        2,
    );
    drop(db);
    let source = legacy.database_bytes();
    let staged = legacy.stage();
    io.0.lock().unwrap().fail_at = Some(4);
    let error = store
        .migrate_legacy_age_profiles(request(71), &staged)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NetworkUnavailable);
    assert_eq!(error.profile_id, Some(id(99)));
    assert_eq!(io.0.lock().unwrap().entries.len(), 2);
    assert_eq!(store.list().unwrap().len(), 1);
    assert_eq!(store.metadata(&id(CLASSIC_ID)).unwrap(), existing);

    let sql = Connection::open(&path).unwrap();
    sql.execute_batch(
        "CREATE TRIGGER abort_receipt BEFORE INSERT ON profile_request_results
         BEGIN SELECT RAISE(ABORT, 'synthetic receipt failure'); END;",
    )
    .unwrap();
    let error = store
        .migrate_legacy_age_profiles(request(71), &staged)
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("storage"));
    assert_eq!(io.0.lock().unwrap().entries.len(), 2);
    assert_eq!(store.list().unwrap().len(), 1);
    assert_eq!(store.metadata(&id(CLASSIC_ID)).unwrap(), existing);
    assert!(store.config_source(&id(CLASSIC_ID)).unwrap().is_some());
    assert_eq!(legacy.database_bytes(), source);
    let requests: i64 = sql
        .query_row("SELECT count(*) FROM profile_requests", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(requests, 1);

    sql.execute_batch("DROP TRIGGER abort_receipt").unwrap();
    let retry = store
        .migrate_legacy_age_profiles(request(71), &legacy.stage())
        .unwrap();
    assert_eq!(retry.migrated_ids, [id(HYBRID_ID), id(99)]);
    assert_eq!(store.list().unwrap().len(), 3);
    assert_eq!(io.0.lock().unwrap().entries.len(), 4);
}

#[test]
fn uncheckpointed_wal_is_rejected_without_touching_it() {
    let (legacy, db) = Legacy::new();
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0")
        .unwrap();
    legacy.hybrid(&db, Some(HYBRID_KEY));
    let selected = tempdir().unwrap();
    for name in ["database.sqlite", "database.sqlite-wal"] {
        fs::copy(legacy.0.path().join(name), selected.path().join(name)).unwrap();
    }
    fs::create_dir(selected.path().join("profiles")).unwrap();
    fs::write(
        selected
            .path()
            .join("profiles")
            .join(format!("{HYBRID_ID}.yaml")),
        HYBRID,
    )
    .unwrap();
    let original_main = fs::read(selected.path().join("database.sqlite")).unwrap();
    let original_wal = fs::read(selected.path().join("database.sqlite-wal")).unwrap();
    drop(db);

    let error = LegacyAgeMigration::stage(selected.path(), codec())
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::VersionConflict);
    assert_eq!(error.field.as_deref(), Some("legacySnapshot"));
    assert!(error.retryable);
    assert_eq!(
        fs::read(selected.path().join("database.sqlite")).unwrap(),
        original_main
    );
    assert_eq!(
        fs::read(selected.path().join("database.sqlite-wal")).unwrap(),
        original_wal
    );
    assert!(!selected.path().join("database.sqlite-shm").exists());
    let wal_path = selected.path().join("database.sqlite-wal");
    let oversized_wal = 129 * 1024 * 1024;
    fs::OpenOptions::new()
        .write(true)
        .open(&wal_path)
        .unwrap()
        .set_len(oversized_wal)
        .unwrap();
    let error = LegacyAgeMigration::stage(selected.path(), codec())
        .err()
        .unwrap();
    assert_eq!(error.field.as_deref(), Some("legacySnapshot"));
    assert!(error.retryable);
    assert_eq!(wal_path.metadata().unwrap().len(), oversized_wal);
    assert!(!selected.path().join("database.sqlite-shm").exists());
    assert!(!legacy.0.path().join("database.sqlite-wal").exists());
    let staged = legacy.stage();
    assert_eq!(staged.preview().profiles[0].id, id(HYBRID_ID));
    assert!(!legacy.0.path().join("database.sqlite-shm").exists());
    let destination = tempdir().unwrap();
    let path = destination.path().join("profiles.sqlite3");
    let store = store(&path, &Arc::new(FixtureIo::default()));
    assert_eq!(
        store
            .migrate_legacy_age_profiles(request(80), &staged)
            .unwrap()
            .migrated_ids,
        [id(HYBRID_ID)]
    );
}

#[test]
fn preview_pins_v26_snapshot_and_changed_retry_conflicts() {
    let schema = SCHEMA_V23
        .replace(
            "exit_targets TEXT NOT NULL DEFAULT '{}'",
            "exit_targets TEXT",
        )
        .replace("user_version = 23", "user_version = 26");
    let (legacy, db) = Legacy::with_schema(&schema);
    legacy.put(
        &db,
        HYBRID_ID,
        "Uncached",
        "https://hybrid.example.invalid/age",
        Some(HYBRID_KEY),
        None,
        0,
    );
    drop(db);
    let staged = legacy.stage();
    let preview = staged.preview();
    assert_eq!(preview.source_schema, 26);
    assert!(!preview.profiles[0].has_cache);
    assert!(!preview.profiles[0].needs_age_identity);
    let db = Connection::open(legacy.0.path().join("database.sqlite")).unwrap();
    db.execute("UPDATE profiles SET label = 'New source label'", [])
        .unwrap();
    drop(db);
    let changed = legacy.stage();

    let destination = tempdir().unwrap();
    let path = destination.path().join("profiles.sqlite3");
    let store = store(&path, &Arc::new(FixtureIo::default()));
    let receipt = store
        .migrate_legacy_age_profiles(request(90), &staged)
        .unwrap();
    assert_eq!(receipt.source_schema, 26);
    let error = store
        .migrate_legacy_age_profiles(request(90), &changed)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::VersionConflict);
    assert_eq!(error.field.as_deref(), Some("requestId"));
    let id = id(HYBRID_ID);
    assert_eq!(store.metadata(&id).unwrap().summary.label, "Uncached");
    assert!(store.cache(&id).unwrap().is_none());
    assert_eq!(
        store.refresh(vec![id.clone()]).unwrap()[0].status,
        RefreshStatus::Updated
    );
    assert_eq!(store.cache(&id).unwrap().unwrap().original, HYBRID);
}

#[test]
fn two_legacy_identities_on_one_endpoint_survive_import_and_replay() {
    let (legacy, db) = Legacy::new();
    let url = "https://same.example.invalid/age";
    legacy.put(
        &db,
        CLASSIC_ID,
        "Classic",
        url,
        Some(CLASSIC_KEY),
        Some(CLASSIC),
        0,
    );
    legacy.put(
        &db,
        HYBRID_ID,
        "Hybrid",
        url,
        Some(HYBRID_KEY),
        Some(HYBRID),
        1,
    );
    drop(db);
    fs::write(
        legacy.0.path().join("config.json"),
        format!(r#"{{"profileRouting":{{"enabledProfileIds":[{HYBRID_ID},{CLASSIC_ID}]}}}}"#),
    )
    .unwrap();
    let staged = legacy.stage();
    let destination = tempdir().unwrap();
    let path = destination.path().join("profiles.sqlite3");
    let io = Arc::new(FixtureIo::default());
    let first = store(&path, &io);
    let receipt = first
        .migrate_legacy_age_profiles(request(91), &staged)
        .unwrap();
    let ordered = vec![id(HYBRID_ID), id(CLASSIC_ID)];
    assert_eq!(first.profile_list().unwrap().enabled_ids, ordered);
    for (profile, original) in [(CLASSIC_ID, CLASSIC), (HYBRID_ID, HYBRID)] {
        let profile = id(profile);
        assert_eq!(first.cache(&profile).unwrap().unwrap().original, original);
        assert!(
            first
                .config_source(&profile)
                .unwrap()
                .unwrap()
                .content
                .contains("mixed-port: 17890")
        );
        let mut remote = first.remote(&profile).unwrap().unwrap();
        remote.auto_update = true;
        first.edit_remote(&profile, remote).unwrap();
    }
    let other = first
        .register_remote(
            "Duplicate",
            flclash_config_data::RemoteSubscription::new(url.into()),
        )
        .unwrap();
    assert_eq!(other.id, id(CLASSIC_ID));
    drop(first);
    let reopened = store(&path, &io);
    assert_eq!(
        reopened
            .migrate_legacy_age_profiles(request(91), &legacy.stage())
            .unwrap(),
        receipt
    );
    assert_eq!(reopened.profile_list().unwrap().enabled_ids, ordered);
    assert_eq!(io.0.lock().unwrap().writes, 2);
    reopened.delete(&id(CLASSIC_ID)).unwrap();
    let other = reopened
        .register_remote(
            "Duplicate",
            flclash_config_data::RemoteSubscription::new(url.into()),
        )
        .unwrap();
    assert_eq!(other.id, id(HYBRID_ID));
}

#[test]
fn invalid_legacy_identity_does_not_destroy_last_good_ciphertext() {
    let (legacy, db) = Legacy::new();
    legacy.classic(&db);
    legacy.hybrid(&db, Some(CLASSIC_KEY));
    drop(db);
    let staged = legacy.stage();
    assert!(staged.preview().profiles[1].needs_age_identity);
    let destination = tempdir().unwrap();
    let path = destination.path().join("profiles.sqlite3");
    let io = Arc::new(FixtureIo::default());
    let store = store(&path, &io);
    let receipt = store
        .migrate_legacy_age_profiles(request(92), &staged)
        .unwrap();
    let hybrid = id(HYBRID_ID);
    assert_eq!(receipt.reauthorization, [hybrid.clone()]);
    assert_eq!(io.0.lock().unwrap().writes, 2);
    assert!(
        store
            .remote(&hybrid)
            .unwrap()
            .unwrap()
            .age_credential
            .is_none()
    );
    assert_eq!(store.cache(&hybrid).unwrap().unwrap().original, HYBRID);
    assert!(store.config_source(&id(CLASSIC_ID)).unwrap().is_some());
    let correct = |_: usize| Ok(ImportIdentity::New(Zeroizing::new(HYBRID_KEY.into())));
    let refresh = store
        .refresh_request_selecting_identity(request(93), vec![hybrid.clone()], Some(&correct))
        .unwrap();
    assert_eq!(refresh[0].status, RefreshStatus::Updated);
    assert!(store.config_source(&hybrid).unwrap().is_some());
    assert_eq!(
        store
            .cache_at(&hybrid, &ProfileRevision("1".into()))
            .unwrap()
            .unwrap()
            .original,
        HYBRID
    );
}

#[test]
fn rejects_a_view_in_place_of_the_legacy_profiles_table() {
    let (legacy, db) =
        Legacy::with_schema("PRAGMA user_version=26; CREATE VIEW profiles AS SELECT 1 AS id");
    drop(db);
    let error = LegacyAgeMigration::stage(legacy.0.path(), codec())
        .err()
        .unwrap();
    assert_eq!(error.field.as_deref(), Some("legacySchema"));
}

#[test]
fn archives_restore_plain_local_yaml_disabled_and_keep_unsupported_profiles_in_backup() {
    const LOCAL: i64 = 9_007_199_254_740_995;
    const FILE: &[u8] = b"\xef\xbb\xbf# original\r\nrules: ['MATCH,DIRECT']\r\n";
    const RULE_FILE: &[u8] = b"rule-providers:\n  file: {type: file, behavior: domain, path: fixture.txt}\nrules: ['RULE-SET,file,DIRECT']\n";
    let (legacy, db) = Legacy::new();
    for (offset, label, kind, cache, key) in [
        (0, "Local YAML", "file", Some(FILE), None),
        (1, "External resource", "file", Some(RULE_FILE), None),
        (2, "Structured custom profile", "custom", Some(FILE), None),
        (
            3,
            "Encrypted local YAML",
            "file",
            Some(CLASSIC),
            Some(CLASSIC_KEY),
        ),
        (4, "Missing local YAML", "file", None, None),
        (
            5,
            "Malformed local YAML",
            "file",
            Some(b"invalid: [".as_slice()),
            None,
        ),
    ] {
        let number = LOCAL + offset;
        legacy.put(&db, number, label, "", key, cache, offset);
        db.execute(
            "UPDATE profiles SET type = ?1 WHERE id = ?2",
            params![kind, number],
        )
        .unwrap();
    }
    db.execute_batch(
        "CREATE TABLE scripts (id INTEGER PRIMARY KEY, label TEXT NOT NULL);
        INSERT INTO scripts VALUES (73, 'Manual only');
        UPDATE profiles SET script_id = 73 WHERE type = 'file';",
    )
    .unwrap();
    drop(db);
    assert!(legacy.stage().preview().profiles.is_empty());

    let database = fs::read(legacy.0.path().join("database.sqlite")).unwrap();
    let entries = [
        (
            "config.json",
            br#"{"version":1,"currentProfileId":9007199254740995}"#.as_slice(),
        ),
        ("database.sqlite", database.as_slice()),
        (
            "scripts/73.js",
            b"throw new Error('manual only');".as_slice(),
        ),
        ("profiles/9007199254740995.yaml", FILE),
        ("profiles/9007199254740996.yaml", RULE_FILE),
        ("profiles/9007199254740997.yaml", FILE),
        ("profiles/9007199254740998.yaml", CLASSIC),
        ("profiles/9007199254741000.yaml", b"invalid: [".as_slice()),
    ];
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut tar = tar::Builder::new(xz2::write::XzEncoder::new(Vec::new(), 1));
    for (name, bytes) in entries {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
        let mut header = tar::Header::new_ustar();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o600);
        tar.append_data(&mut header, name, bytes).unwrap();
    }
    let archives = [
        zip.finish().unwrap().into_inner(),
        tar.into_inner().unwrap().finish().unwrap(),
    ];
    for archive in archives {
        let archive = LegacyArchive::read(archive.as_slice()).unwrap();
        let staged = LegacyAgeMigration::stage_archive(&archive, codec()).unwrap();
        let preview = staged.preview();
        assert_eq!(
            preview
                .profiles
                .iter()
                .map(|p| p.id.clone())
                .collect::<Vec<_>>(),
            [id(LOCAL)]
        );
        assert!(preview.enabled_ids.is_empty());
        assert!(
            !staged
                .archive_issues(false)
                .iter()
                .any(|issue| issue.field.as_deref() == Some("legacyScripts"))
        );
        assert!(
            staged
                .archive_issues(false)
                .iter()
                .any(|issue| issue.field.as_deref() == Some("legacyLocalProfiles"))
        );

        let destination = tempdir().unwrap();
        let path = destination.path().join("profiles.sqlite3");
        let io = Arc::new(FixtureIo::default());
        let profiles = store(&path, &io);
        assert!(profiles.list().unwrap().is_empty());
        let expected = profiles.profile_config_revisions().unwrap().0;
        let restore = RestoreRequest {
            allow_unverified_subscription_tls: false,
            scope: RestoreScope {
                profiles: true,
                settings: false,
                application_rules: false,
            },
            policy: ConflictPolicy::KeepExisting,
            application_rule_sync_mode: ApplicationRuleSyncMode::LocalOnly,
            preview_id: RestorePreviewId(request(12).0),
        };
        let receipt = profiles
            .restore_legacy_age_profiles(request(13), &restore, &staged, Some(&expected), None)
            .unwrap();
        assert_eq!(receipt.restored_profile_ids, [id(LOCAL)]);
        assert_eq!(
            profiles
                .legacy_restore_receipt(&request(13), &restore)
                .unwrap(),
            Some(receipt)
        );
        drop(profiles);
        let reopened = store(&path, &io);
        let metadata = reopened.metadata(&id(LOCAL)).unwrap();
        assert_eq!(metadata.kind, SourceKind::Local);
        assert!(!metadata.enabled && !metadata.auto_update);
        assert!(reopened.remote(&id(LOCAL)).unwrap().is_none());
        let cache = reopened.cache(&id(LOCAL)).unwrap().unwrap();
        assert_eq!(cache.original, FILE);
        assert_eq!(
            reopened
                .saved_script(&id(LOCAL), &ProfileRevision("1".into()))
                .unwrap(),
            "throw new Error('manual only');"
        );
        assert!(cache.resources.is_empty());
        assert_eq!(io.0.lock().unwrap().writes, 0);
    }
}

#[test]
fn archive_tls_requires_consent_and_preserves_existing_choices_in_both_formats() {
    use serde_json::json;
    for tar_xz in [false, true] {
        let stage = |props: serde_json::Value| {
            let config = serde_json::to_vec(&json!({"version":1,"appSettingProps":props})).unwrap();
            let bytes = if tar_xz {
                let mut tar = tar::Builder::new(xz2::write::XzEncoder::new(Vec::new(), 1));
                let mut header = tar::Header::new_ustar();
                header.set_size(config.len() as u64);
                header.set_mode(0o600);
                tar.append_data(&mut header, "config.json", config.as_slice())
                    .unwrap();
                tar.into_inner().unwrap().finish().unwrap()
            } else {
                let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
                zip.start_file("config.json", zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(&config).unwrap();
                zip.finish().unwrap().into_inner()
            };
            let archive = LegacyArchive::read_selected(bytes.as_slice(), false).unwrap();
            LegacyAgeMigration::stage_archive_settings(&archive).unwrap()
        };
        let dest = tempdir().unwrap();
        let db = store(
            &dest.path().join("profiles.sqlite3"),
            &Arc::new(FixtureIo::default()),
        );
        let legacy = stage(json!({"checkCertificate":false}));
        assert!(legacy.archive_disables_subscription_tls_check());
        let mut restore: RestoreRequest = serde_json::from_value(json!({
            "scope":{"settings":true,"profiles":false,"applicationRules":false},"policy":"keepExisting",
            "applicationRuleSyncMode":"localOnly","previewId":request(71).0
        })).unwrap();
        assert!(
            serde_json::to_value(&restore)
                .unwrap()
                .get("allowUnverifiedSubscriptionTls")
                .is_none()
        );
        let apply = |n,
                     payload: &RestoreRequest,
                     archive: &LegacyAgeMigration,
                     expected: &ProfileRevision| {
            db.restore_legacy_age_profiles(request(n), payload, archive, None, Some(expected))
        };
        let initial = db.settings().unwrap().revision;
        let kept = apply(71, &restore, &legacy, &initial).unwrap();
        assert!(
            kept.issues
                .iter()
                .any(|issue| issue.field.as_deref() == Some("legacyCertificateUnchanged"))
        );
        assert_eq!(db.settings().unwrap().revision, initial);
        assert!(
            db.subscription_download_settings()
                .unwrap()
                .check_certificate
        );
        restore.allow_unverified_subscription_tls = true;
        assert!(db.legacy_restore_receipt(&request(71), &restore).is_err());
        let accepted = apply(72, &restore, &legacy, &initial).unwrap();
        assert_eq!(apply(72, &restore, &legacy, &initial).unwrap(), accepted);
        assert!(
            accepted
                .issues
                .iter()
                .any(|issue| issue.field.as_deref() == Some("legacyCertificateDisabled"))
        );
        let preserved = db.settings().unwrap().revision;
        assert_ne!(preserved, initial);
        assert!(
            !db.subscription_download_settings()
                .unwrap()
                .check_certificate
        );
        restore.allow_unverified_subscription_tls = false;
        for (i, props) in [
            json!({"checkCertificate":true}),
            json!({}),
            json!({"checkCertificate":"false"}),
            json!({"checkCertificate":null}),
        ]
        .into_iter()
        .enumerate()
        {
            let other = stage(props);
            assert!(!other.archive_disables_subscription_tls_check());
            assert_eq!(
                other
                    .archive_issues(true)
                    .iter()
                    .any(|issue| issue.field.as_deref() == Some("legacyCertificateInvalid")),
                i >= 2
            );
            assert_eq!(
                apply(74 + i as u8, &restore, &other, &initial)
                    .unwrap_err()
                    .field
                    .as_deref(),
                Some("previewId")
            );
            let receipt = apply(74 + i as u8, &restore, &other, &preserved).unwrap();
            assert_eq!(
                receipt
                    .issues
                    .iter()
                    .any(|issue| issue.field.as_deref() == Some("legacyCertificateKeptDisabled")),
                i == 0
            );
            assert_eq!(db.settings().unwrap().revision, preserved);
            assert!(
                !db.subscription_download_settings()
                    .unwrap()
                    .check_certificate
            );
        }
        restore.allow_unverified_subscription_tls = true;
        assert_eq!(
            apply(80, &restore, &stage(json!({})), &preserved)
                .unwrap_err()
                .field
                .as_deref(),
            Some("subscriptionCertificateConsent")
        );
    }
}

#[test]
fn tar_xz_archives_restore_the_explicit_system_theme() {
    use flclash_contracts::config::Theme;

    let config = br#"{"version":1,"themeProps":{"themeMode":"system","primaryColor":1}}"#;
    let mut tar = tar::Builder::new(xz2::write::XzEncoder::new(Vec::new(), 1));
    let mut header = tar::Header::new_ustar();
    header.set_size(config.len() as u64);
    header.set_mode(0o600);
    tar.append_data(&mut header, "config.json", config.as_slice())
        .unwrap();
    let bytes = tar.into_inner().unwrap().finish().unwrap();
    let archive = LegacyArchive::read_selected(bytes.as_slice(), false).unwrap();
    let legacy = LegacyAgeMigration::stage_archive_settings(&archive).unwrap();
    let destination = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let db = store(&destination.path().join("profiles.sqlite3"), &io);
    let initial = db.settings().unwrap();
    let restore = RestoreRequest {
        allow_unverified_subscription_tls: false,
        scope: RestoreScope {
            profiles: false,
            settings: true,
            application_rules: false,
        },
        policy: ConflictPolicy::KeepExisting,
        application_rule_sync_mode: ApplicationRuleSyncMode::LocalOnly,
        preview_id: RestorePreviewId(request(81).0),
    };
    assert!(initial.appearance.theme.is_none());
    db.restore_legacy_age_profiles(
        request(82),
        &restore,
        &legacy,
        None,
        Some(&initial.revision),
    )
    .unwrap();
    let restored = db.settings().unwrap();
    assert_eq!(restored.appearance.theme, Some(Theme::System));
    assert_ne!(restored.revision, initial.revision);
    assert_eq!(restored.network, initial.network);
}

#[test]
fn restores_whole_standalone_custom_rule_profiles_in_their_drift_order() {
    let (legacy, db) = Legacy::new();
    db.execute_batch(
        r#"
        CREATE TABLE rules (id INTEGER PRIMARY KEY, profile_id INTEGER, rule_action TEXT,
            content TEXT, rule_target TEXT, custom_exit INTEGER DEFAULT 0, rule_provider TEXT,
            sub_rule TEXT, no_resolve INTEGER DEFAULT 0, src INTEGER DEFAULT 0,
            application_proxy_rule INTEGER DEFAULT 0, "order" TEXT);
        CREATE TABLE proxy_groups (id INTEGER PRIMARY KEY, profile_id INTEGER, name TEXT);
        CREATE TABLE proxy_dialers (profile_id INTEGER, proxy_id INTEGER, target TEXT);
        CREATE TABLE disabled_rules (profile_id INTEGER, rule_id INTEGER);"#,
    )
    .unwrap();
    for (id, name) in [
        (10, "Standalone"),
        (11, "Own group"),
        (12, "Own DNS"),
        (13, "Needs rule set"),
        (14, "Own dialer"),
        (15, "Ambiguous order"),
        (16, "Application rule"),
        (17, "Unexpected YAML"),
    ] {
        legacy.put(&db, id, name, "", None, None, id);
        db.execute("UPDATE profiles SET type='custom', extend_type='standard', subscription_info=NULL, selected_map='{}' WHERE id=?1", [id]).unwrap();
        db.execute(r#"INSERT INTO rules (profile_id,rule_action,rule_target,"order") VALUES (?1,'MATCH','DIRECT','a1')"#, [id]).unwrap();
    }
    db.execute_batch(r#"
        INSERT INTO rules (profile_id,rule_action,content,rule_target,"order") VALUES
            (10,'DOMAIN_SUFFIX','example.org','REJECT','a0'), (10,'DOMAIN','node.example.org','DIRECT','Zz'),
            (13,'RULE_SET','sites','DIRECT','a0'), (15,'DOMAIN','duplicate.test','DIRECT','a1');
        INSERT INTO proxy_groups VALUES (100,11,'Group');
        UPDATE profiles SET overrides='{"dns":{"enable":true}}' WHERE id=12;
        INSERT INTO proxy_dialers VALUES (14,75,'exit');
        UPDATE rules SET application_proxy_rule=1 WHERE profile_id=16;
    "#).unwrap();
    drop(db);
    let database = fs::read(legacy.0.path().join("database.sqlite")).unwrap();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("database.sqlite", database.as_slice()),
        ("config.json", br#"{"version":1,"currentProfileId":10}"#),
        ("profiles/17.yaml", b"rules: ['MATCH,REJECT']"),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    let zip = zip.finish().unwrap().into_inner();
    let archive = LegacyArchive::read(zip.as_slice()).unwrap();
    let staged = LegacyAgeMigration::stage_archive(&archive, codec()).unwrap();
    let preview = staged.preview();
    assert_eq!(
        preview.profiles.iter().map(|p| &p.id).collect::<Vec<_>>(),
        [&id(10)]
    );
    assert!(preview.enabled_ids.is_empty());
    assert!(
        staged
            .archive_issues(false)
            .iter()
            .any(|issue| issue.field.as_deref() == Some("legacyLocalProfiles"))
    );

    let destination = tempdir().unwrap();
    let path = destination.path().join("profiles.sqlite3");
    let io = Arc::new(FixtureIo::default());
    let profiles = store(&path, &io);
    let restore = RestoreRequest {
        allow_unverified_subscription_tls: false,
        scope: RestoreScope {
            profiles: true,
            settings: false,
            application_rules: false,
        },
        policy: ConflictPolicy::KeepExisting,
        application_rule_sync_mode: ApplicationRuleSyncMode::LocalOnly,
        preview_id: RestorePreviewId(request(44).0),
    };
    let expected = profiles.profile_config_revisions().unwrap().0;
    let receipt = profiles
        .restore_legacy_age_profiles(request(45), &restore, &staged, Some(&expected), None)
        .unwrap();
    assert_eq!(receipt.restored_profile_ids, [id(10)]);
    assert_eq!(
        profiles
            .legacy_restore_receipt(&request(45), &restore)
            .unwrap(),
        Some(receipt)
    );
    drop(profiles);
    let reopened = store(&path, &io);
    let meta = reopened.metadata(&id(10)).unwrap();
    assert!(!meta.enabled && !meta.auto_update);
    assert_eq!(meta.kind, SourceKind::Custom);
    assert_eq!(reopened.cache(&id(10)).unwrap().unwrap().original, b"rules:\n  - DOMAIN,node.example.org,DIRECT\n  - DOMAIN-SUFFIX,example.org,REJECT\n  - MATCH,DIRECT\n");
    let detail = reopened.detail(&id(10)).unwrap();
    assert!(
        detail
            .draft
            .content
            .contains("DOMAIN-SUFFIX,example.org,REJECT")
    );
    let mut draft = detail.draft;
    draft.content = draft.content.replace("example.org", "example.net");
    let revised = reopened
        .save_draft(id(10), detail.summary.draft_revision, draft)
        .unwrap();
    let edited = reopened.detail(&id(10)).unwrap();
    assert_eq!(edited.summary.draft_revision, revised);
    assert!(
        edited
            .draft
            .content
            .contains("DOMAIN-SUFFIX,example.net,REJECT")
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn ordinary_caches_fit_a_low_descriptor_limit() {
    const CHILD: &str = "FLCLASH_LEGACY_DESCRIPTOR_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let result = std::process::Command::new("/bin/sh")
            .args(["-c", r#"ulimit -n 64 && exec "$@""#, "legacy-restore-test"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "ordinary_caches_fit_a_low_descriptor_limit"])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(result.success());
        return;
    }

    let (legacy, db) = Legacy::new();
    for n in 1..=192 {
        legacy.put(
            &db,
            n,
            "Plain",
            "https://plain.example.invalid",
            None,
            Some(b"mode: rule"),
            n,
        );
    }
    legacy.classic(&db);
    drop(db);
    let preview = legacy.stage().preview();
    assert_eq!(preview.profiles.len(), 1);
    assert_eq!(preview.profiles[0].id, id(CLASSIC_ID));
}
