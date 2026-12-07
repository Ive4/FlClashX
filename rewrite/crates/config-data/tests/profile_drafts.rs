use flclash_config_data::{
    Download, DownloadRequest, DownloadSettings, GrantedFile, ImportOptions, LocalProxy,
    LocalProxyKind, ProfileCodec, ProfileIo, ProfileStore, RefreshOutcome, RefreshStatus,
    RemoteSubscription, SourceAccessError,
};
use flclash_contracts::{
    config::{
        ApplicationRoute, ApplicationRules, ApplyEffect, ApplyReceipt, ConfigFormat, ImportItem,
        DnsOverrides, NetworkSettings, ProfileDraft, ProfileInputs, ResourceKind, ResourceRef,
        SettingsOverrides, SettingsPatch,
    },
    model::{
        AppError, CredentialRef, ErrorCode, FileGrant, ProfileId, ProfileRevision, ProviderRef,
        RequestId,
    },
    runtime::ActiveConfig,
    wire::ProfileWriteReply,
};
use rusqlite::{Connection, params};
use std::{
    io::Cursor,
    path::PathBuf,
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use tempfile::{TempDir, tempdir};
use url::Url;
use zeroize::Zeroizing;

const REMOTE: &str = "https://drafts.example.invalid/config";
const ORIGINAL: &str =
    "\u{feff}# 原件\r\nrules: ['MATCH,DIRECT']\r\nprivate-option: {enabled: true}\r\n";
const REFRESHED: &str = "rules: ['MATCH,REJECT']\n";
const ENCRYPTED: &str = "age-encryption.org/v1\nopaque fixture";
const TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn preview_selects_the_saved_draft_of_a_disabled_source_without_mutating_apply_state() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let selected = fixture.seed_remote(&store);
    let target = store.import(request(2), vec![ImportItem::Text { content: "mode: rule".into() }])
        .unwrap().remove(0).profile_id.unwrap();
    store.set_enabled(&[selected.clone()]).unwrap();
    let old = store.detail(&target).unwrap().summary.draft_revision;
    store.save_draft(target.clone(), old.clone(), draft("Disabled", REFRESHED)).unwrap();
    let revision = store.detail(&target).unwrap().summary.draft_revision;
    let before = store.profile_config_revisions().unwrap();
    let inputs = store.preview_candidate(&target, &revision).unwrap();
    assert_eq!(inputs.enabled_ids, vec![target.clone()]);
    assert_eq!(inputs.sources[0].content, REFRESHED);
    let stale = store.preview_candidate(&target, &old).err().unwrap();
    assert_eq!(stale.code, ErrorCode::VersionConflict);
    assert_eq!(store.profile_config_revisions().unwrap(), before);
    assert_eq!(store.profile_list().unwrap().enabled_ids, vec![selected]);
}

type Response = Box<dyn FnOnce() -> &'static str + Send>;

#[derive(Default)]
struct FixtureIo {
    next: Mutex<Option<Response>>,
    password: Mutex<Option<Zeroizing<String>>>,
    credential_reads: AtomicUsize,
}

impl ProfileIo for FixtureIo {
    fn download_settings(&self, _: &Url) -> Result<DownloadSettings, SourceAccessError> {
        Ok(DownloadSettings::direct("Draft tests".into()))
    }

    fn download(&self, _: DownloadRequest<'_>) -> Result<Download, SourceAccessError> {
        let respond = self
            .next
            .lock()
            .unwrap()
            .take()
            .expect("unplanned download");
        Ok(Download {
            body: Box::new(Cursor::new(respond().as_bytes())),
            disposition: None,
            subscription_userinfo: None,
            profile_title: None,
        })
    }

    fn open_grant(&self, _: &FileGrant) -> Result<GrantedFile, SourceAccessError> {
        Err(SourceAccessError::PermissionDenied)
    }

    fn age_identity(&self, _: &CredentialRef) -> Result<Zeroizing<String>, SourceAccessError> {
        self.credential_reads.fetch_add(1, Ordering::Relaxed);
        Ok(Zeroizing::new("fixture identity".into()))
    }

    fn store_credential(&self, value: &str) -> Result<CredentialRef, SourceAccessError> {
        *self.password.lock().unwrap() = Some(Zeroizing::new(value.into()));
        Ok(CredentialRef(request(7).0))
    }

    fn resolve_credential(
        &self,
        _: &CredentialRef,
    ) -> Result<Zeroizing<String>, SourceAccessError> {
        self.credential_reads.fetch_add(1, Ordering::Relaxed);
        self.password
            .lock()
            .unwrap()
            .clone()
            .ok_or(SourceAccessError::PermissionDenied)
    }
}

struct Fixture {
    _directory: TempDir,
    database: PathBuf,
    io: Arc<FixtureIo>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempdir().unwrap();
        Self {
            database: directory.path().join("profiles.sqlite"),
            _directory: directory,
            io: Arc::new(FixtureIo::default()),
        }
    }

    fn open(&self) -> ProfileStore {
        let codec = ProfileCodec::new(
            |text| Ok(serde_saphyr::from_str(text)?),
            |ciphertext, identity| {
                anyhow::ensure!(
                    ciphertext == ENCRYPTED.as_bytes() && identity == "fixture identity"
                );
                Ok(ORIGINAL.as_bytes().to_vec())
            },
            |_| anyhow::bail!("unexpected share links"),
        );
        ProfileStore::open(&self.database, self.io.clone(), codec).unwrap()
    }

    fn respond(&self, response: impl FnOnce() -> &'static str + Send + 'static) {
        assert!(
            self.io
                .next
                .lock()
                .unwrap()
                .replace(Box::new(response))
                .is_none()
        );
    }

    fn seed_remote(&self, store: &ProfileStore) -> ProfileId {
        self.respond(|| ORIGINAL);
        store
            .import(request(1), vec![ImportItem::Url { url: REMOTE.into() }])
            .unwrap()[0]
            .profile_id
            .clone()
            .unwrap()
    }
}

fn request(number: u8) -> RequestId {
    serde_json::from_str(&format!(
        "\"00000000-0000-0000-0000-0000000000{number:02x}\""
    ))
    .unwrap()
}

fn revision(value: &str) -> ProfileRevision {
    ProfileRevision(value.into())
}

fn draft(label: &str, content: &str) -> ProfileDraft {
    ProfileDraft {
        label: label.into(),
        format: ConfigFormat::Yaml,
        content: content.into(),
        resources: vec![],
    }
}

fn resource(id: &str, name: &str) -> ResourceRef {
    ResourceRef {
        provider: ProviderRef {
            source_id: ProfileId(id.into()),
            name: name.into(),
        },
        kind: ResourceKind::RuleProvider,
    }
}

fn inputs(store: &ProfileStore) -> ProfileInputs {
    store
        .inputs(
            revision("42"),
            SettingsOverrides::default(),
            application_rules(),
        )
        .unwrap()
}

fn application_rules() -> ApplicationRules {
    ApplicationRules {
        default_route: ApplicationRoute::Profile {},
        rules: vec![],
    }
}

fn assert_error(error: AppError, code: ErrorCode, field: &str, id: &ProfileId, retryable: bool) {
    assert_eq!(error.code, code);
    assert_eq!(error.field.as_deref(), Some(field));
    assert_eq!(error.profile_id.as_ref(), Some(id));
    assert_eq!(error.retryable, retryable);
}

#[test]
fn legacy_sqlite_opens_with_the_original_text_and_revision() {
    assert_legacy_sqlite_editor_seed("UTF-8");
}

#[test]
fn legacy_utf16_sqlite_preserves_the_utf8_editor_seed() {
    assert_legacy_sqlite_editor_seed("UTF-16le");
}

fn assert_legacy_sqlite_editor_seed(encoding: &str) {
    let fixture = Fixture::new();
    let db = Connection::open(&fixture.database).unwrap();
    db.pragma_update(None, "encoding", encoding).unwrap();
    db.execute_batch(
        "CREATE TABLE profiles (
            id INTEGER PRIMARY KEY AUTOINCREMENT, position INTEGER NOT NULL,
            enabled_order INTEGER, label TEXT NOT NULL UNIQUE, kind INTEGER NOT NULL,
            url TEXT UNIQUE, age_credential TEXT, auto_update INTEGER NOT NULL DEFAULT 0,
            interval_seconds INTEGER NOT NULL DEFAULT 86400, last_attempt INTEGER,
            last_success INTEGER, usage TEXT, last_error TEXT,
            refresh_attempt INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE profile_cache (
            profile_id INTEGER NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            revision INTEGER NOT NULL, format INTEGER NOT NULL,
            original BLOB NOT NULL, content TEXT, hash TEXT NOT NULL, counts TEXT NOT NULL,
            resources TEXT NOT NULL, credential TEXT, PRIMARY KEY (profile_id, revision)
         );
         INSERT INTO profiles (id, position, enabled_order, label, kind)
         VALUES (9007199254740993, 0, 0, 'Legacy', 2);",
    )
    .unwrap();
    let actual_encoding: String = db
        .query_row("PRAGMA encoding", [], |row| row.get(0))
        .unwrap();
    assert_eq!(actual_encoding, encoding);
    let existing = resource("9007199254740993", "legacy-set");
    db.execute(
        "INSERT INTO profile_cache (profile_id, revision, format, original, hash, counts, resources)
         VALUES (9007199254740993, 7, 0, ?1, 'legacy-cache', ?2, ?3)",
        params![
            ORIGINAL.as_bytes(),
            r#"{"proxies":0,"groups":0,"rules":1,"proxy_providers":0,"rule_providers":0}"#,
            serde_json::to_string(&[&existing]).unwrap(),
        ],
    ).unwrap();
    drop(db);

    let store = fixture.open();
    let id = ProfileId("9007199254740993".into());
    let detail = store.detail(&id).unwrap();
    assert_eq!(detail.summary.id, id);
    assert_eq!(detail.summary.label, "Legacy");
    assert_eq!(detail.summary.draft_revision, revision("7"));
    assert_eq!(detail.draft.content.as_bytes(), ORIGINAL.as_bytes());
    assert_eq!(detail.draft.resources, std::slice::from_ref(&existing));
    assert!(detail.issues.is_empty());
    assert!(store.draft_at(&id, &revision("7")).unwrap().is_none());
    let before = inputs(&store);

    let edited = "\u{feff}# 用户正在编辑，保留换行和未完成的未知字段\r\nprivate-option: [\r\n";
    let mut input = draft("Edited", edited);
    let additional = resource("700", "new-set");
    input.resources.push(additional.clone());
    let ProfileWriteReply::SaveDraft { profile } = store
        .save_draft_reply(id.clone(), detail.summary.draft_revision, input)
        .unwrap()
    else {
        panic!("unexpected write reply");
    };
    assert_eq!(profile.draft_revision, revision("8"));
    assert_eq!(profile.label, "Edited");
    drop(store);

    let store = fixture.open();
    assert_eq!(store.list().unwrap(), std::slice::from_ref(&profile));
    let detail = store.detail(&id).unwrap();
    assert_eq!(detail.summary, profile);
    assert_eq!(detail.draft.content.as_bytes(), edited.as_bytes());
    assert_eq!(detail.draft.resources, [existing, additional]);
    assert_eq!(inputs(&store), before);
    let original = store.cache_at(&id, &revision("7")).unwrap().unwrap();
    assert_eq!(original.original, ORIGINAL.as_bytes());
    assert!(store.cache_at(&id, &revision("8")).unwrap().is_none());
}

#[test]
fn editing_content_preserves_the_existing_deduplicated_label() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let register = |label: &str, url: &str| {
        store
            .register_remote(label, RemoteSubscription::new(url.to_owned()))
            .unwrap()
    };
    let name = "名".repeat(128);
    let first = register(&name, REMOTE);
    let second = register(&name, "https://drafts.example.invalid/duplicate");
    assert_eq!(second.label, format!("{name} (2)"));
    store.delete(&first.id).unwrap();

    let original = store.detail(&second.id).unwrap();
    let mut draft = original.draft;
    draft.content = REFRESHED.to_owned();
    let ProfileWriteReply::SaveDraft { profile } = store
        .save_draft_reply(second.id.clone(), original.summary.draft_revision, draft)
        .unwrap()
    else {
        panic!("unexpected write reply");
    };
    assert_eq!(profile.label, second.label);
    let detail = store.detail(&second.id).unwrap();
    assert_eq!(detail.draft.label, second.label);
    assert_eq!(detail.draft.content, REFRESHED);
}

fn save_request(
    store: &ProfileStore,
    request: RequestId,
    id: ProfileId,
    expected: &str,
    label: &str,
    text: &str,
) -> Result<flclash_contracts::config::ProfileSummary, AppError> {
    let ProfileWriteReply::SaveDraft { profile } =
        store.save_draft_request(request, id, revision(expected), draft(label, text))?
    else {
        panic!("unexpected profile write reply");
    };
    Ok(profile)
}

#[test]
fn request_replays_its_original_receipt_after_a_newer_edit_and_reopening() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    let first = save_request(&store, request(8), id.clone(), "1", "First", "one\n").unwrap();
    let latest = save_request(&store, request(9), id.clone(), "2", "Latest", "two\n").unwrap();
    drop(store);

    let store = fixture.open();
    let replay = save_request(&store, request(8), id.clone(), "1", "First", "one\n").unwrap();
    assert_eq!(replay, first);
    let detail = store.detail(&id).unwrap();
    assert_eq!(detail.summary, latest);
    assert_eq!(detail.draft.content, "two\n");
    assert!(store.draft_at(&id, &revision("4")).unwrap().is_none());
}

#[test]
fn request_id_cannot_be_reused_for_changed_content_or_a_refresh() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    let first = save_request(&store, request(8), id.clone(), "1", "First", "one\n").unwrap();
    let error = save_request(
        &store,
        request(8),
        id.clone(),
        "2",
        "Changed",
        "different\n",
    )
    .expect_err("reused request ID must not save another draft");
    assert_error(error, ErrorCode::VersionConflict, "requestId", &id, false);

    let error = store
        .refresh_request(request(8), vec![id.clone()])
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::VersionConflict);
    assert_eq!(error.field.as_deref(), Some("requestId"));
    assert!(!error.retryable);
    assert_eq!(store.detail(&id).unwrap().summary, first);
}

#[test]
fn bound_request_conflict_precedes_field_validation() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    let first = save_request(&store, request(8), id.clone(), "1", "First", "one\n").unwrap();

    let error = save_request(&store, request(8), id.clone(), "1", "", "one\n").unwrap_err();
    assert_error(error, ErrorCode::VersionConflict, "requestId", &id, false);

    let error = save_request(&store, request(9), id.clone(), "2", "", "two\n").unwrap_err();
    assert_error(error, ErrorCode::ValidationFailed, "label", &id, false);
    assert_eq!(store.detail(&id).unwrap().summary, first);
    assert!(store.draft_at(&id, &revision("3")).unwrap().is_none());

    let saved = save_request(&store, request(9), id, "2", "Corrected", "two\n").unwrap();
    assert_eq!(saved.draft_revision, revision("3"));
}

#[test]
fn concurrent_retries_from_two_connections_share_one_receipt() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let other = fixture.open();
    let id = fixture.seed_remote(&store);
    let gate = Barrier::new(3);
    let save = |connection: &ProfileStore| {
        gate.wait();
        save_request(connection, request(8), id.clone(), "1", "Renamed", "one\n")
    };
    let (left, right) = thread::scope(|scope| {
        let left = scope.spawn(|| save(&store));
        let right = scope.spawn(|| save(&other));
        gate.wait();
        (left.join().unwrap(), right.join().unwrap())
    });

    let first = left.unwrap();
    assert_eq!(right.unwrap(), first);
    assert_eq!(first.draft_revision, revision("2"));
    assert_eq!(store.detail(&id).unwrap().summary, first);
}

#[test]
fn failed_receipt_insert_rolls_back_the_draft_and_can_be_retried() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    let original = store.detail(&id).unwrap().summary;
    let db = Connection::open(&fixture.database).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_receipt BEFORE INSERT ON profile_request_results
         BEGIN SELECT RAISE(ABORT, 'injected receipt write failure'); END;",
    )
    .unwrap();

    let error = save_request(&store, request(8), id.clone(), "1", "Renamed", "one\n")
        .expect_err("the draft and its receipt must commit together");
    assert_error(error, ErrorCode::ValidationFailed, "storage", &id, true);
    assert_eq!(store.detail(&id).unwrap().summary, original);
    assert!(store.draft_at(&id, &revision("2")).unwrap().is_none());

    let rows = db
        .query_row(
            "SELECT
                 (SELECT count(*) FROM profile_requests WHERE id = ?1),
                 (SELECT count(*) FROM profile_request_results WHERE request_id = ?1)",
            [request(8).0.to_string()],
            |row| Ok((row.get::<_, u32>(0)?, row.get::<_, u32>(1)?)),
        )
        .unwrap();
    assert_eq!(rows, (0, 0));

    db.execute_batch("DROP TRIGGER reject_receipt;").unwrap();
    let saved = save_request(&store, request(8), id.clone(), "1", "Renamed", "one\n").unwrap();
    assert_eq!(saved.draft_revision, revision("2"));
    assert_eq!(saved.label, "Renamed");
    assert_eq!(store.detail(&id).unwrap().summary, saved);
}

#[test]
fn cacheless_profile_can_save_from_zero_without_becoming_a_runtime_source() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = store
        .register_remote("Pending", RemoteSubscription::new(REMOTE.into()))
        .unwrap()
        .id;
    store.set_enabled(std::slice::from_ref(&id)).unwrap();
    let detail = store.detail(&id).unwrap();
    assert_eq!(detail.summary.draft_revision, revision("0"));
    assert!(detail.draft.content.is_empty());
    let mut edited = draft("Pending", "ss://edited\n");
    edited.format = ConfigFormat::ProxyList;
    assert_eq!(
        store
            .save_draft(id.clone(), detail.summary.draft_revision, edited)
            .unwrap(),
        revision("1")
    );
    assert_eq!(store.list().unwrap()[0].format, ConfigFormat::ProxyList);
    assert_eq!(
        store.detail(&id).unwrap().draft.format,
        ConfigFormat::ProxyList
    );
    assert!(store.cache(&id).unwrap().is_none());
    let runtime = inputs(&store);
    assert_eq!(runtime.enabled_ids, [id]);
    assert!(runtime.sources.is_empty());
}

#[test]
fn failed_insert_rolls_back_the_draft_and_label() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    let first = store
        .save_draft(id.clone(), revision("1"), draft("First", "first\n"))
        .unwrap();
    let db = Connection::open(&fixture.database).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_draft AFTER INSERT ON profile_drafts
         BEGIN SELECT RAISE(FAIL, 'injected write failure'); END;",
    )
    .unwrap();
    let error = store
        .save_draft(id.clone(), first.clone(), draft("Second", "second\n"))
        .unwrap_err();
    assert_error(error, ErrorCode::ValidationFailed, "storage", &id, true);
    let detail = store.detail(&id).unwrap();
    assert_eq!(detail.summary.draft_revision, first);
    assert_eq!(detail.summary.label, "First");
    assert_eq!(detail.draft.content, "first\n");
    assert!(store.draft_at(&id, &revision("3")).unwrap().is_none());
    db.execute_batch("DROP TRIGGER reject_draft;").unwrap();
    assert_eq!(
        store
            .save_draft(id, first, draft("Second", "second\n"))
            .unwrap(),
        revision("3")
    );
}

#[test]
fn writers_with_the_same_expected_revision_commit_once_across_connections() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let other = fixture.open();
    let id = fixture.seed_remote(&store);
    let start = Barrier::new(2);
    let save = |writer: &ProfileStore, label| {
        start.wait();
        writer.save_draft(id.clone(), revision("1"), draft(label, label))
    };
    let (winner, loser) = thread::scope(|scope| {
        let a = scope.spawn(|| save(&store, "A"));
        let b = scope.spawn(|| save(&other, "B"));
        match (a.join().unwrap(), b.join().unwrap()) {
            (Ok(saved), Err(error)) => {
                assert_eq!(saved, revision("2"));
                ("A", error)
            }
            (Err(error), Ok(saved)) => {
                assert_eq!(saved, revision("2"));
                ("B", error)
            }
            results => panic!("expected one commit and one conflict, got {results:?}"),
        }
    });
    assert_error(loser, ErrorCode::VersionConflict, "expected", &id, true);
    let detail = store.detail(&id).unwrap();
    assert_eq!(detail.summary.draft_revision, revision("2"));
    assert_eq!(detail.summary.label, winner);
    assert_eq!(detail.draft.content, winner);
    assert!(store.draft_at(&id, &revision("3")).unwrap().is_none());
}

#[test]
fn refresh_committed_after_an_edit_updates_only_the_cache_revision() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let refresher = fixture.open();
    let id = fixture.seed_remote(&store);
    store.set_enabled(std::slice::from_ref(&id)).unwrap();
    let (started, downloading) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    fixture.respond(move || {
        started.send(()).unwrap();
        resumed.recv_timeout(TIMEOUT).unwrap();
        REFRESHED
    });
    let outcome = thread::scope(|scope| {
        let refresh = scope.spawn(|| {
            refresher
                .refresh_request(request(2), vec![id.clone()])
                .unwrap()
                .remove(0)
        });
        downloading.recv_timeout(TIMEOUT).unwrap();
        let saved = store
            .save_draft(id.clone(), revision("1"), draft("Edited", "first\n"))
            .unwrap();
        assert_eq!(saved, revision("2"));
        assert_eq!(
            store
                .save_draft(id.clone(), saved, draft("Edited", "second\n"))
                .unwrap(),
            revision("3")
        );
        assert_eq!(inputs(&store).sources[0].content, ORIGINAL);
        resume.send(()).unwrap();
        refresh.join().unwrap()
    });
    assert_eq!(outcome.status, RefreshStatus::Updated);
    assert_eq!(outcome.cached_revision, Some(revision("2")));
    let ProfileWriteReply::Refresh { profiles, issues } = RefreshOutcome::wire_reply(vec![outcome])
    else {
        panic!("unexpected refresh reply");
    };
    assert!(issues.is_empty());
    assert_eq!(profiles[0].draft_revision, revision("3"));
    assert_eq!(inputs(&store).sources[0].revision, revision("2"));
    assert_eq!(inputs(&store).sources[0].content, REFRESHED);
    drop(store);
    drop(refresher);

    let store = fixture.open();
    let detail = store.detail(&id).unwrap();
    assert_eq!(detail.summary.draft_revision, revision("3"));
    assert_eq!(detail.draft.content, "second\n");
    assert_eq!(
        store
            .draft_at(&id, &revision("2"))
            .unwrap()
            .unwrap()
            .content,
        "first\n"
    );
    assert_eq!(
        store
            .cache_at(&id, &revision("2"))
            .unwrap()
            .unwrap()
            .original,
        REFRESHED.as_bytes()
    );
    assert_eq!(
        store
            .cache_at(&id, &revision("1"))
            .unwrap()
            .unwrap()
            .original,
        ORIGINAL.as_bytes()
    );

    fixture.respond(|| ORIGINAL);
    let refreshed = store.refresh(vec![id.clone()]).unwrap().remove(0);
    assert_eq!(refreshed.cached_revision, Some(revision("3")));
    assert_eq!(refreshed.profile.unwrap().draft_revision, revision("3"));
    assert!(store.cache_at(&id, &revision("1")).unwrap().is_none());
    assert_eq!(
        store
            .save_draft(
                id.clone(),
                detail.summary.draft_revision,
                draft("Edited", "third\n")
            )
            .unwrap(),
        revision("4")
    );
    assert_eq!(
        store
            .draft_at(&id, &revision("2"))
            .unwrap()
            .unwrap()
            .content,
        "first\n"
    );
}

#[test]
fn refresh_committed_before_the_first_save_invalidates_the_cache_based_revision() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    let loaded = store.detail(&id).unwrap();
    fixture.respond(|| REFRESHED);
    fixture.open().refresh(vec![id.clone()]).unwrap();
    let error = store
        .save_draft(id.clone(), loaded.summary.draft_revision, loaded.draft)
        .unwrap_err();
    assert_error(error, ErrorCode::VersionConflict, "expected", &id, true);
    let current = store.detail(&id).unwrap();
    assert_eq!(current.summary.draft_revision, revision("2"));
    assert_eq!(current.draft.content, REFRESHED);
    assert!(store.draft_at(&id, &revision("2")).unwrap().is_none());
}

#[test]
fn rename_invalidates_an_open_editor_without_freezing_its_download_source() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    let loaded = store.detail(&id).unwrap();
    let renamed = store.rename(&id, "Renamed").unwrap();
    assert_eq!(renamed.draft_revision, revision("2"));
    let error = store
        .save_draft(id.clone(), loaded.summary.draft_revision, loaded.draft)
        .unwrap_err();
    assert_error(error, ErrorCode::VersionConflict, "expected", &id, true);
    fixture.respond(|| REFRESHED);
    let refreshed = store.refresh(vec![id.clone()]).unwrap().remove(0);
    assert_eq!(refreshed.cached_revision, Some(revision("2")));
    let detail = store.detail(&id).unwrap();
    assert_eq!(detail.summary.draft_revision, revision("3"));
    assert_eq!(detail.draft.content, REFRESHED);
    assert_eq!(detail.draft.label, "Renamed");

    let saved = store
        .save_draft(
            id.clone(),
            detail.summary.draft_revision,
            draft("Saved", "edited\n"),
        )
        .unwrap();
    let renamed = store.rename(&id, "Later").unwrap();
    assert_eq!(saved, revision("4"));
    assert_eq!(renamed.draft_revision, revision("5"));
    assert_eq!(store.draft_at(&id, &saved).unwrap().unwrap().label, "Saved");
    let detail = store.detail(&id).unwrap();
    assert_eq!(detail.draft.label, "Later");
    assert_eq!(detail.draft.content, "edited\n");
}

#[test]
fn deletion_removes_saved_versions_and_prevents_stale_saves_after_reopen() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    let first = store
        .save_draft(id.clone(), revision("1"), draft("First", "first\n"))
        .unwrap();
    let second = store
        .save_draft(id.clone(), first.clone(), draft("Second", "second\n"))
        .unwrap();
    drop(store);
    let store = fixture.open();
    assert_eq!(
        store.draft_at(&id, &first).unwrap().unwrap().content,
        "first\n"
    );
    assert_eq!(store.detail(&id).unwrap().draft.content, "second\n");
    fixture.open().delete(&id).unwrap();
    drop(store);

    let store = fixture.open();
    assert!(store.list().unwrap().is_empty());
    assert!(store.draft_at(&id, &first).unwrap().is_none());
    assert!(store.draft_at(&id, &second).unwrap().is_none());
    assert!(store.cache_at(&id, &revision("1")).unwrap().is_none());
    assert_error(
        store.detail(&id).err().unwrap(),
        ErrorCode::ValidationFailed,
        "id",
        &id,
        false,
    );
    let error = store
        .save_draft(id.clone(), second, draft("Deleted", "stale"))
        .unwrap_err();
    assert_error(error, ErrorCode::ValidationFailed, "id", &id, false);
}

#[test]
fn stopped_apply_cannot_approve_a_checked_revision_after_a_refresh() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    store.set_enabled(std::slice::from_ref(&id)).unwrap();
    let original_revision = store.profile_config_revisions().unwrap().0;
    let label_only = store
        .save_draft(
            id.clone(),
            revision("1"),
            draft("Renamed", &ORIGINAL.replace("\r\n", "\n")),
        )
        .unwrap();
    assert_eq!(
        store.profile_config_revisions().unwrap().0,
        original_revision
    );
    let edited = "rules: ['MATCH,DIRECT']\nmixed-port: 41234\n";
    let draft_revision = store
        .save_draft(id.clone(), label_only, draft("Renamed", edited))
        .unwrap();
    let saved = store.profile_config_revisions().unwrap().0;
    let (candidate, authored) = store
        .stopped_apply_candidate(&saved, SettingsOverrides::default())
        .unwrap();
    assert_eq!(authored, std::slice::from_ref(&id));
    assert_eq!(candidate.sources[0].revision, draft_revision);
    assert_eq!(candidate.sources[0].content, edited);
    fixture.respond(|| REFRESHED);
    let refresher = fixture.open();
    refresher.refresh(vec![id.clone()]).unwrap();
    assert_eq!(
        store.config_source(&id).unwrap().unwrap().content,
        REFRESHED
    );
    let mut receipt = ApplyReceipt {
        saved_revision: saved.clone(),
        effect: ApplyEffect::DraftOnly,
        running_revision: None,
        active_source_ids: vec![],
        issues: vec![],
    };
    let error = store
        .apply_enabled_request(request(8), &saved, &receipt)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::VersionConflict);
    assert_eq!(error.field.as_deref(), Some("revision"));
    let (refreshed, applied) = store.profile_config_revisions().unwrap();
    assert!(applied.is_none());
    assert_ne!(refreshed, saved);
    receipt.saved_revision = refreshed.clone();
    let (checked, _) = store
        .stopped_apply_candidate(&refreshed, SettingsOverrides::default())
        .unwrap();
    assert_eq!(checked.sources, candidate.sources);
    store
        .apply_enabled_request(request(8), &refreshed, &receipt)
        .unwrap();
    drop(store);
    let reopened = fixture.open();
    let applied = reopened
        .applied_inputs(SettingsOverrides::default())
        .unwrap()
        .unwrap();
    assert_eq!(applied.sources, candidate.sources);
    assert_eq!(
        reopened.config_source(&id).unwrap().unwrap().content,
        REFRESHED
    );
}

#[test]
fn subscription_list_writes_preserve_selection_and_invalidate_a_removed_applied_source() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let first = fixture.seed_remote(&store);
    let second = store
        .register_remote("Second", RemoteSubscription::new("https://second.example.invalid/config".into()))
        .unwrap().id;
    let selected = [first.clone(), second.clone()];
    let ordered = [second.clone(), first.clone()];
    store.set_enabled(&selected).unwrap();

    let reorder = store.reorder_request(request(100), &selected, &ordered).unwrap();
    let ProfileWriteReply::Reorder { list } = &reorder else { panic!("expected reordered list") };
    assert!(list.profiles.iter().map(|profile| &profile.id).eq(&ordered));
    assert_eq!(list.enabled_ids, selected);
    let error = store.reorder_request(request(101), &selected, &ordered).unwrap_err();
    assert_eq!(error.code, ErrorCode::VersionConflict);
    let saved = store.profile_config_revisions().unwrap().0;
    let receipt = ApplyReceipt {
        saved_revision: saved.clone(),
        effect: ApplyEffect::DraftOnly,
        running_revision: None,
        active_source_ids: Vec::new(),
        issues: Vec::new(),
    };
    store.apply_enabled_request(request(102), &saved, &receipt).unwrap();
    assert_eq!(store.profile_boot_state().unwrap().1.unwrap().0, first);

    let expected = &list.profiles[1].draft_revision;
    let stale = store.delete_request(request(103), first.clone(), &revision("999")).unwrap_err();
    assert_eq!(stale.code, ErrorCode::VersionConflict);
    assert_eq!(store.profile_boot_state().unwrap().1.unwrap().0, first);
    let deleted = store.delete_request(request(104), first.clone(), expected).unwrap();
    let (ProfileWriteReply::Delete { id, list }, true) = &deleted else {
        panic!("expected prepared configuration to be invalidated")
    };
    assert_eq!(id, &first);
    assert_eq!(list.enabled_ids, [second.clone()]);
    assert!(list.profiles.iter().map(|profile| &profile.id).eq([&second]));

    drop(store);
    let reopened = fixture.open();
    assert!(reopened.profile_boot_state().unwrap().1.is_none());
    assert!(reopened.applied_inputs(SettingsOverrides::default()).unwrap().is_none());
    assert_eq!(reopened.delete_request(request(104), first, expected).unwrap(), deleted);
    assert_eq!(reopened.reorder_request(request(100), &selected, &ordered).unwrap(), reorder);
}

#[test]
fn network_overrides_are_applied_only_with_the_selected_configuration_revision() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    store.set_enabled(&[id.clone()]).unwrap();
    let original = store.profile_config_revisions().unwrap().0;
    let receipt = |saved_revision| ApplyReceipt {
        saved_revision,
        running_revision: None,
        active_source_ids: vec![],
        effect: ApplyEffect::DraftOnly,
        issues: vec![],
    };
    store
        .apply_enabled_request(request(101), &original, &receipt(original.clone()))
        .unwrap();
    let save = |store: &ProfileStore, request_id, overrides| {
        let settings = store.settings().unwrap();
        store.save_settings(
            request(request_id),
            &settings.revision,
            &SettingsPatch {
                network: Some(NetworkSettings {
                    overrides: Some(overrides),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ActiveConfig {
                primary_profile: Some(id.clone()),
                active_source_ids: vec![id.clone()],
                saved_revision: Some(original.clone()),
                running_revision: Some(original.clone()),
                latest_apply: None,
            },
            |_| unreachable!(),
        )
    };
    let overrides = SettingsOverrides {
        mixed_port: Some(41234),
        ipv6: Some(false),
        dns: Some(DnsOverrides {
            servers: vec![],
            bootstrap_servers: vec!["192.0.2.53".into()],
            hosts: vec![],
        }),
        ..Default::default()
    };
    assert_eq!(save(&store, 102, overrides.clone()).unwrap().effect, ApplyEffect::DraftOnly);
    let (saved, applied) = store.profile_config_revisions().unwrap();
    assert_ne!(saved, original);
    assert_eq!(applied, Some(original.clone()));
    drop(store);

    let reopened = fixture.open();
    assert_eq!(reopened.settings().unwrap().network.overrides, Some(overrides.clone()));
    assert_eq!(
        reopened.applied_inputs(SettingsOverrides::default()).unwrap().unwrap().overrides,
        SettingsOverrides::default(),
    );
    let (candidate, _) = reopened.stopped_apply_candidate(&saved, SettingsOverrides::default()).unwrap();
    assert_eq!(candidate.overrides, overrides);
    reopened.apply_enabled_request(request(103), &saved, &receipt(saved.clone())).unwrap();
    drop(reopened);

    let reopened = fixture.open();
    assert_eq!(reopened.applied_inputs(SettingsOverrides::default()).unwrap().unwrap().overrides, overrides);
    assert_eq!(save(&reopened, 104, SettingsOverrides::default()).unwrap().effect, ApplyEffect::DraftOnly);
    assert_eq!(reopened.settings().unwrap().network.overrides, None);
    assert_eq!(reopened.applied_inputs(SettingsOverrides::default()).unwrap().unwrap().overrides, overrides);
    let cleared = reopened.profile_config_revisions().unwrap().0;
    reopened.apply_enabled_request(request(105), &cleared, &receipt(cleared.clone())).unwrap();
    assert_eq!(
        reopened.applied_inputs(SettingsOverrides::default()).unwrap().unwrap().overrides,
        SettingsOverrides::default(),
    );
}

#[test]
fn tun_preference_survives_reopen_and_requires_reconnect_only_while_running() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let initial = store.settings().unwrap();
    let profile_revisions = store.profile_config_revisions().unwrap();
    assert_eq!(initial.network.tun, None);

    let stopped = ActiveConfig {
        primary_profile: None,
        active_source_ids: Vec::new(),
        saved_revision: None,
        running_revision: None,
        latest_apply: None,
    };
    let patch_tun = |enabled| SettingsPatch {
        network: Some(NetworkSettings {
            tun: Some(enabled),
            ..Default::default()
        }),
        ..Default::default()
    };
    let saved = store
        .save_settings(
            request(106),
            &initial.revision,
            &patch_tun(true),
            ActiveConfig {
                running_revision: Some(profile_revisions.0.clone()),
                ..stopped.clone()
            },
            |_| unreachable!(),
        )
        .unwrap();
    assert_eq!(saved.effect, ApplyEffect::ReconnectRequired);
    assert_ne!(saved.saved_revision, initial.revision);
    drop(store);

    let store = fixture.open();
    let reopened = store.settings().unwrap();
    assert_eq!(reopened.revision, saved.saved_revision);
    assert_eq!(reopened.network.tun, Some(true));
    let unrelated = store
        .save_settings(
            request(107),
            &reopened.revision,
            &SettingsPatch {
                network: Some(NetworkSettings {
                    subscription_check_certificate: Some(false),
                    ..Default::default()
                }),
                ..Default::default()
            },
            stopped.clone(),
            |_| unreachable!(),
        )
        .unwrap();
    assert_eq!(unrelated.effect, ApplyEffect::LiveUpdate);
    assert_eq!(store.settings().unwrap().network.tun, Some(true));

    let disabled = store
        .save_settings(
            request(108),
            &unrelated.saved_revision,
            &patch_tun(false),
            stopped,
            |_| unreachable!(),
        )
        .unwrap();
    assert_eq!(disabled.effect, ApplyEffect::DraftOnly);
    assert_eq!(store.settings().unwrap().network.tun, Some(false));
    assert_eq!(store.profile_config_revisions().unwrap(), profile_revisions);
}

#[test]
fn an_upgraded_draft_with_a_pruned_editor_seed_requires_confirmation() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    store.set_enabled(std::slice::from_ref(&id)).unwrap();
    let approved = store.profile_config_revisions().unwrap().0;
    let receipt = ApplyReceipt {
        saved_revision: approved.clone(),
        running_revision: None,
        active_source_ids: vec![],
        issues: vec![],
        effect: ApplyEffect::DraftOnly,
    };
    store
        .apply_enabled_request(request(9), &approved, &receipt)
        .unwrap();
    let edited = "mixed-port: 41234\nrules: ['MATCH,DIRECT']\n";
    let draft_revision = store
        .save_draft(id.clone(), revision("1"), draft("Edited", edited))
        .unwrap();
    for content in [REFRESHED, "rules: ['MATCH,REJECT']\nmode: rule\n"] {
        fixture.respond(move || content);
        store.refresh(vec![id.clone()]).unwrap();
    }
    assert!(store.cache_at(&id, &revision("1")).unwrap().is_none());
    drop(store);
    let previous_schema = Connection::open(&fixture.database).unwrap();
    previous_schema
        .execute_batch("ALTER TABLE profiles DROP COLUMN effective_draft_revision")
        .unwrap();
    drop(previous_schema);

    let upgraded = fixture.open();
    let (saved, applied) = upgraded.profile_config_revisions().unwrap();
    assert_eq!(applied, Some(approved.clone()));
    assert_eq!(
        upgraded
            .profile_apply_receipt(&request(9), &approved, &approved)
            .unwrap(),
        Some(receipt)
    );
    let old_inputs = upgraded
        .applied_inputs(SettingsOverrides::default())
        .unwrap()
        .unwrap();
    assert_eq!(old_inputs.sources[0].content, ORIGINAL);
    let error = upgraded
        .stopped_apply_candidate(&saved, SettingsOverrides::default())
        .err()
        .unwrap();
    assert_error(
        error,
        ErrorCode::ValidationFailed,
        "draftConfirmation",
        &id,
        false,
    );
    let detail = upgraded.detail(&id).unwrap();
    assert_eq!(detail.summary.draft_revision, draft_revision);
    assert_eq!(detail.draft.content, edited);
    assert_error(
        detail.issues[0].clone(),
        ErrorCode::ValidationFailed,
        "draftConfirmation",
        &id,
        false,
    );

    upgraded
        .save_draft(id.clone(), draft_revision, detail.draft)
        .unwrap();
    let (confirmed, applied) = upgraded.profile_config_revisions().unwrap();
    assert_ne!(confirmed, saved);
    assert_eq!(applied, Some(approved));
    let (candidate, authored) = upgraded
        .stopped_apply_candidate(&confirmed, SettingsOverrides::default())
        .unwrap();
    assert_eq!(candidate.sources[0].content, edited);
    assert_eq!(authored, [id]);
}

#[test]
fn protected_proxy_template_can_be_saved_without_resolving_its_password() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = store
        .import_local_proxy(
            request(1),
            LocalProxy {
                label: "Local".into(),
                kind: LocalProxyKind::Socks5,
                host: "node.example.invalid".into(),
                port: 1080,
                username: Some("fixture-user".into()),
                password: Some("fixture-password".into()),
            },
        )
        .unwrap()
        .profile_id
        .unwrap();
    let detail = store.detail(&id).unwrap();
    let template = detail.draft.content.clone();
    assert!(template.contains("<stored credential>"));
    assert!(!template.contains("fixture-password"));
    let mut edited = detail.draft;
    edited.content.push_str("\r\n");
    store
        .save_draft(id.clone(), detail.summary.draft_revision, edited)
        .unwrap();
    assert_eq!(
        store.detail(&id).unwrap().draft.content,
        format!("{template}\r\n")
    );
    assert_eq!(fixture.io.credential_reads.load(Ordering::Relaxed), 0);
    assert_eq!(
        store.cache(&id).unwrap().unwrap().original,
        template.as_bytes()
    );
    assert!(
        store
            .config_source(&id)
            .unwrap()
            .unwrap()
            .content
            .contains("fixture-password")
    );
    store.set_enabled(std::slice::from_ref(&id)).unwrap();
    let revision = store.profile_config_revisions().unwrap().0;
    let error = store
        .stopped_apply_candidate(&revision, SettingsOverrides::default())
        .err()
        .unwrap();
    assert_error(error, ErrorCode::UnsupportedConfig, "password", &id, false);
}

#[test]
fn encrypted_cache_stays_opaque_to_the_editor() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = store
        .import_with_options(
            request(1),
            vec![ImportItem::Text {
                content: ENCRYPTED.into(),
            }],
            vec![ImportOptions {
                label: None,
                age_credential: Some(CredentialRef(request(7).0)),
            }],
        )
        .unwrap()[0]
        .profile_id
        .clone()
        .unwrap();
    let detail = store.detail(&id).unwrap();
    assert!(detail.draft.content.is_empty());
    assert_eq!(detail.issues.len(), 1);
    let (_, extension, bytes) = store.export_profile(&id, &detail.summary.draft_revision).unwrap();
    assert_eq!(extension, "age");
    assert_eq!(bytes.as_slice(), ENCRYPTED.as_bytes());
    assert_error(
        detail.issues[0].clone(),
        ErrorCode::PermissionDenied,
        "ageCredential",
        &id,
        false,
    );
    store
        .save_draft(
            id.clone(),
            detail.summary.draft_revision,
            draft("Separate", "rules: []\n"),
        )
        .unwrap();
    assert_eq!(fixture.io.credential_reads.load(Ordering::Relaxed), 1);
    let detail = store.detail(&id).unwrap();
    assert_eq!(detail.draft.content, "rules: []\n");
    let (label, extension, bytes) = store.export_profile(&id, &detail.summary.draft_revision).unwrap();
    assert_eq!((label.as_str(), extension, bytes.as_slice()), ("Separate", "yaml", b"rules: []\n".as_slice()));
    assert_eq!(fixture.io.credential_reads.load(Ordering::Relaxed), 1);
    assert_eq!(
        store.cache(&id).unwrap().unwrap().original,
        ENCRYPTED.as_bytes()
    );
    assert_eq!(store.config_source(&id).unwrap().unwrap().content, ORIGINAL);
    store.set_enabled(std::slice::from_ref(&id)).unwrap();
    let revision = store.profile_config_revisions().unwrap().0;
    let error = store
        .stopped_apply_candidate(&revision, SettingsOverrides::default())
        .err()
        .unwrap();
    assert_error(
        error,
        ErrorCode::UnsupportedConfig,
        "ageCredential",
        &id,
        false,
    );
    let database = std::fs::read(&fixture.database).unwrap();
    assert!(
        !database
            .windows(ORIGINAL.len())
            .any(|bytes| bytes == ORIGINAL.as_bytes())
    );
}

#[test]
fn malformed_expected_revision_and_invalid_fields_leave_the_editor_unchanged() {
    let fixture = Fixture::new();
    let store = fixture.open();
    let id = fixture.seed_remote(&store);
    let mut invalid_ref = draft("Edited", "rules: []");
    invalid_ref
        .resources
        .push(resource("not-an-id", "unusable"));
    for (expected, payload, field) in [
        ("01", draft("Edited", "rules: []"), "expected"),
        ("1", draft(" \n", "rules: []"), "label"),
        ("1", invalid_ref, "resources"),
    ] {
        let error = store
            .save_draft(id.clone(), revision(expected), payload)
            .unwrap_err();
        assert_error(error, ErrorCode::ValidationFailed, field, &id, false);
    }
    assert_eq!(
        store.detail(&id).unwrap().summary.draft_revision,
        revision("1")
    );
}
