use flclash_config_data::{
    Download, DownloadRequest, DownloadSettings, GrantedFile, ImportOptions, ImportStatus,
    LocalProxy, LocalProxyKind, MAX_PROFILE_BYTES, ProfileCodec, ProfileIo, ProfileStore,
    RefreshStatus, RemoteSubscription, SourceAccessError, SourceKind, SubscriptionIdentityChange,
    SubscriptionRepair, SubscriptionRoute, clipboard_items,
};
use flclash_contracts::{
    config::{
        ApplicationRoute, ApplicationRules, ApplyEffect, ApplyReceipt, ConfigFormat, ImportItem, ProfileDraft,
        SettingsOverrides,
    },
    model::{CredentialRef, DurationSeconds, ErrorCode, FileGrant, Mode, ProfileId, ProfileRevision, RequestId},
    wire::ProfileWriteReply,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{Cursor, Read, Write},
    path::PathBuf,
    process::{Command, exit},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};
use tempfile::tempdir;
use url::Url;
use zeroize::Zeroizing;

const GOOD: &[u8] = b"# preserve original bytes\r\nrules:\r\n  - MATCH,DIRECT\r\n";
const NEW: &[u8] = b"rules: ['MATCH,REJECT']\n";
const ALPHA: &str = "https://alpha.example.invalid/private";
const BETA: &str = "https://beta.example.invalid/another";
const ENCRYPTED: &[u8] = b"age-encryption.org/v1\nopaque fixture";
const INVALID_LINK: &str = "socks5://node.example.invalid:0#Zero";
const VALID_LINK: &str = "socks5://sample:secret@node.example.invalid:1080#Friendly";
const LOCAL_PASSWORD: &str = "synthetic-local-password";

type Reply = Result<Download, SourceAccessError>;
type Response = Box<dyn FnOnce(DownloadRequest<'_>) -> Reply + Send>;
#[derive(Default)]
struct FixtureIo {
    downloads: Mutex<HashMap<String, VecDeque<Response>>>,
    grants: Mutex<HashMap<FileGrant, PathBuf>>,
    expired_grant: Mutex<Option<FileGrant>>,
    identities: Mutex<HashMap<CredentialRef, &'static str>>,
    credentials: Mutex<FixtureCredentials>,
    on_credential_read: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

#[derive(Default)]
struct FixtureCredentials {
    next: u8,
    values: HashMap<CredentialRef, Zeroizing<String>>,
    unavailable: bool,
    reads: usize,
}

impl FixtureIo {
    fn queue(&self, url: &str, response: Reply) {
        self.respond(url, move |_| response);
    }

    fn respond(
        &self,
        url: &str,
        response: impl FnOnce(DownloadRequest<'_>) -> Reply + Send + 'static,
    ) {
        self.downloads
            .lock()
            .unwrap()
            .entry(url.into())
            .or_default()
            .push_back(Box::new(response));
    }
}

impl ProfileIo for FixtureIo {
    fn download_settings(&self, url: &Url) -> Result<DownloadSettings, SourceAccessError> {
        assert!(url.username().is_empty() && url.password().is_none());
        let mut settings = DownloadSettings::direct("FlClashX Test".into());
        if url.host_str() == Some("auth.example.invalid") {
            settings.route = SubscriptionRoute::ApplicationProxy {
                port: 7890,
                credential: Some(credential(2)),
            };
            settings.check_certificate = false;
        }
        Ok(settings)
    }

    fn download(&self, request: DownloadRequest<'_>) -> Result<Download, SourceAccessError> {
        assert_eq!(request.settings.user_agent, "FlClashX Test");
        assert_eq!(request.timeout, Duration::from_secs(20));
        assert_eq!(request.max_bytes, MAX_PROFILE_BYTES);
        let response = self
            .downloads
            .lock()
            .unwrap()
            .get_mut(request.url.as_str())
            .and_then(VecDeque::pop_front)
            .expect("unplanned download");
        response(request)
    }

    fn open_grant(&self, grant: &FileGrant) -> Result<GrantedFile, SourceAccessError> {
        if self.expired_grant.lock().unwrap().as_ref() == Some(grant) {
            return Err(SourceAccessError::Expired);
        }
        let path = self
            .grants
            .lock()
            .unwrap()
            .get(grant)
            .cloned()
            .ok_or(SourceAccessError::PermissionDenied)?;
        let body = File::open(&path).map_err(|_| SourceAccessError::PermissionDenied)?;
        Ok(GrantedFile {
            display_name: path.to_string_lossy().into(),
            body: Box::new(body),
        })
    }

    fn age_identity(
        &self,
        reference: &CredentialRef,
    ) -> Result<Zeroizing<String>, SourceAccessError> {
        let existing = self.identities
            .lock()
            .unwrap()
            .get(reference)
            .map(|identity| Zeroizing::new((*identity).into()));
        match existing {
            Some(identity) => Ok(identity),
            None => self.resolve_credential(reference),
        }
    }

    fn store_credential(&self, value: &str) -> Result<CredentialRef, SourceAccessError> {
        let mut credentials = self.credentials.lock().unwrap();
        if credentials.unavailable {
            return Err(SourceAccessError::Unavailable);
        }
        credentials.next += 1;
        let reference = credential(credentials.next);
        credentials
            .values
            .insert(reference.clone(), Zeroizing::new(value.into()));
        Ok(reference)
    }

    fn resolve_credential(
        &self,
        reference: &CredentialRef,
    ) -> Result<Zeroizing<String>, SourceAccessError> {
        let on_read = self.on_credential_read.lock().unwrap().take();
        if let Some(on_read) = on_read {
            on_read();
        }
        let mut credentials = self.credentials.lock().unwrap();
        credentials.reads += 1;
        credentials
            .values
            .get(reference)
            .cloned()
            .ok_or(SourceAccessError::PermissionDenied)
    }

    fn discard_credential(&self, reference: &CredentialRef) {
        self.credentials.lock().unwrap().values.remove(reference);
    }
}

fn profile_routes() -> ApplicationRules {
    ApplicationRules {
        default_route: ApplicationRoute::Profile {},
        rules: Vec::new(),
    }
}

#[test]
fn distinct_profile_and_rule_order() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    io.queue(ALPHA, Ok(download(GOOD)));
    io.queue(BETA, Ok(download(NEW)));
    let store = ProfileStore::open(&temp.path().join("profiles.sqlite"), io, codec()).unwrap();
    let unused = ImportItem::Draft {
        draft: ProfileDraft {
            label: "Unused".into(),
            format: ConfigFormat::Yaml,
            content: "rules: ['MATCH,Unused']".into(),
            resources: vec![],
        },
    };
    let results = store
        .import(request(1), vec![url(ALPHA), unused, url(BETA)])
        .unwrap();
    let a = results[0].profile_id.clone().unwrap();
    let b = results[2].profile_id.clone().unwrap();
    let missing = store
        .register_remote(
            "Pending",
            RemoteSubscription::new("https://pending.example.invalid/profile".into()),
        )
        .unwrap()
        .id;
    let requested = [b.clone(), missing, a.clone()];
    store.set_enabled(&requested).unwrap();
    let revision = ProfileRevision("42".into());
    let overrides = SettingsOverrides {
        mode: Some(Mode::Rule),
        ..SettingsOverrides::default()
    };
    let routes = profile_routes();
    let inputs = store
        .inputs(revision.clone(), overrides.clone(), routes.clone())
        .unwrap();
    assert_eq!(inputs.enabled_ids, requested);
    assert_eq!(
        inputs.sources,
        [
            store.config_source(&a).unwrap().unwrap(),
            store.config_source(&b).unwrap().unwrap(),
        ]
    );
    assert_eq!(inputs.base_revision, revision);
    assert_eq!(inputs.overrides, overrides);
    assert_eq!(inputs.application_rules, routes);
}

#[test]
fn inputs_read_one_snapshot_before_resolving_credentials() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store =
        ProfileStore::open(&temp.path().join("profiles.sqlite"), io.clone(), codec()).unwrap();
    let local = store
        .import_local_proxy(request(1), authenticated_local_proxy())
        .unwrap()
        .profile_id
        .unwrap();
    io.queue(BETA, Ok(download(GOOD)));
    let remote = store
        .import(request(2), vec![url(BETA)])
        .unwrap()
        .remove(0)
        .profile_id
        .unwrap();
    store.set_enabled(&[local.clone(), remote.clone()]).unwrap();
    let prior = store.config_source(&remote).unwrap().unwrap();
    let (reading_tx, reading_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    *io.on_credential_read.lock().unwrap() = Some(Box::new(move || {
        reading_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }));
    let inputs = thread::scope(|scope| {
        let capture = scope.spawn(|| {
            store.inputs(
                ProfileRevision("12".into()),
                SettingsOverrides::default(),
                profile_routes(),
            )
        });
        reading_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        io.queue(BETA, Ok(download(NEW)));
        assert_eq!(
            store
                .refresh_request(request(3), vec![remote.clone()])
                .unwrap()[0]
                .status,
            RefreshStatus::Updated
        );
        store.set_enabled(std::slice::from_ref(&remote)).unwrap();
        release_tx.send(()).unwrap();
        capture.join().unwrap().unwrap()
    });
    assert_eq!(inputs.enabled_ids, [local.clone(), remote.clone()]);
    assert_eq!(inputs.sources[0].id, local);
    assert!(inputs.sources[0].content.contains(LOCAL_PASSWORD));
    assert!(!format!("{inputs:?}").contains(LOCAL_PASSWORD));
    assert_eq!(inputs.sources[1], prior);
    assert_ne!(
        store.config_source(&remote).unwrap().unwrap().revision,
        prior.revision
    );
}

fn download(bytes: &[u8]) -> Download {
    Download {
        body: Box::new(Cursor::new(bytes.to_vec())),
        disposition: None,
        subscription_userinfo: None,
        profile_title: None,
    }
}

#[test]
fn repairing_a_subscription_commits_only_after_validating_the_replacement() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&path, io.clone(), codec()).unwrap();
    io.queue(ALPHA, Ok(download(GOOD)));
    let id = store.import_selecting_identity(request(1), vec![url(ALPHA)], Some("Keep this name".into()), &|_| {
        panic!("plain import must not request a credential")
    }).unwrap().remove(0).profile_id.unwrap();
    store.set_enabled(std::slice::from_ref(&id)).unwrap();
    let before = store.metadata(&id).unwrap();
    let revision = store.profile_config_revisions().unwrap().0;
    store.apply_enabled_request(request(2), &revision, &ApplyReceipt {
        saved_revision: revision.clone(), running_revision: None, active_source_ids: vec![],
        effect: ApplyEffect::DraftOnly, issues: vec![],
    }).unwrap();
    let deep_link = format!("clash://install-config?url={}", url::form_urlencoded::byte_serialize(BETA.as_bytes()).collect::<String>());
    let repair = |secret| SubscriptionRepair {
        id: &id, expected: &before.summary.draft_revision, url: Some(&deep_link),
        identity: Some(SubscriptionIdentityChange::Paste(secret)),
    };
    io.queue(BETA, Ok(download(ENCRYPTED)));
    let wrong = store.repair_subscription(request(3), repair("wrong identity"), || Ok(())).unwrap_err();
    assert_eq!(wrong.field.as_deref(), Some("ageCredential"));
    assert_eq!(store.share_url(&id).unwrap().as_deref(), Some(ALPHA));
    assert_eq!(store.cache(&id).unwrap().unwrap().original, GOOD);
    assert!(io.credentials.lock().unwrap().values.is_empty());

    io.queue(BETA, Ok(download(ENCRYPTED)));
    let verified = store.repair_subscription(request(4), repair("test identity"), || Ok(())).unwrap();
    assert_eq!(verified.id, id);
    assert_eq!(verified.label, before.summary.label);
    assert!(store.metadata(&id).unwrap().enabled);
    assert_eq!(store.share_url(&id).unwrap().as_deref(), Some(BETA));
    assert_eq!(store.cache(&id).unwrap().unwrap().original, ENCRYPTED);
    assert_eq!(store.config_source(&id).unwrap().unwrap().content.as_bytes(), GOOD);
    assert_eq!(store.profile_config_revisions().unwrap().1, Some(revision));
    assert_eq!(store.applied_inputs(SettingsOverrides::default()).unwrap().unwrap().sources[0].revision,
        before.cached_revision.unwrap());

    drop(store);
    let reopened = ProfileStore::open(&path, io, codec()).unwrap();
    assert_eq!(reopened.repair_subscription(request(4), repair("test identity"), || Ok(())).unwrap(), verified);
    assert_eq!(reopened.repair_subscription(request(5), repair("test identity"), || Ok(())).unwrap_err().code, ErrorCode::VersionConflict);
}

fn codec() -> ProfileCodec {
    ProfileCodec::new(
        |text| {
            let document: Value = serde_saphyr::from_str(text)?;
            for proxy in document["proxies"].as_array().into_iter().flatten() {
                anyhow::ensure!(proxy["port"].as_u64().is_some_and(|port| port > 0));
            }
            Ok(document)
        },
        |ciphertext, identity| {
            anyhow::ensure!(ciphertext == ENCRYPTED && identity == "test identity");
            Ok(GOOD.to_vec())
        },
        |text| {
            if text == INVALID_LINK {
                return Ok(vec![json!({
                    "name": "Zero",
                    "type": "socks5",
                    "server": "node.example.invalid",
                    "port": 0,
                })]);
            }
            anyhow::ensure!(text == VALID_LINK);
            Ok(vec![json!({
                "name": "Friendly",
                "type": "socks5",
                "server": "node.example.invalid",
                "port": 1080,
                "username": "sample",
                "password": "secret",
            })])
        },
    )
}

fn request(number: u8) -> RequestId {
    serde_json::from_str(&format!(
        "\"00000000-0000-0000-0000-0000000000{number:02x}\""
    ))
    .unwrap()
}

fn credential(number: u8) -> CredentialRef {
    CredentialRef(request(number).0)
}

fn url(url: &str) -> ImportItem {
    ImportItem::Url { url: url.into() }
}

fn seed_remote(store: &ProfileStore, io: &FixtureIo) -> ProfileId {
    io.queue(ALPHA, Ok(download(GOOD)));
    store.import(request(1), vec![url(ALPHA)]).unwrap()[0]
        .profile_id
        .clone()
        .unwrap()
}

fn local_password_codec<const LIMIT: usize>() -> ProfileCodec {
    ProfileCodec::new(
        |text| {
            let document: Value = serde_saphyr::from_str(text)?;
            if let Some(password) = document["proxies"][0]["password"].as_str() {
                anyhow::ensure!(password.len() <= LIMIT, "invalid password: {password}");
            }
            Ok(document)
        },
        |_, _| anyhow::bail!("unexpected encrypted profile"),
        |_| anyhow::bail!("unexpected proxy list"),
    )
}

fn authenticated_local_proxy() -> LocalProxy {
    LocalProxy {
        label: "Local".into(),
        kind: LocalProxyKind::Socks5,
        host: "node.example.invalid".into(),
        port: 1080,
        username: Some("local-user".into()),
        password: Some(LOCAL_PASSWORD.into()),
    }
}

#[test]
fn same_refresh_request_defers_without_superseding_the_live_owner() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let first = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let second = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let id = seed_remote(&first, &io);
    let (entered, started) = mpsc::sync_channel(0);
    let (release, blocked) = mpsc::sync_channel(0);
    io.respond(ALPHA, move |_| {
        entered.send(()).unwrap();
        blocked.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok(download(NEW))
    });
    io.queue(ALPHA, Err(SourceAccessError::Unavailable));
    let slow_id = id.clone();
    let running = thread::spawn(move || first.refresh_request(request(2), vec![slow_id]));
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let replay = second.refresh_request(request(2), vec![id.clone()]);
    release.send(()).unwrap();
    let updated = running.join().unwrap().unwrap();
    assert_eq!(updated[0].status, RefreshStatus::Updated);
    let replay = replay.unwrap();
    assert_eq!(replay[0].status, RefreshStatus::Deferred);
    assert!(replay[0].error.as_ref().unwrap().retryable);
    assert_eq!(second.cache(&id).unwrap().unwrap().original, NEW);
    drop(second);

    let reopened = ProfileStore::open(&db, io, codec()).unwrap();
    assert_eq!(
        reopened
            .refresh_request(request(2), vec![id.clone()])
            .unwrap(),
        updated
    );
    assert_eq!(
        reopened
            .refresh_request(request(2), vec![])
            .unwrap_err()
            .code,
        ErrorCode::VersionConflict
    );
    assert_eq!(reopened.cache(&id).unwrap().unwrap().revision.0, "2");
}

#[test]
fn attach_recovers_missing_cache_after_an_interruption_without_stealing_live_work() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let first = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let mut remote = RemoteSubscription::new(ALPHA.into());
    remote.auto_update = false;
    let id = first.register_remote("Enabled", remote).unwrap().id;
    first.set_enabled(std::slice::from_ref(&id)).unwrap();

    let (entered, started) = mpsc::sync_channel(0);
    let (release, blocked) = mpsc::sync_channel(0);
    io.respond(ALPHA, move |_| {
        entered.send(()).unwrap();
        blocked.recv_timeout(Duration::from_secs(5)).unwrap();
        panic!("simulated worker interruption after committing the refresh claim");
    });
    let running = thread::spawn(move || first.refresh_missing_enabled());
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let second = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    assert!(second.metadata(&id).unwrap().updating);
    assert_eq!(
        second.refresh_missing_enabled().unwrap()[0].status,
        RefreshStatus::Skipped
    );
    release.send(()).unwrap();
    assert!(running.join().is_err());
    drop(second);

    let reopened = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    assert!(!reopened.metadata(&id).unwrap().updating);
    io.queue(ALPHA, Ok(download(GOOD)));
    assert_eq!(
        reopened.refresh_missing_enabled().unwrap()[0].status,
        RefreshStatus::Updated
    );
    assert!(!reopened.metadata(&id).unwrap().updating);
    assert!(reopened.refresh_due().unwrap().is_empty());
    assert_eq!(reopened.cache(&id).unwrap().unwrap().original, GOOD);
}

#[test]
fn scheduled_recovery_skips_a_live_manual_download_and_manual_refresh_can_supersede_recovery() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = Arc::new(ProfileStore::open(&db, io.clone(), codec()).unwrap());
    let id = store
        .register_remote("Remote", RemoteSubscription::new(ALPHA.into()))
        .unwrap()
        .id;
    store.set_enabled(std::slice::from_ref(&id)).unwrap();
    for manual_first in [true, false] {
        let (entered, started) = mpsc::sync_channel(0);
        let (release, blocked) = mpsc::sync_channel(0);
        io.respond(ALPHA, move |_| {
            entered.send(()).unwrap();
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(download(GOOD))
        });
        let running = {
            let store = store.clone();
            let id = id.clone();
            thread::spawn(move || {
                if manual_first {
                    store.refresh(vec![id])
                } else {
                    store.refresh_missing_enabled()
                }
            })
        };
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        if manual_first {
            assert_eq!(
                store.refresh_missing_enabled().unwrap()[0].status,
                RefreshStatus::Skipped
            );
        } else {
            io.queue(ALPHA, Ok(download(NEW)));
            assert_eq!(
                store.refresh(vec![id.clone()]).unwrap()[0].status,
                RefreshStatus::Updated
            );
        }
        release.send(()).unwrap();
        let result = running.join().unwrap().unwrap();
        if manual_first {
            assert_eq!(result[0].status, RefreshStatus::Updated);
            rusqlite::Connection::open(&db)
                .unwrap()
                .execute("DELETE FROM profile_cache", [])
                .unwrap();
        } else {
            assert_eq!(result[0].status, RefreshStatus::Superseded);
            assert_eq!(store.cache(&id).unwrap().unwrap().original, NEW);
        }
    }
}

#[test]
fn refresh_request_can_resume_after_process_exit() {
    const CHILD_DB: &str = "FLCLASH_A11_CRASH_FIXTURE_DB";
    const INTERRUPTED: i32 = 73;
    let io = Arc::new(FixtureIo::default());
    if let Some(database) = std::env::var_os(CHILD_DB) {
        let store = ProfileStore::open(&PathBuf::from(database), io.clone(), codec()).unwrap();
        let id = store.list().unwrap().remove(0).id;
        io.respond(ALPHA, |_| exit(INTERRUPTED));
        let outcome = store.refresh_request(request(2), vec![id]);
        panic!("fixture exited before downloading: {outcome:?}");
    }

    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let mut remote = RemoteSubscription::new(ALPHA.into());
    remote.auto_update = false;
    let id = store.register_remote("Enabled", remote).unwrap().id;
    store.set_enabled(std::slice::from_ref(&id)).unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "refresh_request_can_resume_after_process_exit"])
        .env(CHILD_DB, &db)
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(INTERRUPTED), "{child:?}");

    assert!(store.cache(&id).unwrap().is_none());
    io.queue(ALPHA, Ok(download(GOOD)));
    let result = store.refresh_request(request(2), vec![id.clone()]).unwrap();
    assert_eq!(result[0].status, RefreshStatus::Updated);
    assert!(!store.metadata(&id).unwrap().updating);
    assert_eq!(store.cache(&id).unwrap().unwrap().original, GOOD);
    let reopened = ProfileStore::open(&db, io, codec()).unwrap();
    assert_eq!(
        reopened.refresh_request(request(2), vec![id]).unwrap(),
        result
    );
}

#[test]
fn schedule_updates_leave_manual_refresh_available_and_reject_stale_writers() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&path, io.clone(), codec()).unwrap();
    let id = seed_remote(&store, &io);
    let enabled = store.profile_list().unwrap().subscription_schedules.remove(0);
    assert!(enabled.auto_update);
    let revisions = store.profile_config_revisions().unwrap();
    let disabled = store.save_subscription_schedule(request(50), &enabled, false, None).unwrap();
    assert!(!disabled.auto_update);
    assert_eq!(disabled.interval_seconds, enabled.interval_seconds);
    assert_eq!(store.profile_config_revisions().unwrap(), revisions);
    let stale = store.save_subscription_schedule(request(51), &enabled, true, None).unwrap_err();
    assert_eq!(stale.code, ErrorCode::VersionConflict);
    let invalid = store.save_subscription_schedule(
        request(52), &disabled, true, Some(DurationSeconds("0".into())),
    ).unwrap_err();
    assert_eq!(invalid.field.as_deref(), Some("intervalSeconds"));

    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE profiles SET last_success=0 WHERE id=?1", [&id.0]).unwrap();
    assert!(store.refresh_due().unwrap().is_empty());
    io.queue(ALPHA, Ok(download(NEW)));
    assert_eq!(store.refresh(vec![id]).unwrap()[0].status, RefreshStatus::Updated);
    let faster = store.save_subscription_schedule(
        request(53), &disabled, true, Some(DurationSeconds("2700".into())),
    ).unwrap();
    assert!(faster.auto_update);
    drop(store);

    let reopened = ProfileStore::open(&path, io, codec()).unwrap();
    assert_eq!(reopened.save_subscription_schedule(request(50), &enabled, false, None).unwrap(), disabled);
    assert_eq!(reopened.profile_list().unwrap().subscription_schedules, vec![faster]);
}

#[test]
fn due_failure_retries_on_the_next_poll_based_on_last_success() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let id = seed_remote(&store, &io);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("UPDATE profiles SET last_success = 1, last_attempt = 1", [])
        .unwrap();
    io.queue(ALPHA, Err(SourceAccessError::Unavailable));
    assert_eq!(
        store.refresh_due().unwrap()[0].status,
        RefreshStatus::Failed
    );
    let metadata = store.metadata(&id).unwrap();
    assert_eq!(metadata.last_success, Some(1));
    assert!(metadata.last_attempt > metadata.last_success);
    io.queue(ALPHA, Ok(download(NEW)));
    assert_eq!(
        store.refresh_due().unwrap().first().map(|item| item.status),
        Some(RefreshStatus::Updated)
    );
    assert!(store.refresh_due().unwrap().is_empty());
}

#[test]
fn explicit_proxy_list_uses_the_same_validation_as_link_import() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&temp.path().join("profiles.sqlite"), io, codec()).unwrap();
    let draft = ProfileDraft {
        label: "Draft".into(),
        format: ConfigFormat::ProxyList,
        content: INVALID_LINK.into(),
        resources: vec![],
    };
    let outcomes = store
        .import(
            request(1),
            vec![url(INVALID_LINK), ImportItem::Draft { draft }],
        )
        .unwrap();
    assert_eq!(
        [outcomes[0].status, outcomes[1].status],
        [ImportStatus::Failed; 2]
    );
    assert!(store.list().unwrap().is_empty());

    let draft = ProfileDraft {
        label: "Legacy proxies".into(),
        format: ConfigFormat::ProxyList,
        content: VALID_LINK.into(),
        resources: vec![],
    };
    let saved = store
        .import(request(2), vec![ImportItem::Draft { draft }])
        .unwrap();
    let id = saved[0].profile_id.as_ref().unwrap();
    let cache = store.cache(id).unwrap().unwrap();
    assert_eq!(cache.original, VALID_LINK.as_bytes());
    assert_eq!(cache.format, ConfigFormat::ProxyList);
    assert_eq!(cache.counts.proxies, 1);
}

#[test]
fn collected_credentials_are_absent_from_sqlite_and_receipts() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let raw = "https://synthetic-user:synthetic-basic-password@alpha.example.invalid/private";
    io.respond(ALPHA, |req| {
        assert_eq!(req.url.as_str(), ALPHA);
        assert!(req.authorization.is_some());
        Ok(download(GOOD))
    });
    let remote = store.import(request(1), vec![url(raw)]).unwrap();
    assert_eq!(remote[0].status, ImportStatus::Imported);
    let local = store
        .import_local_proxy(request(2), authenticated_local_proxy())
        .unwrap();
    let id = local.profile_id.as_ref().unwrap();
    let sql = rusqlite::Connection::open(&db).unwrap();
    let stored_url: String = sql
        .query_row("SELECT url FROM profiles WHERE kind = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    let persisted = std::fs::read(&db).unwrap();
    let cache = store.cache(id).unwrap().unwrap();
    let receipts = serde_json::to_string(&(remote, local.clone())).unwrap();
    assert!(
        !cache
            .original
            .windows(LOCAL_PASSWORD.len())
            .any(|bytes| bytes == LOCAL_PASSWORD.as_bytes())
    );
    assert_eq!(stored_url, ALPHA);
    assert_eq!(io.credentials.lock().unwrap().reads, 1);
    let active = store.config_source(id).unwrap().unwrap();
    let active_document: Value = serde_saphyr::from_str(&active.content).unwrap();
    assert_eq!(active_document["proxies"][0]["password"], LOCAL_PASSWORD);
    for secret in ["synthetic-user", "synthetic-basic-password", LOCAL_PASSWORD] {
        assert!(
            !persisted
                .windows(secret.len())
                .any(|bytes| bytes == secret.as_bytes())
        );
        assert!(!receipts.contains(secret));
        assert!(!format!("{active:?}").contains(secret));
    }
}

#[test]
fn credential_write_failures_and_receipt_rollback_leave_imports_retryable() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let remote = "https://offline:synthetic-password@alpha.example.invalid/private";
    io.credentials.lock().unwrap().unavailable = true;
    let rejected_remote = store.import(request(1), vec![url(remote)]).unwrap();
    let rejected_local = store
        .import_local_proxy(request(2), authenticated_local_proxy())
        .unwrap();
    for (error, field) in [
        (rejected_remote[0].error.as_ref().unwrap(), "url"),
        (rejected_local.error.as_ref().unwrap(), "password"),
    ] {
        assert_eq!(error.field.as_deref(), Some(field));
        assert!(error.retryable);
    }
    assert!(store.list().unwrap().is_empty());
    assert!(io.credentials.lock().unwrap().values.is_empty());

    io.credentials.lock().unwrap().unavailable = false;
    let sql = rusqlite::Connection::open(&db).unwrap();
    sql.execute_batch(
        "CREATE TRIGGER stop_receipt BEFORE INSERT ON profile_request_results
         BEGIN SELECT RAISE(ABORT, 'simulated receipt write failure'); END;",
    )
    .unwrap();
    io.queue(ALPHA, Ok(download(GOOD)));
    assert_eq!(
        store
            .import(request(1), vec![url(remote)])
            .unwrap_err()
            .field
            .as_deref(),
        Some("storage")
    );
    assert_eq!(
        store
            .import_local_proxy(request(2), authenticated_local_proxy())
            .unwrap_err()
            .field
            .as_deref(),
        Some("storage")
    );
    assert!(store.list().unwrap().is_empty());
    assert!(io.credentials.lock().unwrap().values.is_empty());
    sql.execute_batch("DROP TRIGGER stop_receipt").unwrap();
    drop(store);

    let reopened = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    io.queue(ALPHA, Ok(download(GOOD)));
    assert_eq!(
        reopened.import(request(1), vec![url(remote)]).unwrap()[0].status,
        ImportStatus::Imported
    );
    assert_eq!(
        reopened
            .import_local_proxy(request(2), authenticated_local_proxy())
            .unwrap()
            .status,
        ImportStatus::Imported
    );
    assert_eq!(io.credentials.lock().unwrap().values.len(), 2);
}

#[test]
fn authenticated_subscriptions_keep_distinct_accounts_and_scope_credentials_to_the_origin() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store =
        ProfileStore::open(&temp.path().join("profiles.sqlite"), io.clone(), codec()).unwrap();
    let first = "https://first:fixture@alpha.example.invalid/private";
    let second = "https://second:fixture@alpha.example.invalid/private";
    io.queue(ALPHA, Ok(download(GOOD)));
    io.queue(ALPHA, Ok(download(NEW)));
    let outcomes = store
        .import(request(1), vec![url(first), url(second)])
        .unwrap();
    assert_eq!(
        [outcomes[0].status, outcomes[1].status],
        [ImportStatus::Imported; 2]
    );
    assert_ne!(outcomes[0].profile_id, outcomes[1].profile_id);

    io.credentials.lock().unwrap().unavailable = true;
    let duplicate = store.import(request(2), vec![url(first)]).unwrap();
    assert_eq!(duplicate[0].status, ImportStatus::Duplicate);
    assert_eq!(duplicate[0].profile_id, outcomes[0].profile_id);
    let id = outcomes[0].profile_id.as_ref().unwrap();
    let mut edit = store.remote(id).unwrap().unwrap();
    assert_eq!(edit.url, ALPHA);
    edit.url = BETA.into();
    assert_eq!(
        store.edit_remote(id, edit).unwrap_err().field.as_deref(),
        Some("url")
    );
    assert_eq!(store.share_url(id).unwrap().as_deref(), Some(first));
}

#[test]
fn downloaded_profile_uses_its_declared_name_unless_the_user_names_it() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store =
        ProfileStore::open(&temp.path().join("profiles.sqlite"), io.clone(), codec()).unwrap();
    let named = "name: 港湾网络\nrules: ['MATCH,DIRECT']";
    let mut first = download(named.as_bytes());
    first.disposition = Some("attachment; filename=generic.yaml".into());
    first.profile_title = Some("Ignored response title".into());
    io.queue(ALPHA, Ok(first));
    let result = store.import(request(1), vec![url(ALPHA)]).unwrap();
    let id = result[0].profile_id.as_ref().unwrap();
    assert_eq!(store.metadata(id).unwrap().summary.label, "港湾网络");

    io.queue(
        BETA,
        Ok(download("profile:\n  name: 下载时填写\nrules: ['MATCH,DIRECT']".as_bytes())),
    );
    let result = store
        .import_with_options(
            request(2),
            vec![url(BETA)],
            vec![ImportOptions {
                label: Some("我的订阅".into()),
                ..Default::default()
            }],
        )
        .unwrap();
    let id = result[0].profile_id.as_ref().unwrap();
    assert_eq!(store.metadata(id).unwrap().summary.label, "我的订阅");
    io.queue(
        BETA,
        Ok(download("#profile-title: 更新后的名称\nrules: ['MATCH,DIRECT']".as_bytes())),
    );
    let refresh = store.refresh(vec![id.clone()]).unwrap();
    assert_eq!(refresh[0].status, RefreshStatus::Updated);
    assert_eq!(store.metadata(id).unwrap().summary.label, "我的订阅");
}

#[test]
fn imported_title_uses_file_metadata_then_response_metadata_and_keeps_fallbacks() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store =
        ProfileStore::open(&temp.path().join("profiles.sqlite"), io.clone(), codec()).unwrap();

    let mut from_file = download(b"profile-title: File title\nrules: ['MATCH,DIRECT']");
    let grant = FileGrant(request(2).0);
    let path = temp.path().join("generic.yaml");
    std::fs::write(&path, "title: 本地配置名称\nrules: ['MATCH,DIRECT']").unwrap();
    io.grants.lock().unwrap().insert(grant.clone(), path);
    from_file.profile_title = Some("Response title".into());
    io.queue(ALPHA, Ok(from_file));

    let mut from_header = download(GOOD);
    from_header.profile_title = Some("base64:5riv5rm+".into());
    from_header.disposition = Some("attachment; filename=generic.yaml".into());
    io.queue(BETA, Ok(from_header));

    let invalid_url = "https://gamma.example.invalid/profile";
    let mut unusable = download(NEW);
    unusable.profile_title = Some("base64:not-valid!".into());
    unusable.disposition = Some("attachment; filename=fallback.yaml".into());
    io.queue(invalid_url, Ok(unusable));

    let result = store
        .import(
            request(1),
            vec![url(ALPHA), url(BETA), url(invalid_url), ImportItem::File { grant }],
        )
        .unwrap();
    let expected_labels = ["File title", "港湾", "fallback.yaml", "本地配置名称"];
    assert_eq!(result.len(), expected_labels.len());
    for (item, expected) in result.iter().zip(expected_labels) {
        assert_eq!(item.status, ImportStatus::Imported);
        assert_eq!(
            store.metadata(item.profile_id.as_ref().unwrap()).unwrap().summary.label,
            expected
        );
    }
}

#[test]
fn provider_expiry_and_usage_survive_a_later_generic_failure() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store =
        ProfileStore::open(&temp.path().join("profiles.sqlite"), io.clone(), codec()).unwrap();
    let mut active = download(GOOD);
    active.subscription_userinfo = Some("total=200; download=50; expire=4000000000".into());
    io.queue(ALPHA, Ok(active));
    let id = store.import(request(1), vec![url(ALPHA)]).unwrap()[0]
        .profile_id
        .clone()
        .unwrap();
    let original = store.cache(&id).unwrap().unwrap();

    let mut expired = download(NEW);
    expired.subscription_userinfo = Some("total=200; download=150; expire=1".into());
    io.queue(ALPHA, Ok(expired));
    assert_eq!(
        store.refresh(vec![id.clone()]).unwrap()[0].status,
        RefreshStatus::Expired
    );
    io.queue(ALPHA, Err(SourceAccessError::Unavailable));
    assert_eq!(
        store.refresh(vec![id.clone()]).unwrap()[0].status,
        RefreshStatus::Failed
    );
    let metadata = store.metadata(&id).unwrap();
    assert_eq!(
        metadata.last_error.unwrap().code,
        ErrorCode::NetworkUnavailable
    );
    let usage = metadata.usage.unwrap();
    assert_eq!((usage.download, usage.expire), (150, 1));
    let list = store.profile_list().unwrap();
    let [reported] = list.subscription_usage.as_slice() else {
        panic!("expected usage for the remote subscription");
    };
    assert_eq!(reported.id, id);
    assert_eq!(reported.expires_at.as_ref().unwrap().0, "1");
    let quota = reported.quota.as_ref().unwrap();
    assert_eq!((quota.used.0.as_str(), quota.total.0.as_str()), ("150", "200"));
    let cache = store.cache(&id).unwrap().unwrap();
    assert_eq!(
        (cache.original, cache.hash, cache.revision),
        (original.original, original.hash, original.revision)
    );
}

#[test]
fn remote_url_bounds_apply_to_percent_encoded_length_before_persisting() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store =
        ProfileStore::open(&temp.path().join("profiles.sqlite"), io.clone(), codec()).unwrap();
    let id = seed_remote(&store, &io);
    let expanded = format!("{ALPHA}/{}", "\u{00e9}".repeat(3000));
    assert!(expanded.len() < 16 * 1024);
    let error = store
        .edit_remote(&id, RemoteSubscription::new(expanded))
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("url"));
    assert_eq!(store.share_url(&id).unwrap().as_deref(), Some(ALPHA));
    assert_eq!(store.cache(&id).unwrap().unwrap().original, GOOD);
}

#[test]
fn expired_file_grant_requests_new_authorization() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store =
        ProfileStore::open(&temp.path().join("profiles.sqlite"), io.clone(), codec()).unwrap();
    let grant = FileGrant(request(1).0);
    *io.expired_grant.lock().unwrap() = Some(grant.clone());
    let failed = store
        .import(request(2), vec![ImportItem::File { grant }])
        .unwrap();
    let error = failed[0].error.as_ref().unwrap();
    assert_eq!(error.field.as_deref(), Some("fileGrant"));
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    assert!(!error.retryable);

    let grant = FileGrant(request(3).0);
    let path = temp.path().join("new-grant.yaml");
    std::fs::write(&path, GOOD).unwrap();
    io.grants.lock().unwrap().insert(grant.clone(), path);
    assert_eq!(
        store
            .import(request(4), vec![ImportItem::File { grant }])
            .unwrap()[0]
            .status,
        ImportStatus::Imported
    );
}

#[test]
fn batch_import_resumes_without_duplicate_profiles() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    io.queue(ALPHA, Ok(download(GOOD)));
    io.queue(BETA, Err(SourceAccessError::Unavailable));
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let batch = store
        .import(request(1), vec![url(ALPHA), url(BETA)])
        .unwrap();
    assert_eq!(batch[0].index, 0);
    assert_eq!(batch[0].status, ImportStatus::Imported);
    assert_eq!(batch[1].index, 1);
    assert_eq!(batch[1].status, ImportStatus::Failed);
    assert!(batch[1].error.as_ref().unwrap().retryable);
    drop(store);

    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    assert_eq!(
        store
            .import(request(1), vec![url(BETA), url(ALPHA)])
            .unwrap_err()
            .code,
        ErrorCode::VersionConflict
    );
    io.queue(BETA, Ok(download(NEW)));
    let retry = store
        .import(request(1), vec![url(ALPHA), url(BETA)])
        .unwrap();
    assert_eq!(retry[0], batch[0]);
    assert_eq!(retry[1].status, ImportStatus::Imported);
    assert_eq!(store.list().unwrap().len(), 2);
    assert_eq!(
        store
            .import(request(1), vec![url(ALPHA), url(BETA)])
            .unwrap(),
        retry
    );
    let repeated = store.import(request(2), vec![url(ALPHA)]).unwrap();
    assert_eq!(repeated[0].status, ImportStatus::Duplicate);
    assert_eq!(repeated[0].profile_id, batch[0].profile_id);
    assert_eq!(store.list().unwrap().len(), 2);
}

#[test]
fn expired_download_keeps_last_good_cache() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    io.queue(ALPHA, Ok(download(GOOD)));
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let id = store.import(request(1), vec![url(ALPHA)]).unwrap()[0]
        .profile_id
        .clone()
        .unwrap();
    let before = store.cache(&id).unwrap().unwrap();
    let mut expired = download(NEW);
    expired.subscription_userinfo = Some("expire=1".into());
    io.queue(ALPHA, Ok(expired));
    let failed = store.refresh(vec![id.clone()]).unwrap().remove(0);
    assert_eq!(failed.status, RefreshStatus::Expired);
    assert_eq!(failed.cached_hash.as_ref(), Some(&before.hash));
    assert_eq!(failed.cached_revision.as_ref(), Some(&before.revision));
    drop(store);

    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let still_valid = store.cache(&id).unwrap().unwrap();
    assert_eq!(still_valid.original, GOOD);
    assert_eq!(still_valid.revision, before.revision);
    assert_eq!(still_valid.hash, before.hash);
    io.queue(ALPHA, Ok(download(b"rules: [unterminated")));
    assert_eq!(
        store.refresh(vec![id.clone()]).unwrap()[0].status,
        RefreshStatus::Failed
    );
    assert_eq!(store.cache(&id).unwrap().unwrap().original, GOOD);
    assert_eq!(store.list().unwrap()[0].draft_revision, before.revision);
    io.queue(ALPHA, Ok(download(NEW)));
    let success = store.refresh(vec![id.clone()]).unwrap().remove(0);
    assert_eq!(success.status, RefreshStatus::Updated);
    assert_eq!(store.cache(&id).unwrap().unwrap().original, NEW);
    assert_eq!(
        store
            .cache_at(&id, &before.revision)
            .unwrap()
            .unwrap()
            .original,
        GOOD
    );
}

#[test]
fn concurrent_batch_replays_the_same_success_across_connections() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let raw_url = "https://fixture:synthetic-password@alpha.example.invalid/private";
    let (entered, started) = mpsc::sync_channel(0);
    let (resume, blocked) = mpsc::sync_channel(0);
    io.respond(ALPHA, move |_| {
        entered.send(()).unwrap();
        blocked.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok(download(NEW))
    });
    io.queue(ALPHA, Ok(download(GOOD)));
    let first = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let second = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let running = thread::spawn(move || first.import(request(1), vec![url(raw_url)]).unwrap());
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let committed = second.import(request(1), vec![url(raw_url)]).unwrap();
    resume.send(()).unwrap();
    assert_eq!(running.join().unwrap(), committed);
    assert_eq!(second.list().unwrap().len(), 1);
    let id = committed[0].profile_id.as_ref().unwrap();
    assert_eq!(second.cache(id).unwrap().unwrap().original, GOOD);
    assert_eq!(second.share_url(id).unwrap().as_deref(), Some(raw_url));
    assert_eq!(io.credentials.lock().unwrap().values.len(), 1);
}

#[test]
fn failed_newer_refresh_supersedes_a_slow_success_without_touching_cache() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    io.queue(ALPHA, Ok(download(GOOD)));
    let first = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let second = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let id = first
        .import(request(1), vec![url(ALPHA)])
        .unwrap()
        .remove(0)
        .profile_id
        .unwrap();
    let original = first.cache(&id).unwrap().unwrap();

    let (entered, started) = mpsc::sync_channel(0);
    let (resume, blocked) = mpsc::sync_channel(0);
    io.respond(ALPHA, move |_| {
        entered.send(()).unwrap();
        blocked.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok(download(NEW))
    });
    io.queue(ALPHA, Err(SourceAccessError::Unavailable));
    let slow_id = id.clone();
    let running = thread::spawn(move || first.refresh(vec![slow_id]).unwrap().remove(0));
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(second.metadata(&id).unwrap().updating);
    let failed = second.refresh(vec![id.clone()]).unwrap().remove(0);
    resume.send(()).unwrap();
    assert_eq!(failed.status, RefreshStatus::Failed);
    assert_eq!(running.join().unwrap().status, RefreshStatus::Superseded);
    drop(second);

    let store = ProfileStore::open(&db, io, codec()).unwrap();
    let cache = store.cache(&id).unwrap().unwrap();
    assert_eq!(cache.original, GOOD);
    assert_eq!(cache.revision, original.revision);
    assert_eq!(cache.hash, original.hash);
    let metadata = store.metadata(&id).unwrap();
    assert_eq!(
        metadata.last_error.unwrap().code,
        ErrorCode::NetworkUnavailable
    );
    assert!(!metadata.updating);
}

#[test]
fn editing_remote_url_during_download_keeps_the_latest_metadata_and_cache() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    io.queue(ALPHA, Ok(download(GOOD)));
    let first = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let second = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let id = first
        .import(request(1), vec![url(ALPHA)])
        .unwrap()
        .remove(0)
        .profile_id
        .unwrap();
    let (entered, started) = mpsc::sync_channel(0);
    let (resume, blocked) = mpsc::sync_channel(0);
    io.respond(ALPHA, move |_| {
        entered.send(()).unwrap();
        blocked.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok(download(NEW))
    });
    let slow_id = id.clone();
    let running = thread::spawn(move || first.refresh(vec![slow_id]).unwrap().remove(0));
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut edit = RemoteSubscription::new(BETA.into());
    edit.auto_update = false;
    edit.interval = Duration::from_secs(120);
    second.edit_remote(&id, edit).unwrap();
    second.rename(&id, "Edited").unwrap();
    resume.send(()).unwrap();
    assert_eq!(running.join().unwrap().status, RefreshStatus::Superseded);
    assert_eq!(second.share_url(&id).unwrap().as_deref(), Some(BETA));
    let state = second.metadata(&id).unwrap();
    assert_eq!(state.summary.label, "Edited");
    assert_eq!(state.summary.draft_revision.0, "2");
    assert_eq!(state.cached_revision, Some(ProfileRevision("1".into())));
    assert_eq!(state.interval.as_secs(), 120);
    assert!(!state.auto_update);
    assert_eq!(second.cache(&id).unwrap().unwrap().original, GOOD);
    assert!(second.refresh_due().unwrap().is_empty());
    io.queue(BETA, Ok(download(NEW)));
    assert_eq!(
        second.refresh(vec![]).unwrap()[0].status,
        RefreshStatus::Updated
    );
    assert_eq!(second.cache(&id).unwrap().unwrap().original, NEW);
}

#[test]
fn grants_use_host_resolution_and_denied_entries_can_resume() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let grant = FileGrant(request(9).0);
    let file = || ImportItem::File {
        grant: grant.clone(),
    };
    let denied = store.import(request(1), vec![file()]).unwrap().remove(0);
    assert_eq!(denied.error.unwrap().code, ErrorCode::PermissionDenied);
    let path = temp.path().join("example.yml");
    std::fs::write(&path, GOOD).unwrap();
    io.grants.lock().unwrap().insert(grant.clone(), path);
    let outcome = store.import(request(1), vec![file()]).unwrap().remove(0);
    assert_eq!(outcome.status, ImportStatus::Imported);
    assert_eq!(outcome.profile.unwrap().label, "example.yml");
    assert_eq!(
        store
            .cache(outcome.profile_id.as_ref().unwrap())
            .unwrap()
            .unwrap()
            .original,
        GOOD
    );
}

#[test]
fn download_adapters_keep_basic_auth_routing_usage_and_age_credentials_private() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let raw_url = "https://user:p%40ss@auth.example.invalid/profile?private-token=test";
    let safe_target = "https://auth.example.invalid/profile?private-token=test";
    let key = credential(1);
    io.identities
        .lock()
        .unwrap()
        .insert(key.clone(), "test identity");
    io.respond(safe_target, move |request| {
        assert_eq!(request.url.as_str(), safe_target);
        assert_eq!(request.authorization, Some("Basic dXNlcjpwQHNz"));
        assert_eq!(
            request.settings.route,
            SubscriptionRoute::ApplicationProxy {
                port: 7890,
                credential: Some(credential(2)),
            }
        );
        assert!(!request.settings.check_certificate);
        let mut response = download(ENCRYPTED);
        response.disposition = Some(
            "attachment; filename=fallback.yaml; filename*=UTF-8''%E9%9D%92%E5%B1%BF.yaml".into(),
        );
        response.subscription_userinfo = Some("Download=10.6; upload=5;total=12345".into());
        Ok(response)
    });
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let batch = store
        .import_with_options(
            request(1),
            vec![url(raw_url)],
            vec![ImportOptions {
                label: None,
                age_credential: Some(key),
            }],
        )
        .unwrap();
    let id = batch[0].profile_id.as_ref().unwrap();
    let entry = store.metadata(id).unwrap();
    assert_eq!(entry.summary.label, "青屿.yaml");
    let usage = entry.usage.unwrap();
    assert_eq!((usage.upload, usage.download, usage.total), (5, 10, 12345));
    assert_eq!(store.cache(id).unwrap().unwrap().original, ENCRYPTED);
    assert_eq!(
        store.config_source(id).unwrap().unwrap().content.as_bytes(),
        GOOD
    );
    let serialized = serde_json::to_string(&batch).unwrap();
    for secret in ["private-token", "user:", "p%40ss", "test identity"] {
        assert!(!serialized.contains(secret));
    }
    assert_eq!(store.share_url(id).unwrap().as_deref(), Some(raw_url));

    let mut edit = RemoteSubscription::new(raw_url.into());
    edit.age_credential = Some(credential(3));
    store.edit_remote(id, edit).unwrap();
    io.queue(safe_target, Ok(download(ENCRYPTED)));
    let outcome = store.refresh(vec![id.clone()]).unwrap().remove(0);
    assert_eq!(
        outcome.error.unwrap().field.as_deref(),
        Some("ageCredential")
    );
    drop(store);
    let persisted = std::fs::read(&db).unwrap();
    assert!(!persisted.windows(GOOD.len()).any(|data| data == GOOD));
    assert!(!persisted.windows(13).any(|data| data == b"test identity"));
    let store = ProfileStore::open(&db, io, codec()).unwrap();
    assert_eq!(
        store.config_source(id).unwrap().unwrap().content.as_bytes(),
        GOOD
    );
}

#[test]
fn clipboard_legacy_deep_links_share_links_and_custom_profiles() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    io.queue(ALPHA, Ok(download(GOOD)));
    let store = ProfileStore::open(&temp.path().join("profiles.sqlite"), io, codec()).unwrap();
    let encoded: String = url::form_urlencoded::byte_serialize(ALPHA.as_bytes()).collect();
    let share = "socks5://sample:secret@node.example.invalid:1080#Friendly";
    let paste = format!(
        "bad input\nclash://install-config?url={encoded}\nclashmeta://install-config?url={encoded}\nflclash://install-config?url={encoded}\n{share}"
    );
    let outcomes = store.import(request(1), clipboard_items(&paste)).unwrap();
    assert_eq!(
        outcomes
            .iter()
            .map(|result| result.status)
            .collect::<Vec<_>>(),
        [
            ImportStatus::Failed,
            ImportStatus::Imported,
            ImportStatus::Duplicate,
            ImportStatus::Duplicate,
            ImportStatus::Imported
        ]
    );
    let share_id = outcomes[4].profile_id.as_ref().unwrap();
    let share_meta = store.metadata(share_id).unwrap();
    assert_eq!(share_meta.summary.label, "Friendly");
    assert_eq!(share_meta.counts.proxies, 1);
    let wire = serde_json::to_string(&outcomes).unwrap();
    assert!(!wire.contains("sample:secret"));
    let encoded_share: String = url::form_urlencoded::byte_serialize(share.as_bytes()).collect();
    let legacy = format!("flclash://install-config?url={encoded_share}");
    assert_eq!(
        store.import(request(3), vec![url(&legacy)]).unwrap()[0].status,
        ImportStatus::Imported
    );
    let draft = |content: &str| ImportItem::Draft {
        draft: ProfileDraft {
            label: "Custom".into(),
            format: ConfigFormat::Yaml,
            content: content.into(),
            resources: vec![],
        },
    };
    let results = store
        .import(request(2), vec![draft(""), draft("proxies: invalid")])
        .unwrap();
    assert_eq!(results[0].status, ImportStatus::Imported);
    assert_eq!(results[1].status, ImportStatus::Failed);
    assert_eq!(
        store
            .metadata(results[0].profile_id.as_ref().unwrap())
            .unwrap()
            .kind,
        SourceKind::Custom
    );
}

#[test]
fn structured_local_proxy_is_validated_and_idempotent() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&temp.path().join("profiles.sqlite"), io, codec()).unwrap();
    let proxy = |kind, host: &str, port| LocalProxy {
        label: "DIRECT".into(),
        kind,
        host: host.into(),
        port,
        username: Some("proxy-user".into()),
        password: Some("proxy-password".into()),
    };
    let https = store
        .import_local_proxy(request(1), proxy(LocalProxyKind::Https, "[::1]", 8118))
        .unwrap();
    let socks = store
        .import_local_proxy(request(2), proxy(LocalProxyKind::Socks5, "127.0.0.1", 1080))
        .unwrap();
    assert_eq!(
        store
            .import_local_proxy(request(1), proxy(LocalProxyKind::Https, "[::1]", 8118))
            .unwrap(),
        https
    );
    let invalid = store
        .import_local_proxy(request(3), proxy(LocalProxyKind::Http, "127.0.0.1", 0))
        .unwrap();
    assert_eq!(invalid.error.unwrap().field.as_deref(), Some("port"));
    assert_eq!(store.list().unwrap().len(), 2);
    for (outcome, kind, host) in [(https, "http", "::1"), (socks, "socks5", "127.0.0.1")] {
        let id = outcome.profile_id.as_ref().unwrap();
        let source = store.config_source(id).unwrap().unwrap();
        let yaml: Value = serde_saphyr::from_str(&source.content).unwrap();
        assert_eq!(yaml["proxies"][0]["server"], host);
        assert_eq!(yaml["proxies"][0]["type"], kind);
        assert_eq!(yaml["proxies"][0]["password"], "proxy-password");
        assert_eq!(
            yaml["proxy-groups"][0]["proxies"][0],
            yaml["proxies"][0]["name"]
        );
        assert_eq!(yaml["rules"][0], "MATCH,DIRECT (2)");
        assert!(
            !serde_json::to_string(&outcome)
                .unwrap()
                .contains("proxy-password")
        );
    }
}

#[test]
fn local_proxy_rejects_invalid_effective_password_before_vault_write() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(
        &temp.path().join("profiles.sqlite"),
        io.clone(),
        local_password_codec::<255>(),
    )
    .unwrap();
    let mut proxy = authenticated_local_proxy();
    let secret = "synthetic-rejected-password".repeat(10);
    proxy.password = Some(secret.clone());

    let outcome = store.import_local_proxy(request(1), proxy).unwrap();
    assert_eq!(outcome.status, ImportStatus::Failed);
    let error = outcome.error.as_ref().unwrap();
    assert_eq!(error.code, ErrorCode::ValidationFailed);
    assert_eq!(error.field.as_deref(), Some("content"));
    assert!(!serde_json::to_string(&outcome).unwrap().contains(&secret));
    assert!(store.list().unwrap().is_empty());
    assert_eq!(io.credentials.lock().unwrap().next, 0);
}

#[test]
fn local_proxy_validates_real_password_when_placeholder_would_fail() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(
        &temp.path().join("profiles.sqlite"),
        io.clone(),
        local_password_codec::<5>(),
    )
    .unwrap();
    let mut proxy = authenticated_local_proxy();
    let secret = "p\"\\\n";
    proxy.password = Some(secret.into());

    let outcome = store.import_local_proxy(request(1), proxy).unwrap();
    assert_eq!(outcome.status, ImportStatus::Imported);
    let id = outcome.profile_id.unwrap();
    let active = store.config_source(&id).unwrap().unwrap();
    let document: Value = serde_json::from_str(&active.content).unwrap();
    assert_eq!(document["proxies"][0]["password"], secret);
    let cache = store.cache(&id).unwrap().unwrap();
    let redacted: Value = serde_json::from_slice(&cache.original).unwrap();
    assert_eq!(redacted["proxies"][0]["password"], "<stored credential>");
    let expected = store.detail(&id).unwrap().summary.draft_revision;
    let (_, extension, bytes) = store.export_profile(&id, &expected).unwrap();
    assert_eq!(extension, "yaml");
    let exported: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(exported["proxies"][0]["password"], secret);
    assert_eq!(io.credentials.lock().unwrap().next, 1);
}

#[test]
fn local_proxy_rejects_serialized_size_overflow_before_vault_write() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store =
        ProfileStore::open(&temp.path().join("profiles.sqlite"), io.clone(), codec()).unwrap();
    let mut proxy = authenticated_local_proxy();
    proxy.kind = LocalProxyKind::Http;
    proxy.password = Some("\u{1}".repeat(MAX_PROFILE_BYTES / 6 + 1));

    let outcome = store.import_local_proxy(request(1), proxy).unwrap();
    assert_eq!(outcome.status, ImportStatus::Failed);
    let error = outcome.error.unwrap();
    assert_eq!(error.code, ErrorCode::ValidationFailed);
    assert_eq!(error.field.as_deref(), Some("size"));
    assert!(store.list().unwrap().is_empty());
    assert_eq!(io.credentials.lock().unwrap().next, 0);
}

#[test]
fn enabled_missing_cache_recovers_and_order_survives_reopen() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let a = store
        .register_remote("A", RemoteSubscription::new(ALPHA.into()))
        .unwrap()
        .id;
    let mut remote = RemoteSubscription::new(BETA.into());
    remote.auto_update = false;
    let b = store.register_remote("B", remote).unwrap().id;
    store.set_enabled(std::slice::from_ref(&b)).unwrap();
    store.reorder(&[b.clone(), a.clone()]).unwrap();
    assert_eq!(store.list().unwrap()[0].id, b);
    assert!(store.cache(&b).unwrap().is_none());
    drop(store);

    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    io.queue(BETA, Err(SourceAccessError::Unavailable));
    assert_eq!(
        store.refresh_missing_enabled().unwrap()[0].status,
        RefreshStatus::Failed
    );
    assert!(store.cache(&b).unwrap().is_none());
    io.queue(BETA, Ok(download(GOOD)));
    assert_eq!(
        store.refresh_missing_enabled().unwrap()[0].status,
        RefreshStatus::Updated
    );
    assert!(store.refresh_missing_enabled().unwrap().is_empty());
    assert_eq!(store.cache(&b).unwrap().unwrap().original, GOOD);
    io.queue(ALPHA, Ok(download(NEW)));
    assert_eq!(store.refresh_due().unwrap()[0].profile_id, a);
    assert!(store.refresh_due().unwrap().is_empty());
    assert_eq!(
        store
            .set_enabled(&[a.clone(), ProfileId("999".into())])
            .unwrap_err()
            .field
            .as_deref(),
        Some("id")
    );
    assert_eq!(store.profile_list().unwrap().enabled_ids, vec![b.clone()]);
    store.set_enabled(&[b.clone(), a.clone()]).unwrap();
    store.delete(&b).unwrap();
    assert!(store.cache(&b).unwrap().is_none());
    assert!(store.metadata(&a).unwrap().primary);
}

#[test]
fn enabled_request_replays_original_order_after_reopening_without_reapplying_it() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let a = store
        .register_remote("A", RemoteSubscription::new(ALPHA.into()))
        .unwrap()
        .id;
    let b = store
        .register_remote("B", RemoteSubscription::new(BETA.into()))
        .unwrap()
        .id;
    let first_order = [b.clone(), a.clone()];
    let first = store
        .set_enabled_request(request(80), &first_order)
        .unwrap();
    let ProfileWriteReply::SetEnabled { list } = &first else {
        panic!("unexpected enable receipt");
    };
    assert_eq!(list.enabled_ids, first_order);
    assert_eq!(
        list.profiles
            .iter()
            .map(|item| &item.id)
            .collect::<Vec<_>>(),
        [&a, &b]
    );
    let latest = store
        .set_enabled_request(request(81), std::slice::from_ref(&a))
        .unwrap();
    drop(store);

    let store = ProfileStore::open(&db, io, codec()).unwrap();
    assert_eq!(
        store
            .set_enabled_request(request(80), &first_order)
            .unwrap(),
        first
    );
    assert_eq!(
        latest,
        ProfileWriteReply::SetEnabled {
            list: store.profile_list().unwrap()
        }
    );
    assert_eq!(store.profile_list().unwrap().enabled_ids, [a]);
}

#[test]
fn enabled_request_does_not_reuse_a_bound_id_for_a_different_operation_or_order() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let store =
        ProfileStore::open(&temp.path().join("profiles.sqlite"), io.clone(), codec()).unwrap();
    let a = seed_remote(&store, &io);
    let b = store
        .register_remote("B", RemoteSubscription::new(BETA.into()))
        .unwrap()
        .id;
    let first_order = [a.clone(), b.clone()];
    store
        .set_enabled_request(request(80), &first_order)
        .unwrap();

    for error in [
        store
            .set_enabled_request(request(80), &[b, a.clone()])
            .unwrap_err(),
        store
            .set_enabled_request(request(80), &[ProfileId("404".into())])
            .unwrap_err(),
        store.set_enabled_request(request(1), &[]).unwrap_err(),
        store.refresh_request(request(80), vec![a]).unwrap_err(),
    ] {
        assert_eq!(error.code, ErrorCode::VersionConflict);
        assert_eq!(error.field.as_deref(), Some("requestId"));
        assert!(!error.retryable);
    }
    assert_eq!(store.profile_list().unwrap().enabled_ids, first_order);
}

#[test]
fn enabled_request_rolls_back_a_failed_receipt_with_no_partial_change() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&db, io, codec()).unwrap();
    let a = store
        .register_remote("A", RemoteSubscription::new(ALPHA.into()))
        .unwrap()
        .id;
    let b = store
        .register_remote("B", RemoteSubscription::new(BETA.into()))
        .unwrap()
        .id;
    store.set_enabled(std::slice::from_ref(&a)).unwrap();

    let connection = rusqlite::Connection::open(&db).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER reject_enable_receipt BEFORE INSERT ON profile_request_results
         BEGIN SELECT RAISE(ABORT, 'test receipt write failure'); END;",
        )
        .unwrap();
    let error = store
        .set_enabled_request(request(80), std::slice::from_ref(&b))
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("storage"));
    assert_eq!(
        store.profile_list().unwrap().enabled_ids.as_slice(),
        std::slice::from_ref(&a)
    );

    connection
        .execute_batch("DROP TRIGGER reject_enable_receipt;")
        .unwrap();
    let reply = store
        .set_enabled_request(request(80), &[b.clone(), a.clone()])
        .unwrap();
    let ProfileWriteReply::SetEnabled { list } = reply else {
        panic!("unexpected enable receipt");
    };
    assert_eq!(list.enabled_ids, [b, a]);
}

#[test]
fn gzip_and_bounded_reads_preserve_cache_on_oversized_response() {
    let temp = tempdir().unwrap();
    let io = Arc::new(FixtureIo::default());
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(GOOD).unwrap();
    io.queue(ALPHA, Ok(download(&gzip.finish().unwrap())));
    let store =
        ProfileStore::open(&temp.path().join("profiles.sqlite"), io.clone(), codec()).unwrap();
    let id = store
        .import(request(1), vec![url(ALPHA)])
        .unwrap()
        .remove(0)
        .profile_id
        .unwrap();
    assert_eq!(store.cache(&id).unwrap().unwrap().original, GOOD);
    let large = Download {
        body: Box::new(std::io::repeat(0).take(MAX_PROFILE_BYTES as u64 + 1)),
        disposition: None,
        subscription_userinfo: None,
        profile_title: None,
    };
    io.queue(ALPHA, Ok(large));
    let failed = store.refresh(vec![id.clone()]).unwrap().remove(0);
    assert_eq!(failed.error.unwrap().field.as_deref(), Some("size"));
    io.queue(ALPHA, Ok(download(GOOD)));
    assert_eq!(
        store.refresh(vec![id.clone(), id.clone()]).unwrap()[1].status,
        RefreshStatus::Unchanged
    );
    assert_eq!(store.cache(&id).unwrap().unwrap().revision.0, "1");
    assert_eq!(store.cache(&id).unwrap().unwrap().original, GOOD);
}

#[test]
fn refresh_request_retains_its_targets_and_retries_only_failures_after_reopen() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    io.queue(ALPHA, Ok(download(GOOD)));
    io.queue(BETA, Ok(download(GOOD)));
    let profiles = store
        .import(request(1), vec![url(ALPHA), url(BETA)])
        .unwrap();
    let a = profiles[0].profile_id.clone().unwrap();
    let b = profiles[1].profile_id.clone().unwrap();
    io.queue(ALPHA, Ok(download(NEW)));
    io.queue(BETA, Err(SourceAccessError::Unavailable));
    let first = store.refresh_request(request(2), vec![]).unwrap();
    assert_eq!(first[0].status, RefreshStatus::Updated);
    assert_eq!(first[1].status, RefreshStatus::Failed);
    store.reorder(&[b.clone(), a.clone()]).unwrap();
    drop(store);

    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    assert_eq!(
        store
            .refresh_request(request(2), vec![b.clone()])
            .unwrap_err()
            .code,
        ErrorCode::VersionConflict
    );
    io.queue(BETA, Ok(download(NEW)));
    let retry = store.refresh_request(request(2), vec![]).unwrap();
    assert_eq!(retry[0], first[0]);
    assert_eq!(retry[1].profile_id, b);
    assert_eq!(retry[1].status, RefreshStatus::Updated);
    assert_eq!(store.cache(&a).unwrap().unwrap().revision.0, "2");
    assert_eq!(store.refresh_request(request(2), vec![]).unwrap(), retry);
}

#[test]
fn cache_and_receipt_commit_together_with_lossless_decimal_ids() {
    let temp = tempdir().unwrap();
    let db = temp.path().join("profiles.sqlite");
    let io = Arc::new(FixtureIo::default());
    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    let sql = rusqlite::Connection::open(&db).unwrap();
    sql.execute_batch(
        "INSERT INTO sqlite_sequence(name, seq) VALUES ('profiles', 9007199254740992);
         CREATE TRIGGER fail_receipt BEFORE INSERT ON profile_request_results
         BEGIN SELECT RAISE(ABORT, 'simulated receipt write failure'); END;",
    )
    .unwrap();
    io.queue(ALPHA, Ok(download(GOOD)));
    assert_eq!(
        store
            .import(request(1), vec![url(ALPHA)])
            .unwrap_err()
            .field
            .as_deref(),
        Some("storage")
    );
    assert!(store.list().unwrap().is_empty());
    let rows: i64 = sql
        .query_row("SELECT count(*) FROM profile_cache", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
    sql.execute_batch("DROP TRIGGER fail_receipt").unwrap();
    drop(store);
    drop(sql);

    let store = ProfileStore::open(&db, io.clone(), codec()).unwrap();
    io.queue(ALPHA, Ok(download(GOOD)));
    let result = store
        .import(request(1), vec![url(ALPHA)])
        .unwrap()
        .remove(0);
    let id = ProfileId("9007199254740993".into());
    assert_eq!(result.profile_id.as_ref(), Some(&id));
    assert_eq!(store.list().unwrap()[0].id, id);
    assert_eq!(store.cache(&id).unwrap().unwrap().original, GOOD);
    assert!(
        serde_json::to_string(&result)
            .unwrap()
            .contains("\"9007199254740993\"")
    );
}
