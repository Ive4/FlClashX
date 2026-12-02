use crate::{
    ProfileCodec, ProfileCounts, ProfileIo, SubscriptionUserinfo,
    credentials::{
        PROXY_PASSWORD_MARKER, PendingCredential, RemoteAuthentication, local_proxy_content,
        remote_key, take_url_userinfo,
    },
    drafts::{
        self, DRAFT_CONFIRMATION_PENDING, DRAFT_FIELDS, DRAFT_JOIN, EFFECTIVE_DRAFT_JOIN,
        draft_confirmation_error, summary_row,
    },
    refresh_workers::RefreshWorkers,
    requests::RequestBatch,
    sources::{ValidatedSource, clean_label, invalid, is_age, remote_url},
};
use flclash_contracts::{
    config::{
        ApplicationRules, ApplyEffect, ApplyReceipt, ConfigFormat, ConfigSource, ProfileInputs,
        ProfileList, ProfileSubscriptionSchedule, ProfileSubscriptionUsage, ProfileSummary,
        ResourceRef, SettingsOverrides, SubscriptionQuota,
    },
    model::{
        AppError, ByteCount, CredentialRef, DurationSeconds, ErrorCode, ProfileId, ProfileRevision,
        RequestId, UnixSeconds,
    },
    wire::ProfileWriteReply,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::{Position, Url};
use zeroize::Zeroizing;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS profiles (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    position INTEGER NOT NULL,
    enabled_order INTEGER,
    label TEXT NOT NULL UNIQUE,
    kind INTEGER NOT NULL,
    url TEXT,
    url_key TEXT UNIQUE,
    age_credential TEXT,
    basic_credential TEXT,
    auto_update INTEGER NOT NULL DEFAULT 0,
    interval_seconds INTEGER NOT NULL DEFAULT 86400,
    last_attempt INTEGER,
    last_success INTEGER,
    usage TEXT,
    last_error TEXT,
    refresh_attempt INTEGER NOT NULL DEFAULT 0,
    refresh_owner TEXT
);
CREATE TABLE IF NOT EXISTS profile_cache (
    profile_id INTEGER NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    format INTEGER NOT NULL,
    original BLOB NOT NULL,
    content TEXT,
    hash TEXT NOT NULL,
    counts TEXT NOT NULL,
    resources TEXT NOT NULL,
    credential TEXT,
    proxy_password TEXT,
    PRIMARY KEY (profile_id, revision)
);
CREATE VIEW IF NOT EXISTS current_profile_cache AS
    SELECT * FROM profile_cache AS cache
    WHERE revision = (SELECT max(revision) FROM profile_cache WHERE profile_id = cache.profile_id);
CREATE TABLE IF NOT EXISTS subscription_settings (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    revision INTEGER NOT NULL,
    user_agent TEXT,
    user_agent_presets TEXT,
    toggle_connection_shortcut TEXT
);
INSERT OR IGNORE INTO subscription_settings (singleton, revision) VALUES (1, 1);
CREATE TABLE IF NOT EXISTS profile_requests (
    id TEXT PRIMARY KEY,
    fingerprint BLOB NOT NULL,
    refresh_targets TEXT,
    refresh_owner TEXT
);
CREATE TABLE IF NOT EXISTS profile_request_results (
    request_id TEXT NOT NULL REFERENCES profile_requests(id) ON DELETE CASCADE,
    item_index INTEGER NOT NULL,
    result TEXT NOT NULL,
    PRIMARY KEY (request_id, item_index)
);
";

const PROFILE_CONFIG_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS profile_config_versions (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    saved_revision INTEGER NOT NULL,
    applied_revision INTEGER,
    latest_apply TEXT
);
INSERT OR IGNORE INTO profile_config_versions (singleton, saved_revision) VALUES (1, 1);
CREATE TABLE IF NOT EXISTS profile_applied_sources (
    id INTEGER PRIMARY KEY,
    enabled_order INTEGER NOT NULL,
    position INTEGER NOT NULL,
    revision INTEGER,
    format INTEGER,
    original BLOB,
    content TEXT,
    hash TEXT,
    counts TEXT,
    resources TEXT,
    credential TEXT,
    proxy_password TEXT
);
CREATE TRIGGER IF NOT EXISTS profile_config_order_changed AFTER UPDATE OF enabled_order, position ON profiles
WHEN OLD.enabled_order IS NOT NEW.enabled_order
    OR (NEW.enabled_order IS NOT NULL AND OLD.position <> NEW.position)
BEGIN
    UPDATE profile_config_versions SET saved_revision = saved_revision + 1;
END;
CREATE TRIGGER IF NOT EXISTS profile_config_source_removed AFTER DELETE ON profiles
WHEN OLD.enabled_order IS NOT NULL
BEGIN
    UPDATE profile_config_versions SET saved_revision = saved_revision + 1;
END;
CREATE TRIGGER IF NOT EXISTS profile_config_source_updated AFTER INSERT ON profile_cache
WHEN EXISTS (SELECT 1 FROM profiles WHERE id = NEW.profile_id AND enabled_order IS NOT NULL)
BEGIN
    UPDATE profile_config_versions SET saved_revision = saved_revision + 1;
END;
";

const PROFILE_FIELDS: &str = "
    p.kind, c.hash, c.counts,
    p.auto_update, p.interval_seconds, p.last_attempt, p.last_success,
    p.usage, p.last_error, p.refresh_owner, p.enabled_order,
    (SELECT min(enabled_order) FROM profiles), c.revision
";
pub(crate) const PROFILE_JOIN: &str =
    "FROM profiles AS p LEFT JOIN current_profile_cache AS c ON c.profile_id = p.id";
const CACHE_FIELDS: &str = "c.revision, c.format, c.original, c.content, c.hash, c.counts, c.resources, c.credential, c.proxy_password";
pub(crate) const REMOTE_FIELDS: &str =
    "url, age_credential, auto_update, interval_seconds, basic_credential";

pub struct ProfileStore {
    connection: Mutex<Connection>,
    pub(crate) io: Arc<dyn ProfileIo>,
    pub(crate) codec: ProfileCodec,
    pub(crate) refresh_workers: RefreshWorkers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum SourceKind {
    Local = 0,
    Remote = 1,
    Custom = 2,
}

#[derive(Clone)]
pub struct RemoteSubscription {
    pub url: String,
    pub age_credential: Option<CredentialRef>,
    pub auto_update: bool,
    pub interval: Duration,
    pub(crate) authentication: Option<RemoteAuthentication>,
}

impl RemoteSubscription {
    pub fn new(url: String) -> Self {
        Self {
            url,
            age_credential: None,
            auto_update: true,
            interval: Duration::from_secs(86_400),
            authentication: None,
        }
    }

    fn validated_url(&self) -> Result<Url, AppError> {
        if self.interval.as_secs() == 0
            || self.interval.as_secs() > i32::MAX as u64
            || self.interval.subsec_nanos() != 0
        {
            return Err(invalid("interval"));
        }
        remote_url(&self.url)
    }

    pub(crate) fn storage_key(&self) -> Result<String, AppError> {
        let mut url = self.validated_url()?;
        let userinfo = take_url_userinfo(&mut url)?;
        Ok(remote_key(
            &url,
            userinfo.as_ref().map(|value| value.as_str()),
            self,
        ))
    }

    pub(crate) fn host_label(&self) -> String {
        remote_url(&self.url)
            .ok()
            .and_then(|url| clean_label(url.host_str()?))
            .unwrap_or_else(|| "Subscription".into())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileMetadata {
    pub summary: ProfileSummary,
    pub kind: SourceKind,
    pub enabled: bool,
    pub primary: bool,
    pub updating: bool,
    pub auto_update: bool,
    pub interval: Duration,
    pub last_attempt: Option<u64>,
    pub last_success: Option<u64>,
    pub last_error: Option<AppError>,
    pub cached_hash: Option<String>,
    pub cached_revision: Option<ProfileRevision>,
    pub usage: Option<SubscriptionUserinfo>,
    pub counts: ProfileCounts,
}

pub struct CachedProfile {
    pub revision: ProfileRevision,
    pub format: ConfigFormat,
    pub hash: String,
    pub original: Vec<u8>,
    pub counts: ProfileCounts,
    pub resources: Vec<ResourceRef>,
    content: Option<String>,
    credential: Option<CredentialRef>,
    proxy_password: Option<CredentialRef>,
}

pub(crate) struct Candidate {
    pub label: String,
    pub kind: SourceKind,
    pub remote: Option<RemoteSubscription>,
    pub cache: ValidatedSource,
    pub usage: Option<SubscriptionUserinfo>,
}

impl ProfileStore {
    /// Open the rewrite's SQLite file in the host's private application data directory.
    pub fn open(
        database: &Path,
        io: Arc<dyn ProfileIo>,
        codec: ProfileCodec,
    ) -> Result<Self, AppError> {
        if database.as_os_str().is_empty() || database == Path::new(":memory:") {
            return Err(invalid("storage"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;

            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(database)
                .map_err(|_| storage_error())?;
        }
        let mut connection = db(Connection::open(database))?;
        db(connection.busy_timeout(Duration::from_secs(5)))?;
        db(connection.execute_batch("PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;"))?;
        let tx = db(connection.transaction_with_behavior(TransactionBehavior::Immediate))?;
        db(tx.execute_batch(SCHEMA))?;
        add_text_column(&tx, "subscription_settings", "user_agent_presets")?;
        add_text_column(&tx, "subscription_settings", "toggle_connection_shortcut")?;
        add_text_column(&tx, "subscription_settings", "application_rules")?;
        add_text_column(&tx, "subscription_settings", "network_overrides")?;
        crate::subscription_settings::install_schema(&tx)?;
        crate::webdav_account::install_schema(&tx)?;
        crate::snippet_account::install_schema(&tx)?;
        add_text_column(&tx, "profiles", "refresh_owner")?;
        add_text_column(&tx, "profile_requests", "refresh_owner")?;
        add_text_column(&tx, "profiles", "basic_credential")?;
        add_text_column(&tx, "profile_cache", "proxy_password")?;
        upgrade_url_keys(&tx)?;
        db(tx.execute_batch(PROFILE_CONFIG_SCHEMA))?;
        add_text_column(&tx, "profile_config_versions", "latest_apply")?;
        add_text_column(&tx, "profile_config_versions", "application_rules")?;
        add_text_column(&tx, "profile_config_versions", "network_overrides")?;
        drafts::install_schema(&tx)?;
        crate::saved_script::install_schema(&tx)?;
        add_text_column(&tx, "profile_drafts", "credential")?;
        add_text_column(&tx, "profile_drafts", "rule_provider_file")?;
        if !column_exists(&tx, "profile_applied_sources", "draft_revision")? {
            db(tx.execute_batch(
                "ALTER TABLE profile_applied_sources ADD COLUMN draft_revision INTEGER;
                 ALTER TABLE profile_applied_sources ADD COLUMN draft_format INTEGER;
                 ALTER TABLE profile_applied_sources ADD COLUMN draft_content TEXT;",
            ))?;
        }
        add_text_column(&tx, "profile_applied_sources", "draft_credential")?;
        add_text_column(&tx, "profile_applied_sources", "draft_rule_provider_file")?;
        crate::rule_provider_file::install_schema(&tx)?;
        db(tx.commit())?;
        let store = Self {
            connection: Mutex::new(connection),
            io,
            codec,
            refresh_workers: RefreshWorkers::for_database(database)?,
        };
        store.collect_rule_provider_identities();
        Ok(store)
    }

    pub fn list(&self) -> Result<Vec<ProfileSummary>, AppError> {
        Ok(self.profile_list()?.profiles)
    }

    pub fn profile_list(&self) -> Result<ProfileList, AppError> {
        self.read(query_profile_list)
    }

    pub fn metadata(&self, id: &ProfileId) -> Result<ProfileMetadata, AppError> {
        let number = profile_number(id)?;
        self.read(|connection| {
            let entry = read_metadata(connection, number)?.ok_or_else(|| missing_profile(id))?;
            self.live_metadata(entry)
        })
    }

    pub fn list_metadata(&self) -> Result<Vec<ProfileMetadata>, AppError> {
        self.read(|connection| {
            let sql = format!(
                "SELECT {DRAFT_FIELDS}, {PROFILE_FIELDS}
                 {PROFILE_JOIN} {DRAFT_JOIN} ORDER BY p.position, p.id"
            );
            all_rows(connection, &sql, [], metadata_row)?
                .into_iter()
                .map(|entry| self.live_metadata(entry))
                .collect()
        })
    }

    fn live_metadata(
        &self,
        (mut entry, _, owner): MetadataRow,
    ) -> Result<ProfileMetadata, AppError> {
        entry.updating = self.refresh_workers.is_live(owner.as_deref())?;
        Ok(entry)
    }

    pub fn cache(&self, id: &ProfileId) -> Result<Option<CachedProfile>, AppError> {
        self.read_cache(id, None)
    }

    pub fn cache_at(
        &self,
        id: &ProfileId,
        revision: &ProfileRevision,
    ) -> Result<Option<CachedProfile>, AppError> {
        let version = decimal_number(&revision.0).ok_or_else(|| invalid("revision"))?;
        self.read_cache(id, Some(version))
    }

    fn read_cache(
        &self,
        id: &ProfileId,
        revision: Option<i64>,
    ) -> Result<Option<CachedProfile>, AppError> {
        let number = profile_number(id)?;
        self.read(|connection| {
            let sql = format!(
                "SELECT {CACHE_FIELDS} FROM profile_cache AS c
                WHERE c.profile_id = ?1 AND (?2 IS NULL OR c.revision = ?2)
                ORDER BY c.revision DESC LIMIT 1"
            );
            db(connection
                .query_row(&sql, params![number, revision], cache_row)
                .optional())
        })
    }

    /// Build the active source for Core on the host. It can contain resolved secrets.
    pub fn config_source(&self, id: &ProfileId) -> Result<Option<ConfigSource>, AppError> {
        self.cache(id)?
            .map(|cache| self.resolve_source(id, cache))
            .transpose()
    }

    /// Capture the active sources before invoking the host's credential resolver.
    pub fn inputs(
        &self,
        base_revision: ProfileRevision,
        overrides: SettingsOverrides,
        application_rules: ApplicationRules,
    ) -> Result<ProfileInputs, AppError> {
        let profiles = self.read(|connection| {
            let sql = format!(
                "SELECT {CACHE_FIELDS}, p.id, p.enabled_order {PROFILE_JOIN}
                WHERE p.enabled_order IS NOT NULL ORDER BY p.position, p.id"
            );
            all_rows(connection, &sql, [], input_row)
        })?;
        self.resolve_inputs(base_revision, overrides, application_rules, profiles)
    }

    pub fn profile_config_revisions(
        &self,
    ) -> Result<(ProfileRevision, Option<ProfileRevision>), AppError> {
        self.read(config_revisions)
    }

    pub fn stopped_apply_candidate(
        &self,
        revision: &ProfileRevision,
        overrides: SettingsOverrides,
    ) -> Result<(ProfileInputs, Vec<ProfileId>), AppError> {
        let (inputs, authored, _) = self.apply_candidate(revision, overrides, false)?;
        Ok((inputs, authored))
    }

    pub fn apply_candidate(
        &self,
        revision: &ProfileRevision,
        overrides: SettingsOverrides,
        running: bool,
    ) -> Result<(ProfileInputs, Vec<ProfileId>, bool), AppError> {
        self.generation_candidate(revision, None, overrides, running)
    }

    pub fn preview_candidate(
        &self,
        id: &ProfileId,
        revision: &ProfileRevision,
    ) -> Result<ProfileInputs, AppError> {
        self.generation_candidate(revision, Some(id), SettingsOverrides::default(), true)
            .map(|(inputs, _, _)| inputs)
            .map_err(|error| profile_error(error, id))
    }

    fn generation_candidate(
        &self,
        revision: &ProfileRevision,
        profile: Option<&ProfileId>,
        overrides: SettingsOverrides,
        allow_http_rules: bool,
    ) -> Result<(ProfileInputs, Vec<ProfileId>, bool), AppError> {
        let number = profile.map(profile_number).transpose()?;
        let (profiles, application_rules, overrides) = self.read(|connection| {
            let tx = db(connection.unchecked_transaction())?;
            let saved = match (profile, number) {
                (Some(id), Some(number)) => metadata(&tx, number)?
                    .ok_or_else(|| missing_profile(id))?.summary.draft_revision,
                _ => config_revisions(&tx)?.0,
            };
            if saved != *revision {
                return Err(conflict("revision"));
            }
            let sql = format!(
                "SELECT {CACHE_FIELDS}, p.id, coalesce(p.enabled_order, 0) AS enabled_order, e.revision AS draft_revision,
                    e.format AS draft_format, e.content AS draft_content, e.resources AS draft_resources,
                    e.credential AS draft_credential, e.rule_provider_file AS draft_rule_provider_file,
                    p.age_credential IS NOT NULL AS has_age_key, p.effective_draft_revision
                 {PROFILE_JOIN} {EFFECTIVE_DRAFT_JOIN}
                 WHERE (?1 IS NULL AND p.enabled_order IS NOT NULL) OR p.id = ?1
                 ORDER BY p.position, p.id"
            );
            let profiles = all_rows(&tx, &sql, [number], |row| {
                Ok((
                    input_with_draft(row)?,
                    row.get::<_, bool>("has_age_key")?,
                    json_column::<Vec<ResourceRef>>(row, "draft_resources")?,
                    row.get::<_, Option<i64>>("effective_draft_revision")?,
                ))
            })?;
            let (rules, saved_overrides) = db(tx.query_row(
                "SELECT application_rules, network_overrides FROM subscription_settings WHERE singleton = 1",
                [],
                |row| Ok((json_column::<ApplicationRules>(row, "application_rules")?,
                    json_column::<SettingsOverrides>(row, "network_overrides")?)),
            ))?;
            Ok((profiles, rules.unwrap_or_default(), saved_overrides.unwrap_or(overrides)))
        })?;
        let mut authored = Vec::new();
        let mut needs_provider_payloads = false;
        let mut candidates = Vec::with_capacity(profiles.len());
        for (mut profile, has_age_key, resources, effective) in profiles {
            if effective == Some(DRAFT_CONFIRMATION_PENDING) {
                return Err(draft_confirmation_error(&profile.id));
            }
            if let Some(draft) = &mut profile.draft {
                let rule_provider_file = profile.draft_rule_provider_file.take();
                let validated = self.validate_authored_draft(
                    draft,
                    profile.cache.as_ref(),
                    profile.draft_credential.as_ref(),
                    has_age_key,
                    resources,
                    rule_provider_file.as_ref(),
                    allow_http_rules,
                )?;
                needs_provider_payloads |= rule_provider_file.is_none()
                    && (validated.counts.proxy_providers > 0
                        || validated.counts.rule_providers > 0);
                draft.content = validated.content;
                authored.push(profile.id.clone());
            }
            candidates.push(profile);
        }
        let inputs =
            self.resolve_inputs(revision.clone(), overrides, application_rules, candidates)?;
        Ok((inputs, authored, needs_provider_payloads))
    }

    fn validate_authored_draft(
        &self,
        draft: &ConfigSource,
        cache: Option<&CachedProfile>,
        draft_credential: Option<&CredentialRef>,
        has_age_key: bool,
        resources: Option<Vec<ResourceRef>>,
        rule_provider_file: Option<&crate::rule_provider_file::RuleProviderFile>,
        running: bool,
    ) -> Result<ValidatedSource, AppError> {
        let unsupported = |field: &str| AppError {
            field: Some(field.into()),
            profile_id: Some(draft.id.clone()),
            ..AppError::new(ErrorCode::UnsupportedConfig)
        };
        let cache = cache.ok_or_else(|| unsupported("sources"))?;
        let encrypted = is_age(draft.content.as_bytes());
        let protected = has_age_key || cache.credential.is_some() || is_age(&cache.original);
        if protected && !encrypted {
            return Err(unsupported("ageCredential"));
        }
        if cache.proxy_password.is_some() {
            return Err(unsupported("password"));
        }
        if draft.format != ConfigFormat::Yaml || cache.format != ConfigFormat::Yaml {
            return Err(unsupported("format"));
        }
        let mut source =
            self.validate_draft_payload(draft, draft_credential.or(cache.credential.as_ref()))?;
        if let Some(file) = rule_provider_file {
            if resources.as_deref() != Some(&[file.reference(&draft.id)]) {
                return Err(unsupported("resources"));
            }
            source.content = self
                .materialize_rule_provider_file(&source.content, file)
                .map_err(|error| profile_error(error, &draft.id))?;
        } else if resources.is_some_and(|items| !items.is_empty()) {
            return Err(unsupported("resources"));
        }
        let document = self
            .codec
            .parse_yaml(&source.content)
            .map_err(|_| profile_error(invalid("content"), &draft.id))?;
        if let Some(field) = unsupported_authored_resource(&document, running) {
            return Err(unsupported(field));
        }
        Ok(source)
    }

    fn validate_draft_payload(
        &self,
        draft: &ConfigSource,
        credential: Option<&CredentialRef>,
    ) -> Result<ValidatedSource, AppError> {
        self.validate_source(
            draft.content.as_bytes().to_vec(),
            credential,
            Some(draft.format),
            false,
            vec![],
        )
        .map_err(|error| profile_error(error, &draft.id))
    }

    pub fn profile_boot_state(
        &self,
    ) -> Result<(ProfileRevision, Option<(ProfileId, ApplyReceipt)>), AppError> {
        self.read(|connection| {
            let tx = db(connection.unchecked_transaction())?;
            let (saved, applied) = config_revisions(&tx)?;
            let Some(applied) = applied else {
                return Ok((saved, None));
            };
            let (primary, receipt) = db(tx.query_row(
                "SELECT s.id, v.latest_apply FROM profile_config_versions AS v
                 CROSS JOIN profile_applied_sources AS s WHERE v.singleton = 1
                 ORDER BY s.enabled_order, s.id LIMIT 1",
                [],
                |row| {
                    Ok((
                        ProfileId(row.get::<_, i64>(0)?.to_string()),
                        json_column::<ApplyReceipt>(row, 1)?,
                    ))
                },
            ))?;
            let mut receipt = receipt.unwrap_or_else(|| ApplyReceipt {
                saved_revision: applied.clone(),
                running_revision: None,
                active_source_ids: Vec::new(),
                issues: Vec::new(),
                effect: ApplyEffect::DraftOnly,
            });
            if receipt.saved_revision != applied
                || receipt.running_revision.is_some()
                || receipt.effect != ApplyEffect::DraftOnly
            {
                return Err(storage_error());
            }
            receipt.active_source_ids.clear();
            Ok((saved, Some((primary, receipt))))
        })
    }

    pub fn applied_inputs(
        &self,
        overrides: SettingsOverrides,
    ) -> Result<Option<ProfileInputs>, AppError> {
        self.read(|connection| {
            let sql = format!(
                "SELECT {CACHE_FIELDS}, c.id, c.enabled_order, draft_revision, draft_format, draft_content, draft_credential, draft_rule_provider_file
                 FROM profile_applied_sources AS c ORDER BY c.position, c.id"
            );
            let tx = db(connection.unchecked_transaction())?;
            let (_, revision) = config_revisions(&tx)?;
            let Some(revision) = revision else {
                return Ok(None);
            };
            let profiles = all_rows(&tx, &sql, [], input_with_draft)?;
            let (rules, applied_overrides) = db(tx.query_row(
                "SELECT application_rules, network_overrides FROM profile_config_versions WHERE singleton = 1",
                [],
                |row| Ok((json_column::<ApplicationRules>(row, "application_rules")?,
                    json_column::<SettingsOverrides>(row, "network_overrides")?)),
            ))?;
            self.resolve_inputs(revision, applied_overrides.unwrap_or(overrides), rules.unwrap_or_default(), profiles)
                .map(Some)
        })
    }

    pub fn profile_apply_receipt(
        &self,
        request: &RequestId,
        expected: &ProfileRevision,
        revision: &ProfileRevision,
    ) -> Result<Option<ApplyReceipt>, AppError> {
        RequestBatch::replay(self, request, &("apply/v1", expected, revision))
    }

    pub fn apply_enabled_request(
        &self,
        request: RequestId,
        expected: &ProfileRevision,
        receipt: &ApplyReceipt,
    ) -> Result<ApplyReceipt, AppError> {
        let result = RequestBatch::bind_with(
            self,
            request,
            &("apply/v1", expected, &receipt.saved_revision),
            |tx, request| {
                if let Some(receipt) = request.result(tx, 0)? {
                    return Ok(receipt);
                }
                let (saved, _) = config_revisions(tx)?;
                if saved != receipt.saved_revision {
                    return Err(conflict("revision"));
                }
                db(tx.execute("DELETE FROM profile_applied_sources", []))?;
                let copied = db(tx.execute(
                    &format!(
                        "INSERT INTO profile_applied_sources (id, enabled_order, position,
                             revision, format, original, content, hash, counts, resources, credential,
                             proxy_password, draft_revision, draft_format, draft_content, draft_credential, draft_rule_provider_file)
                         SELECT p.id, p.enabled_order, p.position, {CACHE_FIELDS}, e.revision, e.format, e.content, e.credential, e.rule_provider_file
                         {PROFILE_JOIN} {EFFECTIVE_DRAFT_JOIN} WHERE p.enabled_order IS NOT NULL"
                    ),
                    [],
                ))?;
                if copied == 0 {
                    return Err(invalid("enabledIds"));
                }
                let mut boot_receipt = receipt.clone();
                boot_receipt.running_revision = None;
                boot_receipt.active_source_ids.clear();
                boot_receipt.effect = ApplyEffect::DraftOnly;
                db(tx.execute(
                    "UPDATE profile_config_versions SET applied_revision = saved_revision, latest_apply = ?1,
                     application_rules = (SELECT application_rules FROM subscription_settings WHERE singleton = 1),
                     network_overrides = (SELECT network_overrides FROM subscription_settings WHERE singleton = 1)
                     WHERE singleton = 1",
                    [json_encode(&boot_receipt)?],
                ))?;
                request.save(tx, 0, receipt)?;
                Ok(receipt.clone())
            },
        );
        self.collect_rule_provider_identities();
        result
    }

    fn resolve_inputs(
        &self,
        base_revision: ProfileRevision,
        overrides: SettingsOverrides,
        application_rules: ApplicationRules,
        profiles: Vec<InputRow>,
    ) -> Result<ProfileInputs, AppError> {
        let mut enabled = Vec::with_capacity(profiles.len());
        let mut sources = Vec::with_capacity(profiles.len());
        for InputRow {
            id,
            order,
            cache,
            draft,
            draft_credential,
            draft_rule_provider_file,
        } in profiles
        {
            if let Some(mut draft) = draft {
                if is_age(draft.content.as_bytes()) {
                    let credential = draft_credential
                        .as_ref()
                        .or_else(|| cache.as_ref().and_then(|cache| cache.credential.as_ref()));
                    draft.content = self.validate_draft_payload(&draft, credential)?.content;
                }
                if let Some(file) = draft_rule_provider_file {
                    draft.content = self
                        .materialize_rule_provider_file(&draft.content, &file)
                        .map_err(|error| profile_error(error, &id))?;
                }
                sources.push(draft);
            } else if let Some(cache) = cache {
                sources.push(self.resolve_source(&id, cache)?);
            }
            enabled.push((order, id));
        }
        enabled.sort_unstable_by_key(|(order, _)| *order);
        Ok(ProfileInputs {
            base_revision,
            enabled_ids: enabled.into_iter().map(|(_, id)| id).collect(),
            sources,
            overrides,
            application_rules,
        })
    }

    fn resolve_source(
        &self,
        id: &ProfileId,
        cache: CachedProfile,
    ) -> Result<ConfigSource, AppError> {
        let mut content = match cache.content {
            Some(text) => text,
            None if cache.credential.is_some() || is_age(&cache.original) => {
                self.validate_source(
                    cache.original,
                    cache.credential.as_ref(),
                    (cache.format == ConfigFormat::ProxyList).then_some(cache.format),
                    true,
                    vec![],
                )
                .map_err(|error| profile_error(error, id))?
                .content
            }
            None => String::from_utf8(cache.original)
                .map_err(|_| profile_error(invalid("content"), id))?,
        };
        if let Some(reference) = cache.proxy_password {
            let mut password = self
                .io
                .resolve_credential(&reference)
                .map_err(|error| profile_error(error.app_error("password"), id))?;
            let mut active = local_proxy_content(&content, &mut password)
                .map_err(|error| profile_error(error, id))?;
            content = std::mem::take(&mut *active);
        }
        Ok(ConfigSource {
            id: id.clone(),
            revision: cache.revision,
            format: cache.format,
            content,
        })
    }

    /// Access the private URL for an explicit user share or copy operation.
    pub fn share_url(&self, id: &ProfileId) -> Result<Option<String>, AppError> {
        let Some(remote) = self.remote(id)? else {
            return Ok(None);
        };
        let mut url = remote_url(&remote.url).map_err(|error| profile_error(error, id))?;
        let userinfo = self
            .remote_userinfo(&remote, &mut url)
            .map_err(|error| profile_error(error, id))?;
        Ok(Some(match userinfo {
            Some(userinfo) => format!(
                "{}{userinfo}@{}",
                &url[..Position::BeforeHost],
                &url[Position::BeforeHost..],
                userinfo = userinfo.as_str()
            ),
            None => url.into(),
        }))
    }

    pub fn export_profile(
        &self,
        id: &ProfileId,
        expected: &ProfileRevision,
    ) -> Result<(String, &'static str, Zeroizing<Vec<u8>>), AppError> {
        let detail = self.detail(id)?;
        if &detail.summary.draft_revision != expected {
            return Err(profile_error(conflict("expected"), id));
        }
        let cache = self.cache(id)?;
        if &self.metadata(id)?.summary.draft_revision != expected {
            return Err(profile_error(conflict("expected"), id));
        }
        let cache = match cache {
            Some(cache) if detail.draft.content.is_empty() && is_age(&cache.original) => {
                return Ok((detail.summary.label, "age", Zeroizing::new(cache.original)));
            }
            cache => cache,
        };
        let content = detail.draft.content;
        if content.trim().is_empty() {
            return Err(profile_error(invalid("profileExport"), id));
        }
        let format = match detail.draft.format {
            ConfigFormat::Yaml => "yaml",
            ConfigFormat::ProxyList => "txt",
        };
        let bytes = if let Some(reference) = cache.and_then(|entry| entry.proxy_password)
            && content.contains(PROXY_PASSWORD_MARKER)
        {
            let mut password = self.io.resolve_credential(&reference)
                .map_err(|error| profile_error(error.app_error("password"), id))?;
            let mut hydrated = local_proxy_content(&content, &mut password)
                .map_err(|error| profile_error(error, id))?;
            std::mem::take(&mut *hydrated).into_bytes()
        } else {
            content.into_bytes()
        };
        Ok((detail.summary.label, format, Zeroizing::new(bytes)))
    }

    /// Subscription edits may contain a private URL. Keep them on the host side.
    pub fn remote(&self, id: &ProfileId) -> Result<Option<RemoteSubscription>, AppError> {
        let number = profile_number(id)?;
        self.read(|connection| {
            let sql = format!("SELECT {REMOTE_FIELDS} FROM profiles WHERE id = ?1");
            let remote = db(connection.query_row(&sql, [number], remote_row).optional())?;
            remote.ok_or_else(|| missing_profile(id))
        })
    }

    pub fn save_subscription_schedule(
        &self,
        request_id: RequestId,
        expected: &ProfileSubscriptionSchedule,
        auto_update: bool,
        interval: Option<DurationSeconds>,
    ) -> Result<ProfileSubscriptionSchedule, AppError> {
        let id = &expected.id;
        let number = profile_number(id)?;
        let interval_seconds = interval
            .as_ref()
            .map(|seconds| {
                decimal_number(&seconds.0)
                    .filter(|seconds| *seconds > 0)
                    .ok_or_else(|| invalid("intervalSeconds"))
            })
            .transpose()
            .map_err(|error| profile_error(error, id))?;
        RequestBatch::bind_with(
            self,
            request_id,
            &("saveSubscriptionSchedule/v1", expected, auto_update, &interval),
            |tx, request| {
                if let Some(saved) = request.result(tx, 0)? {
                    return Ok(saved);
                }
                let entry = metadata(tx, number)?.ok_or_else(|| missing_profile(id))?;
                let current = subscription_schedule(&entry).ok_or_else(|| invalid("remote"))?;
                if &current != expected {
                    return Err(conflict("subscriptionSchedule"));
                }
                db(tx.execute(
                    "UPDATE profiles SET auto_update = ?1, interval_seconds = coalesce(?2, interval_seconds) WHERE id = ?3",
                    params![auto_update, interval_seconds, number],
                ))?;
                let saved = ProfileSubscriptionSchedule {
                    id: id.clone(),
                    auto_update,
                    interval_seconds: interval.clone().unwrap_or(current.interval_seconds),
                };
                request.save(tx, 0, &saved)?;
                Ok(saved)
            },
        )
        .map_err(|error| profile_error(error, id))
    }

    pub fn edit_remote(&self, id: &ProfileId, remote: RemoteSubscription) -> Result<(), AppError> {
        let number = profile_number(id)?;
        let (remote, pending) = self
            .protect_remote(remote)
            .map_err(|error| profile_error(error, id))?;
        self.write(|tx| write_remote_settings(tx, id, number, &remote, false))?;
        if let Some(pending) = pending {
            pending.retain();
        }
        Ok(())
    }

    pub fn rename(&self, id: &ProfileId, label: &str) -> Result<ProfileSummary, AppError> {
        let number = profile_number(id)?;
        let label = clean_label(label).ok_or_else(|| profile_error(invalid("label"), id))?;
        self.write(|tx| {
            let label = unique_label(tx, &label, Some(number))?;
            let current = metadata(tx, number)?
                .ok_or_else(|| missing_profile(id))?
                .summary;
            if current.label == label {
                return Ok(current);
            }
            drafts::rename(tx, number, &label, &current.draft_revision)?;
            metadata(tx, number)?
                .map(|entry| entry.summary)
                .ok_or_else(|| missing_profile(id))
        })
        .map_err(|error| profile_error(error, id))
    }

    pub fn delete(&self, id: &ProfileId) -> Result<(), AppError> {
        let number = profile_number(id)?;
        self.write(|tx| delete_profile(tx, id, number))?;
        self.collect_rule_provider_identities();
        Ok(())
    }

    pub fn delete_request(
        &self,
        request_id: RequestId,
        id: ProfileId,
        expected: &ProfileRevision,
    ) -> Result<(ProfileWriteReply, bool), AppError> {
        let (list, invalidated) =
            RequestBatch::bind_with(self, request_id, &("deleteProfile/v1", &id, expected), |tx, request| {
                if let Some(result) = request.result(tx, 0)? {
                    return Ok(result);
                }
                let number = profile_number(&id)?;
                let current = metadata(tx, number)?.ok_or_else(|| missing_profile(&id))?;
                if &current.summary.draft_revision != expected {
                    return Err(profile_error(conflict("expected"), &id));
                }
                let invalidated = delete_profile(tx, &id, number)?;
                let result = (query_profile_list(tx)?, invalidated);
                request.save(tx, 0, &result)?;
                Ok(result)
            })?;
        self.collect_rule_provider_identities();
        Ok((ProfileWriteReply::Delete { id, list }, invalidated))
    }

    pub fn reorder(&self, ids: &[ProfileId]) -> Result<(), AppError> {
        self.write(|tx| reorder_profiles(tx, ids))
    }

    pub fn reorder_request(
        &self,
        request_id: RequestId,
        expected: &[ProfileId],
        ids: &[ProfileId],
    ) -> Result<ProfileWriteReply, AppError> {
        let list = RequestBatch::bind_with(
            self,
            request_id,
            &("reorderProfiles/v1", expected, ids),
            |tx, request| {
                if let Some(list) = request.result(tx, 0)? {
                    return Ok(list);
                }
                let current = query_profile_list(tx)?;
                if !current.profiles.iter().map(|item| &item.id).eq(expected) {
                    return Err(conflict("order"));
                }
                let list = if ids == expected {
                    current
                } else {
                    reorder_profiles(tx, ids)?;
                    query_profile_list(tx)?
                };
                request.save(tx, 0, &list)?;
                Ok(list)
            },
        )?;
        Ok(ProfileWriteReply::Reorder { list })
    }

    pub fn set_enabled(&self, ids: &[ProfileId]) -> Result<(), AppError> {
        self.write(|tx| set_enabled_order(tx, ids))
    }

    pub fn set_enabled_request(
        &self,
        request_id: RequestId,
        ids: &[ProfileId],
    ) -> Result<ProfileWriteReply, AppError> {
        let list =
            RequestBatch::bind_with(self, request_id, &("setEnabled/v1", ids), |tx, request| {
                if let Some(list) = request.result(tx, 0)? {
                    return Ok(list);
                }
                set_enabled_order(tx, ids)?;
                let list = query_profile_list(tx)?;
                request.save(tx, 0, &list)?;
                Ok(list)
            })?;
        Ok(ProfileWriteReply::SetEnabled { list })
    }

    /// Register remote metadata for an existing subscription whose cache is absent.
    pub fn register_remote(
        &self,
        label: &str,
        remote: RemoteSubscription,
    ) -> Result<ProfileSummary, AppError> {
        let (remote, pending) = self.protect_remote(remote)?;
        let key = remote.storage_key()?;
        let label = clean_label(label).unwrap_or_else(|| remote.host_label());
        let (summary, inserted) = self.write(|tx| {
            let (number, inserted) = match remote_id(tx, &key)? {
                Some(id) => (id, false),
                None => (
                    insert_profile(tx, &label, SourceKind::Remote, Some(&remote))?,
                    true,
                ),
            };
            let summary = metadata(tx, number)?.ok_or_else(storage_error)?.summary;
            Ok((summary, inserted))
        })?;
        if inserted && let Some(pending) = pending {
            pending.retain();
        }
        Ok(summary)
    }

    pub(crate) fn protect_remote(
        &self,
        mut remote: RemoteSubscription,
    ) -> Result<(RemoteSubscription, Option<PendingCredential<'_>>), AppError> {
        let mut url = remote.validated_url()?;
        let pending = if let Some(userinfo) = take_url_userinfo(&mut url)? {
            let pending = PendingCredential::store(&*self.io, &userinfo, "url")?;
            remote.authentication = Some(RemoteAuthentication::new(
                pending.reference().clone(),
                &url,
                &userinfo,
            ));
            Some(pending)
        } else {
            check_auth_origin(&remote, &url)?;
            None
        };
        remote.url = url.into();
        Ok((remote, pending))
    }

    pub(crate) fn remote_userinfo(
        &self,
        remote: &RemoteSubscription,
        url: &mut Url,
    ) -> Result<Option<Zeroizing<String>>, AppError> {
        let legacy_userinfo = take_url_userinfo(url)?;
        let Some(auth) = &remote.authentication else {
            return Ok(legacy_userinfo);
        };
        check_auth_origin(remote, url)?;
        let userinfo = self
            .io
            .resolve_credential(&auth.reference)
            .map_err(|error| error.app_error("url"))?;
        if !auth.accepts(&userinfo) {
            return Err(invalid("url"));
        }
        Ok(Some(userinfo))
    }

    pub(crate) fn read<T>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let connection = self.connection.lock().map_err(|_| storage_error())?;
        read(&connection)
    }

    pub(crate) fn write<T>(
        &self,
        write: impl FnOnce(&Transaction<'_>) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let mut connection = self.connection.lock().map_err(|_| storage_error())?;
        let tx = db(connection.transaction_with_behavior(TransactionBehavior::Immediate))?;
        let result = write(&tx)?;
        db(tx.commit())?;
        Ok(result)
    }
}

pub(crate) fn write_remote_settings(
    tx: &Transaction<'_>, id: &ProfileId, number: i64, remote: &RemoteSubscription, supersede_refresh: bool,
) -> Result<(), AppError> {
    let key = remote.storage_key().map_err(|error| profile_error(error, id))?;
    let legacy_key = legacy_remote_key(&key, number);
    let same_legacy_endpoint: bool = db(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM profiles WHERE id = ?1 AND url_key = ?2)",
        params![number, legacy_key],
        |row| row.get(0),
    ))?;
    let key = if same_legacy_endpoint {
        legacy_key
    } else {
        if remote_id(tx, &key)?.is_some_and(|other| other != number) {
            return Err(profile_error(conflict("url"), id));
        }
        key
    };
    let credential = remote.age_credential.as_ref().map(json_encode).transpose()?;
    let basic_credential = remote.authentication.as_ref().map(json_encode).transpose()?;
    let changed = db(tx.execute(
        "UPDATE profiles SET url = ?1, age_credential = ?2, auto_update = ?3,
            interval_seconds = ?4, url_key = ?5, basic_credential = ?6,
            refresh_attempt = refresh_attempt + (?9 OR url <> ?1 OR age_credential IS NOT ?2 OR basic_credential IS NOT ?6),
            refresh_owner = CASE WHEN ?9 OR url <> ?1 OR age_credential IS NOT ?2 OR basic_credential IS NOT ?6
                THEN NULL ELSE refresh_owner END
         WHERE id = ?7 AND kind = ?8",
        params![remote.url, credential, remote.auto_update, remote.interval.as_secs() as i64,
            key, basic_credential, number, SourceKind::Remote as i64, supersede_refresh],
    ))?;
    if changed == 0 {
        return Err(profile_error(invalid("remote"), id));
    }
    Ok(())
}

fn check_auth_origin(remote: &RemoteSubscription, url: &Url) -> Result<(), AppError> {
    if remote
        .authentication
        .as_ref()
        .is_some_and(|auth| auth.origin != url.origin().ascii_serialization())
    {
        return Err(invalid("url"));
    }
    Ok(())
}

fn subscription_schedule(entry: &ProfileMetadata) -> Option<ProfileSubscriptionSchedule> {
    (entry.kind == SourceKind::Remote).then(|| ProfileSubscriptionSchedule {
        id: entry.summary.id.clone(),
        auto_update: entry.auto_update,
        interval_seconds: DurationSeconds(entry.interval.as_secs().to_string()),
    })
}

fn query_profile_list(connection: &Connection) -> Result<ProfileList, AppError> {
    let sql = format!(
        "SELECT {DRAFT_FIELDS}, {PROFILE_FIELDS}
         {PROFILE_JOIN} {DRAFT_JOIN} ORDER BY p.position, p.id"
    );
    let entries = all_rows(connection, &sql, [], metadata_row)?;
    let subscription_schedules = entries.iter()
        .filter_map(|(entry, _, _)| subscription_schedule(entry))
        .collect();
    let mut enabled: Vec<_> = entries
        .iter()
        .filter_map(|(entry, order, _)| order.map(|order| (order, entry.summary.id.clone())))
        .collect();
    enabled.sort_unstable_by_key(|(order, _)| *order);
    let subscription_usage = entries
        .iter()
        .filter_map(|(entry, _, _)| {
            let usage = entry.usage.filter(|_| entry.kind == SourceKind::Remote)?;
            let quota = (usage.total > 0).then(|| SubscriptionQuota {
                used: ByteCount((u128::from(usage.upload) + u128::from(usage.download)).to_string()),
                total: ByteCount(usage.total.to_string()),
            });
            let expires_at = (usage.expire > 0).then(|| UnixSeconds(usage.expire.to_string()));
            (quota.is_some() || expires_at.is_some()).then(|| ProfileSubscriptionUsage {
                id: entry.summary.id.clone(),
                quota,
                expires_at,
            })
        })
        .collect();
    Ok(ProfileList {
        profiles: entries
            .into_iter()
            .map(|(entry, _, _)| entry.summary)
            .collect(),
        enabled_ids: enabled.into_iter().map(|(_, id)| id).collect(),
        subscription_usage,
        subscription_schedules,
    })
}

fn set_enabled_order(tx: &Transaction<'_>, ids: &[ProfileId]) -> Result<(), AppError> {
    db(tx.execute(
        "UPDATE profiles SET enabled_order = NULL WHERE enabled_order IS NOT NULL",
        [],
    ))?;
    update_order(
        tx,
        ids,
        "UPDATE profiles SET enabled_order = ?1 WHERE id = ?2",
    )
}

fn delete_profile(tx: &Transaction<'_>, id: &ProfileId, number: i64) -> Result<bool, AppError> {
    let (previous, _) = config_revisions(tx)?;
    if db(tx.execute("DELETE FROM profiles WHERE id = ?1", [number]))? == 0 {
        return Err(missing_profile(id));
    }
    let applied = db(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM profile_applied_sources WHERE id = ?1)",
        [number],
        |row| row.get(0),
    ))?;
    if applied {
        db(tx.execute("DELETE FROM profile_applied_sources", []))?;
        db(tx.execute(
            "UPDATE profile_config_versions SET applied_revision = NULL, latest_apply = NULL,
                saved_revision = saved_revision + CAST(saved_revision = ?1 AS INTEGER) WHERE singleton = 1",
            [decimal_number(&previous.0).ok_or_else(storage_error)?],
        ))?;
    }
    Ok(applied)
}

fn reorder_profiles(tx: &Transaction<'_>, ids: &[ProfileId]) -> Result<(), AppError> {
    let count: usize = db(tx.query_row("SELECT count(*) FROM profiles", [], |row| row.get(0)))?;
    if count != ids.len() {
        return Err(conflict("order"));
    }
    update_order(tx, ids, "UPDATE profiles SET position = ?1 WHERE id = ?2")
}

fn update_order(tx: &Transaction<'_>, ids: &[ProfileId], sql: &str) -> Result<(), AppError> {
    let mut unique = HashSet::with_capacity(ids.len());
    let mut update = db(tx.prepare(sql))?;
    for (position, id) in ids.iter().enumerate() {
        let number = profile_number(id)?;
        if !unique.insert(number) {
            return Err(profile_error(invalid("ids"), id));
        }
        if db(update.execute(params![position, number]))? == 0 {
            return Err(missing_profile(id));
        }
    }
    Ok(())
}

pub(crate) fn insert_profile(
    tx: &Transaction<'_>,
    label: &str,
    kind: SourceKind,
    remote: Option<&RemoteSubscription>,
) -> Result<i64, AppError> {
    let label = unique_label(tx, label, None)?;
    insert_profile_row(tx, None, &label, kind, remote)
}

pub(crate) fn unsupported_authored_resource(
    document: &serde_json::Value,
    running: bool,
) -> Option<&'static str> {
    if document["interface-name"]
        .as_str()
        .is_some_and(|name| !name.is_empty())
    {
        return Some("interface-name");
    }
    if document["proxies"]
        .as_array()
        .is_some_and(|proxies| proxies.iter().any(|proxy| !proxy["plugin"].is_null()))
    {
        return Some("proxies.plugin");
    }
    if document["proxy-providers"]
        .as_object()
        .is_some_and(|providers| !providers.is_empty())
        || document["rule-providers"]
            .as_object()
            .is_some_and(|providers| {
                providers
                    .values()
                    .any(|provider| match provider["type"].as_str() {
                        Some("inline") => false,
                        Some("http") => !running,
                        _ => true,
                    })
            })
        || ["mmdb-path", "asn-path", "geosite-path"]
            .iter()
            .any(|path| !document["geodata"][*path].is_null())
    {
        return Some("resources");
    }
    None
}

pub(crate) fn insert_profile_row(
    tx: &Transaction<'_>,
    id: Option<i64>,
    label: &str,
    kind: SourceKind,
    remote: Option<&RemoteSubscription>,
) -> Result<i64, AppError> {
    let credential = remote
        .and_then(|remote| remote.age_credential.as_ref())
        .map(json_encode)
        .transpose()?;
    let url = remote.map(|remote| remote.url.as_str());
    let url_key = remote
        .map(RemoteSubscription::storage_key)
        .transpose()?
        .map(|key| match id {
            Some(id) => legacy_remote_key(&key, id),
            None => key,
        });
    let basic_credential = remote
        .and_then(|remote| remote.authentication.as_ref())
        .map(json_encode)
        .transpose()?;
    let auto_update = remote.is_some_and(|remote| remote.auto_update);
    let interval = remote.map_or(86_400, |remote| remote.interval.as_secs() as i64);
    db(tx.execute(
        "INSERT INTO profiles (id, label, kind, url, age_credential, auto_update, interval_seconds, url_key, basic_credential, position)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, (SELECT coalesce(max(position), -1) + 1 FROM profiles))",
        params![id, label, kind as i64, url, credential, auto_update, interval, url_key, basic_credential],
    ))?;
    Ok(tx.last_insert_rowid())
}

pub(crate) fn unique_label(
    connection: &Connection,
    base: &str,
    except: Option<i64>,
) -> Result<String, AppError> {
    let mut query = db(connection
        .prepare("SELECT EXISTS(SELECT 1 FROM profiles WHERE label = ?1 AND id IS NOT ?2)"))?;
    let mut label = base.to_owned();
    let mut suffix = 2;
    while db(query.query_row(params![label, except], |row| row.get::<_, bool>(0)))? {
        label = format!("{base} ({suffix})");
        suffix += 1;
    }
    Ok(label)
}

pub(crate) fn remote_id(connection: &Connection, key: &str) -> Result<Option<i64>, AppError> {
    let legacy_prefix = legacy_remote_prefix(key);
    let legacy_end = format!("{legacy_prefix}~");
    db(connection
        .query_row(
            "SELECT id FROM profiles
             WHERE url_key = ?1 OR (url_key >= ?2 AND url_key < ?3)
             ORDER BY url_key <> ?1, position, id LIMIT 1",
            params![key, legacy_prefix, legacy_end],
            |row| row.get(0),
        )
        .optional())
}

fn legacy_remote_prefix(key: &str) -> String {
    format!("legacy:{}:", hex::encode(Sha256::digest(key.as_bytes())))
}

fn legacy_remote_key(key: &str, id: i64) -> String {
    format!("{}{id}", legacy_remote_prefix(key))
}

pub(crate) fn put_cache(
    tx: &Transaction<'_>,
    id: i64,
    revision: i64,
    source: &ValidatedSource,
) -> Result<(), AppError> {
    let format = encode_format(source.format);
    let content = (source.credential.is_none()
        && !is_age(&source.original)
        && source.content.as_bytes() != source.original)
        .then_some(&source.content);
    let credential = source.credential.as_ref().map(json_encode).transpose()?;
    let proxy_password = source
        .proxy_password
        .as_ref()
        .map(json_encode)
        .transpose()?;
    db(tx.execute(
        "INSERT INTO profile_cache (profile_id, revision, format, original, content, hash, counts, resources, credential, proxy_password)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![id, revision, format, source.original, content, source.hash,
            json_encode(&source.counts)?, json_encode(&source.resources)?, credential, proxy_password],
    ))?;
    db(tx.execute(
        "DELETE FROM profile_cache WHERE profile_id = ?1 AND revision < ?2",
        params![id, revision - 1],
    ))?;
    Ok(())
}

pub(crate) fn metadata(
    connection: &Connection,
    number: i64,
) -> Result<Option<ProfileMetadata>, AppError> {
    Ok(read_metadata(connection, number)?.map(|(entry, _, _)| entry))
}

type MetadataRow = (ProfileMetadata, Option<i64>, Option<String>);

fn read_metadata(connection: &Connection, number: i64) -> Result<Option<MetadataRow>, AppError> {
    let sql = format!(
        "SELECT {DRAFT_FIELDS}, {PROFILE_FIELDS} {PROFILE_JOIN} {DRAFT_JOIN} WHERE p.id = ?1"
    );
    db(connection
        .query_row(&sql, [number], metadata_row)
        .optional())
}

fn metadata_row(row: &Row<'_>) -> rusqlite::Result<MetadataRow> {
    let kind = match row.get::<_, i64>(4)? {
        0 => SourceKind::Local,
        1 => SourceKind::Remote,
        2 => SourceKind::Custom,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    let enabled_order: Option<i64> = row.get(14)?;
    let usage: Option<String> = row.get(11)?;
    Ok((
        ProfileMetadata {
            summary: summary_row(row)?,
            kind,
            enabled: enabled_order.is_some(),
            primary: enabled_order.is_some() && enabled_order == row.get::<_, Option<i64>>(15)?,
            updating: false,
            auto_update: row.get(7)?,
            interval: Duration::from_secs(row.get(8)?),
            last_attempt: row.get(9)?,
            last_success: row.get(10)?,
            last_error: json_column(row, 12)?,
            cached_hash: row.get(5)?,
            cached_revision: row
                .get::<_, Option<i64>>(16)?
                .map(|revision| ProfileRevision(revision.to_string())),
            usage: usage.as_deref().and_then(SubscriptionUserinfo::parse),
            counts: json_column(row, 6)?.unwrap_or_default(),
        },
        enabled_order,
        row.get(13)?,
    ))
}

pub(crate) fn config_revisions(
    connection: &Connection,
) -> Result<(ProfileRevision, Option<ProfileRevision>), AppError> {
    db(connection.query_row(
        "SELECT saved_revision, applied_revision FROM profile_config_versions WHERE singleton = 1",
        [],
        |row| {
            Ok((
                ProfileRevision(row.get::<_, i64>(0)?.to_string()),
                row.get::<_, Option<i64>>(1)?
                    .map(|revision| ProfileRevision(revision.to_string())),
            ))
        },
    ))
}

struct InputRow {
    id: ProfileId,
    order: i64,
    cache: Option<CachedProfile>,
    draft: Option<ConfigSource>,
    draft_credential: Option<CredentialRef>,
    draft_rule_provider_file: Option<crate::rule_provider_file::RuleProviderFile>,
}

fn input_row(row: &Row<'_>) -> rusqlite::Result<InputRow> {
    let id = ProfileId(row.get::<_, i64>("id")?.to_string());
    let order = row.get("enabled_order")?;
    let cache = row
        .get::<_, Option<i64>>("revision")?
        .map(|_| cache_row(row))
        .transpose()?;
    Ok(InputRow {
        id,
        order,
        cache,
        draft: None,
        draft_credential: None,
        draft_rule_provider_file: None,
    })
}

fn input_with_draft(row: &Row<'_>) -> rusqlite::Result<InputRow> {
    let mut profile = input_row(row)?;
    if let Some(revision) = row.get::<_, Option<i64>>("draft_revision")? {
        profile.draft_credential = json_column(row, "draft_credential")?;
        profile.draft_rule_provider_file = json_column(row, "draft_rule_provider_file")?;
        profile.draft = Some(ConfigSource {
            id: profile.id.clone(),
            revision: ProfileRevision(revision.to_string()),
            format: decode_format(row.get("draft_format")?)?,
            content: row.get("draft_content")?,
        });
    }
    Ok(profile)
}

fn cache_row(row: &Row<'_>) -> rusqlite::Result<CachedProfile> {
    Ok(CachedProfile {
        revision: ProfileRevision(row.get::<_, i64>(0)?.to_string()),
        format: decode_format(row.get(1)?)?,
        original: row.get(2)?,
        content: row.get(3)?,
        hash: row.get(4)?,
        counts: json_column(row, 5)?.ok_or(rusqlite::Error::InvalidQuery)?,
        resources: json_column(row, 6)?.ok_or(rusqlite::Error::InvalidQuery)?,
        credential: json_column(row, 7)?,
        proxy_password: json_column(row, 8)?,
    })
}

pub(crate) fn encode_format(format: ConfigFormat) -> i64 {
    match format {
        ConfigFormat::Yaml => 0,
        ConfigFormat::ProxyList => 1,
    }
}

pub(crate) fn decode_format(format: i64) -> rusqlite::Result<ConfigFormat> {
    match format {
        0 => Ok(ConfigFormat::Yaml),
        1 => Ok(ConfigFormat::ProxyList),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

pub(crate) fn remote_row(row: &Row<'_>) -> rusqlite::Result<Option<RemoteSubscription>> {
    let Some(url) = row.get::<_, Option<String>>(0)? else {
        return Ok(None);
    };
    Ok(Some(RemoteSubscription {
        url,
        age_credential: json_column(row, 1)?,
        auto_update: row.get(2)?,
        interval: Duration::from_secs(row.get(3)?),
        authentication: json_column(row, 4)?,
    }))
}

pub(crate) fn all_rows<T>(
    connection: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, AppError> {
    let mut statement = db(connection.prepare(sql))?;
    let rows = db(statement.query_map(params, map))?;
    db(rows.collect())
}

pub(crate) fn json_column<T: DeserializeOwned>(
    row: &Row<'_>,
    index: impl rusqlite::RowIndex,
) -> rusqlite::Result<Option<T>> {
    row.get::<_, Option<String>>(index)?
        .map(|text| serde_json::from_str(&text).map_err(|_| rusqlite::Error::InvalidQuery))
        .transpose()
}

fn add_text_column(tx: &Transaction<'_>, table: &str, column: &str) -> Result<(), AppError> {
    if !column_exists(tx, table, column)? {
        db(tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} TEXT")))?;
    }
    Ok(())
}

pub(crate) fn column_exists(
    tx: &Transaction<'_>,
    table: &str,
    column: &str,
) -> Result<bool, AppError> {
    db(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
        params![table, column],
        |row| row.get(0),
    ))
}

fn upgrade_url_keys(tx: &Transaction<'_>) -> Result<(), AppError> {
    if column_exists(tx, "profiles", "url_key")? {
        return Ok(());
    }
    db(tx.execute_batch(
        "ALTER TABLE profiles RENAME COLUMN url TO url_key;
        ALTER TABLE profiles ADD COLUMN url TEXT;
        UPDATE profiles SET url = url_key;",
    ))?;
    let sources = all_rows(
        tx,
        "SELECT id, url FROM profiles WHERE url IS NOT NULL",
        [],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
    )?;
    for (id, url) in sources {
        if let Ok(key) = RemoteSubscription::new(url).storage_key() {
            db(tx.execute(
                "UPDATE profiles SET url_key = ?1 WHERE id = ?2",
                params![key, id],
            ))?;
        }
    }
    Ok(())
}

pub(crate) fn json_encode(value: &impl Serialize) -> Result<String, AppError> {
    serde_json::to_string(value).map_err(|_| storage_error())
}

pub(crate) fn db<T>(result: rusqlite::Result<T>) -> Result<T, AppError> {
    result.map_err(|_| storage_error())
}

pub(crate) fn storage_error() -> AppError {
    AppError {
        retryable: true,
        ..invalid("storage")
    }
}

pub(crate) fn conflict(field: &'static str) -> AppError {
    AppError {
        field: Some(field.into()),
        retryable: true,
        ..AppError::new(ErrorCode::VersionConflict)
    }
}

pub(crate) fn profile_error(mut error: AppError, id: &ProfileId) -> AppError {
    error.profile_id = Some(id.clone());
    error
}

pub(crate) fn missing_profile(id: &ProfileId) -> AppError {
    profile_error(invalid("id"), id)
}

pub(crate) fn profile_number(id: &ProfileId) -> Result<i64, AppError> {
    decimal_number(&id.0).ok_or_else(|| invalid("id"))
}

pub(crate) fn decimal_number(value: &str) -> Option<i64> {
    let number = value.parse::<i64>().ok()?;
    (number >= 0 && number.to_string() == value).then_some(number)
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
