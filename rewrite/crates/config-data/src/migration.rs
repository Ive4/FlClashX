mod custom;

use crate::{
    ProfileCodec, ProfileStore, RemoteSubscription, SourceAccessError, SourceKind,
    credentials::PendingCredential,
    profiles::{
        all_rows, conflict, db, insert_profile_row, json_encode, profile_error, put_cache,
        storage_error, unsupported_authored_resource,
    },
    requests::RequestBatch,
    sources::{MAX_PROFILE_BYTES, ProfileCounts, ValidatedSource, bounded_read, invalid, is_age},
    subscription_settings::{restore_legacy_settings, theme_from_name, valid_user_agent},
};
use flclash_contracts::{
    backup::{RestoreReceipt, RestoreRequest},
    config::{ConfigFormat, Theme},
    model::{AppError, ErrorCode, ProfileId, ProfileRevision, RequestId},
};
use rusqlite::{Connection, Transaction, limits::Limit, params};
use same_file::Handle;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{ErrorKind, Read, Seek},
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime},
};

use zeroize::Zeroizing;

const DATABASE: &str = "database.sqlite";
const WAL: &str = "database.sqlite-wal";
const JOURNAL: &str = "database.sqlite-journal";
const MAX_LEGACY_ROW_BYTES: i32 = 1024 * 1024;

/// A confirmed restore can use this exact snapshot of a selected directory or archive.
pub struct LegacyAgeMigration {
    schema: i64,
    profiles: Vec<LegacyProfile>,
    enabled_ids: Vec<ProfileId>,
    archive: Option<ArchivePreferences>,
    omitted_local_profiles: bool,
    omitted_scripts: bool,
}

struct ArchivePreferences {
    omissions: crate::LegacyArchiveOmissions,
    user_agent: Option<String>,
    invalid_user_agent: bool,
    presets: Vec<String>,
    invalid_presets: bool,
    check_certificate: Option<bool>,
    invalid_certificate: bool,
    theme: Option<Theme>,
    invalid_theme: bool,
}

impl ArchivePreferences {
    fn from_config(config: &BackupConfig, omissions: crate::LegacyArchiveOmissions) -> Self {
        use serde_json::Value;

        const BUILTINS: &[&str] = &["clash-verge/v2.4.2", "ClashforWindows/0.19.23"];
        let header = config.patch_clash_config.get("global-ua");
        let selected = header.and_then(Value::as_str).map(str::trim);
        let user_agent = selected
            .filter(|value| valid_user_agent(value))
            .map(str::to_owned);
        let invalid_user_agent = header.is_some_and(|value| !value.is_null())
            && selected != Some("")
            && user_agent.is_none();
        let mut presets = Vec::new();
        let mut invalid_presets = false;
        let mut add_preset = |entry: &Value| match entry.as_str().map(str::trim) {
            Some(value) if BUILTINS.contains(&value) => {}
            Some(value) if valid_user_agent(value) => presets.push(value.to_owned()),
            _ => invalid_presets = true,
        };
        match config.app_setting_props.get("userAgents") {
            Some(Value::Array(entries)) => entries.iter().for_each(add_preset),
            Some(Value::Null) => {}
            Some(_) => invalid_presets = true,
            None => {
                if let Some(entry) = config.app_setting_props.get("customUserAgent")
                    && !entry.is_null()
                    && entry.as_str().map(str::trim) != Some("")
                {
                    add_preset(entry);
                }
            }
        }
        let certificate = config.app_setting_props.get("checkCertificate");
        let mode = config.theme_props.get("themeMode");
        let theme = mode.and_then(Value::as_str).and_then(theme_from_name);
        Self {
            check_certificate: certificate.and_then(Value::as_bool),
            invalid_certificate: certificate.is_some_and(|value| !value.is_boolean()),
            theme,
            invalid_theme: (mode.is_some_and(|mode| !mode.is_null()) && theme.is_none())
                || (!config.theme_props.is_null() && !config.theme_props.is_object()),
            omissions,
            user_agent,
            invalid_user_agent,
            presets,
            invalid_presets,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupConfig {
    version: u64,
    #[serde(default)]
    patch_clash_config: serde_json::Value,
    #[serde(default)]
    app_setting_props: serde_json::Value,
    #[serde(default)]
    theme_props: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyAgePreview {
    pub source_schema: i64,
    pub profiles: Vec<LegacyAgeProfile>,
    pub enabled_ids: Vec<ProfileId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyAgeProfile {
    pub id: ProfileId,
    pub label: String,
    pub has_cache: bool,
    pub needs_age_identity: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyAgeReceipt {
    pub source_schema: i64,
    pub migrated_ids: Vec<ProfileId>,
    pub reauthorization: Vec<ProfileId>,
}

struct LegacyProfile {
    id: i64,
    label: String,
    kind: SourceKind,
    url: Zeroizing<String>,
    identity: Option<Zeroizing<String>>,
    last_success: Option<i64>,
    auto_update: bool,
    interval_ms: u64,
    usage: Option<String>,
    cache: Option<Vec<u8>>,
    needs_age_identity: bool,
    script: Option<Arc<str>>,
}

impl LegacyProfile {
    fn profile_id(&self) -> ProfileId {
        ProfileId(self.id.to_string())
    }

    fn can_restore_local(&self, codec: ProfileCodec) -> bool {
        if self.identity.is_some() {
            return false;
        }
        self.cache
            .as_deref()
            .filter(|bytes| !is_age(bytes))
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(|text| codec.parse_yaml(text).ok())
            .is_some_and(|document| {
                ProfileCounts::from_document(&document, false).is_ok()
                    && unsupported_authored_resource(&document, false).is_none()
            })
    }
}

impl LegacyAgeMigration {
    /// Read a stopped, checkpointed legacy installation or an extracted backup.
    /// Read enabled IDs from config.json or the Windows shared_preferences.json export.
    /// Retain this snapshot through confirmation so apply uses the same data as preview.
    pub fn stage(directory: &Path, codec: ProfileCodec) -> Result<Self, AppError> {
        if directory.as_os_str().is_empty() {
            return Err(invalid("legacyDirectory"));
        }
        let root = fs::canonicalize(directory).map_err(|_| invalid("legacyDirectory"))?;
        let file = legacy_file(&root, DATABASE)?.ok_or_else(|| invalid("legacyDatabase"))?;
        Self::stage_selected(&root, file, codec)
    }

    pub fn stage_selected(
        directory: &Path,
        file: File,
        codec: ProfileCodec,
    ) -> Result<Self, AppError> {
        Self::stage_profiles(directory, file, codec, None)
    }

    pub fn stage_archive(
        archive: &crate::LegacyArchive,
        codec: ProfileCodec,
    ) -> Result<Self, AppError> {
        let directory =
            fs::canonicalize(archive.directory()).map_err(|_| invalid("legacyDirectory"))?;
        let preferences = Self::archive_preferences(archive, &directory)?;
        let file = legacy_file(&directory, DATABASE)?.ok_or_else(|| invalid("legacyDatabase"))?;
        let mut staged = Self::stage_profiles(&directory, file, codec, Some(archive))?;
        staged.archive = Some(preferences);
        Ok(staged)
    }

    pub fn stage_archive_settings(archive: &crate::LegacyArchive) -> Result<Self, AppError> {
        let directory =
            fs::canonicalize(archive.directory()).map_err(|_| invalid("legacyDirectory"))?;
        Ok(Self {
            schema: 0,
            profiles: Vec::new(),
            enabled_ids: Vec::new(),
            archive: Some(Self::archive_preferences(archive, &directory)?),
            omitted_local_profiles: false,
            omitted_scripts: false,
        })
    }

    fn archive_preferences(
        archive: &crate::LegacyArchive,
        directory: &Path,
    ) -> Result<ArchivePreferences, AppError> {
        let settings =
            legacy_file(directory, "config.json")?.ok_or_else(|| invalid("legacyArchive"))?;
        let config: BackupConfig = serde_json::from_reader(std::io::BufReader::new(settings))
            .map_err(|_| invalid("legacyArchive"))?;
        if config.version != 1 {
            return Err(invalid("legacyBackupVersion"));
        }
        Ok(ArchivePreferences::from_config(&config, archive.omitted()))
    }

    fn stage_profiles(
        directory: &Path,
        mut file: File,
        codec: ProfileCodec,
        archive: Option<&crate::LegacyArchive>,
    ) -> Result<Self, AppError> {
        let from_archive = archive.is_some();
        let root = fs::canonicalize(directory).map_err(|_| invalid("legacyDirectory"))?;
        require_checkpoint(&root)?;
        file.rewind().map_err(|_| storage_error())?;
        let mut bytes = Zeroizing::new(bounded_read(
            file,
            SourceAccessError::Invalid,
            "legacySize",
        )?);
        if bytes.len() < 100 || !bytes.starts_with(b"SQLite format 3\0") {
            return Err(invalid("legacyDatabase"));
        }
        let database = Some((bytes.len(), Sha256::digest(bytes.as_slice()).into()));
        // A checkpointed WAL database has the same pages, but the in-memory pager needs rollback headers.
        if bytes[18..20] == [2, 2] {
            bytes[18..20].copy_from_slice(&[1, 1]);
        }
        let mut source_db = db(Connection::open_in_memory())?;
        db(source_db.deserialize_read_exact(
            rusqlite::MAIN_DB,
            bytes.as_slice(),
            bytes.len(),
            true,
        ))?;
        drop(bytes);
        db(source_db.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_LEGACY_ROW_BYTES))?;
        db(source_db.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA temp_store = MEMORY;"))?;
        let tx = db(source_db.transaction())?;
        let schema: i64 = db(tx.query_row("PRAGMA user_version", [], |row| row.get(0)))?;
        let tables = all_rows(&tx, "PRAGMA main.table_list('profiles')", [], |row| {
            Ok(row.get::<_, String>(0)? == "main"
                && row.get::<_, String>(1)? == "profiles"
                && row.get::<_, String>(2)? == "table")
        })?;
        if !(if from_archive { 22..=26 } else { 23..=26 }).contains(&schema) || tables != [true] {
            return Err(invalid("legacySchema"));
        }
        let columns = all_rows(&tx, "PRAGMA main.table_xinfo('profiles')", [], |row| {
            Ok((row.get::<_, String>(1)?, row.get::<_, i64>(6)?))
        })?;
        if columns.iter().any(|(_, hidden)| *hidden != 0) {
            return Err(invalid("legacySchema"));
        }
        let (custom_count, mut omitted_local_profiles): (usize, bool) = if from_archive {
            db(tx.query_row(
                "SELECT count(*) FILTER (WHERE type='custom'),
                count(*) FILTER (WHERE type NOT IN ('file','url','custom')) > 0 FROM profiles",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ))?
        } else {
            (0, false)
        };
        let mut custom_yaml = if custom_count > 0 && schema == 23 {
            custom::rule_profiles(&tx)?
        } else {
            HashMap::new()
        };
        omitted_local_profiles |= custom_yaml.len() < custom_count;
        let profiles = all_rows(
            &tx,
            "SELECT id, label, url, age_secret_key, last_update_date, auto_update,
                    auto_update_duration_millis, subscription_info, type
             FROM profiles WHERE type = 'url' OR (?1 AND type IN ('file','custom'))
             ORDER BY \"order\" IS NULL, \"order\", id",
            [from_archive],
            |row| {
                let id = row.get(0)?;
                let kind = match row.get::<_, String>(8)?.as_str() {
                    "file" => SourceKind::Local,
                    "custom" if custom_yaml.contains_key(&id) => SourceKind::Custom,
                    "custom" => return Ok(None),
                    _ => SourceKind::Remote,
                };
                Ok(Some(LegacyProfile {
                    id,
                    label: row.get(1)?,
                    kind,
                    url: Zeroizing::new(row.get(2)?),
                    identity: row
                        .get::<_, Option<String>>(3)?
                        .map(Zeroizing::new)
                        .filter(|key| !key.trim().is_empty()),
                    last_success: row.get(4)?,
                    auto_update: row.get(5)?,
                    interval_ms: row.get(6)?,
                    usage: row.get(7)?,
                    cache: None,
                    needs_age_identity: false,
                    script: None,
                }))
            },
        )?;
        let script_links = if from_archive && columns.iter().any(|(name, _)| name == "script_id") {
            archive_script_links(&tx)?
        } else {
            HashMap::new()
        };
        db(tx.commit())?;
        drop(source_db);

        let mut files = LegacyFiles {
            root: &root,
            observed: Vec::new(),
        };
        let mut selected = Vec::new();
        let mut total_bytes = 0usize;
        let mut restored_scripts = HashSet::new();
        for mut profile in profiles.into_iter().flatten() {
            let path = format!("profiles/{}.yaml", profile.id);
            let mut cache = files.open(path)?;
            if !from_archive
                && profile.identity.is_none()
                && !cache
                    .as_mut()
                    .map(encrypted_header)
                    .transpose()?
                    .unwrap_or(false)
            {
                continue;
            }
            let id = profile.profile_id();
            if profile.id < 0 {
                return Err(profile_error(invalid("id"), &id));
            }
            if profile.kind == SourceKind::Custom {
                let Some(bytes) = custom_yaml.remove(&profile.id).filter(|_| cache.is_none())
                else {
                    omitted_local_profiles = true;
                    continue;
                };
                total_bytes += bytes.len();
                if total_bytes > MAX_PROFILE_BYTES {
                    return Err(invalid("legacySize"));
                }
                profile.cache = Some(bytes);
            } else if let Some(mut file) = cache {
                file.rewind().map_err(|_| storage_error())?;
                let bytes = bounded_read(&mut file, SourceAccessError::Invalid, "legacyCache")?;
                total_bytes += bytes.len();
                if total_bytes > MAX_PROFILE_BYTES {
                    return Err(invalid("legacySize"));
                }
                profile.needs_age_identity = profile.kind == SourceKind::Remote
                    && is_age(&bytes)
                    && profile
                        .identity
                        .as_ref()
                        .is_none_or(|key| codec.decrypt_age(&bytes, key).is_err());
                profile.cache = Some(bytes);
            }
            if profile.kind != SourceKind::Remote && !profile.can_restore_local(codec) {
                omitted_local_profiles = true;
                continue;
            }
            if let Some(Some(script_id)) = script_links.get(&profile.id)
                && let Some(script) = archive.and_then(|source| source.scripts.get(script_id))
            {
                total_bytes += script.len();
                if total_bytes > MAX_PROFILE_BYTES {
                    return Err(invalid("legacySize"));
                }
                profile.script = Some(Arc::clone(script));
                restored_scripts.insert(*script_id);
            }
            selected.push(profile);
        }
        let remotes: HashSet<_> = selected
            .iter()
            .filter(|profile| profile.kind == SourceKind::Remote)
            .map(|profile| profile.id)
            .collect();
        let enabled_ids = read_enabled(&mut files)?
            .into_iter()
            .filter(|id| remotes.contains(id))
            .map(|id| ProfileId(id.to_string()))
            .collect();
        let omitted_scripts = archive
            .is_some_and(|source| source.scripts.len() > restored_scripts.len())
            || selected
                .iter()
                .any(|p| script_links.contains_key(&p.id) && p.script.is_none());
        files.verify()?;
        if legacy_file_hash(&root, DATABASE)? != database {
            return Err(conflict("legacySnapshot"));
        }
        require_checkpoint(&root)?;
        Ok(Self {
            schema,
            profiles: selected,
            enabled_ids,
            archive: None,
            omitted_local_profiles,
            omitted_scripts,
        })
    }

    pub fn validate_archive_settings(&self) -> Result<(), AppError> {
        self.archive
            .as_ref()
            .map(|_| ())
            .ok_or_else(|| unsupported_legacy("legacySettingsArchive"))
    }

    pub fn archive_disables_subscription_tls_check(&self) -> bool {
        self.archive
            .as_ref()
            .is_some_and(|a| a.check_certificate == Some(false))
    }

    pub fn archive_theme_preview(&self, current_theme: Option<Theme>) -> Option<AppError> {
        self.archive.as_ref()?.theme?;
        Some(unsupported_legacy(if current_theme.is_some() {
            "legacyThemeExisting"
        } else {
            "legacyThemeAvailable"
        }))
    }

    pub fn archive_issues(&self, restore_settings: bool) -> Vec<AppError> {
        let Some(archive) = &self.archive else {
            return Vec::new();
        };
        let omitted = archive.omissions;
        [
            (
                "legacyCertificateInvalid",
                restore_settings && archive.invalid_certificate,
            ),
            ("legacyScripts", omitted.scripts || self.omitted_scripts),
            ("legacyProviders", omitted.providers),
            ("legacySecureFiles", omitted.secure),
            ("legacyOtherFiles", omitted.other),
            ("legacyLocalProfiles", self.omitted_local_profiles),
            (
                "legacyUserAgentInvalid",
                restore_settings && archive.invalid_user_agent,
            ),
            (
                "legacyUserAgentMissing",
                restore_settings && !archive.invalid_user_agent && archive.user_agent.is_none(),
            ),
            (
                "legacyUserAgentPresetsInvalid",
                restore_settings && archive.invalid_presets,
            ),
            (
                "legacyThemeInvalid",
                restore_settings && archive.invalid_theme,
            ),
        ]
        .into_iter()
        .filter(|(_, present)| *present)
        .map(|(field, _)| unsupported_legacy(field))
        .collect()
    }

    pub fn preview(&self) -> LegacyAgePreview {
        LegacyAgePreview {
            source_schema: self.schema,
            profiles: self
                .profiles
                .iter()
                .map(|profile| LegacyAgeProfile {
                    id: profile.profile_id(),
                    label: profile.label.clone(),
                    has_cache: profile.cache.is_some(),
                    needs_age_identity: profile.needs_age_identity,
                })
                .collect(),
            enabled_ids: self.enabled_ids.clone(),
        }
    }
}

impl ProfileStore {
    /// Commit a confirmed snapshot and its receipt to the private profile store in one transaction.
    /// Pass the same request ID to replay a committed receipt. A different request
    /// whose profiles collide with existing IDs or labels fails.
    pub fn migrate_legacy_age_profiles(
        &self,
        request_id: RequestId,
        legacy: &LegacyAgeMigration,
    ) -> Result<LegacyAgeReceipt, AppError> {
        let rows: Vec<_> = legacy
            .profiles
            .iter()
            .map(|profile| {
                (
                    profile.id,
                    &profile.label,
                    profile.url.as_str(),
                    profile.identity.as_ref().map(|identity| identity.as_str()),
                    profile.last_success,
                    profile.auto_update,
                    profile.interval_ms,
                    &profile.usage,
                    profile
                        .cache
                        .as_deref()
                        .map(|bytes| hex::encode(Sha256::digest(bytes))),
                )
            })
            .collect();
        let payload = (
            "migrateLegacyAge/v1",
            legacy.schema,
            rows,
            &legacy.enabled_ids,
        );
        let scripts: Vec<_> = legacy
            .profiles
            .iter()
            .filter_map(|p| {
                p.script
                    .as_ref()
                    .map(|script| (p.id, hex::encode(Sha256::digest(script.as_bytes()))))
            })
            .collect();
        let custom: Vec<_> = legacy
            .profiles
            .iter()
            .filter(|p| p.kind == SourceKind::Custom)
            .map(|p| p.id)
            .collect();
        if !custom.is_empty() {
            return self.commit_legacy(
                request_id,
                &(payload, scripts, custom),
                legacy,
                None,
                true,
                |_, r| Ok(r),
            );
        }
        if !scripts.is_empty() {
            return self.commit_legacy(
                request_id,
                &(payload, scripts),
                legacy,
                None,
                true,
                |_, r| Ok(r),
            );
        }
        self.commit_legacy(request_id, &payload, legacy, None, true, |_, receipt| {
            Ok(receipt)
        })
    }

    pub fn legacy_restore_receipt(
        &self,
        id: &RequestId,
        request: &RestoreRequest,
    ) -> Result<Option<RestoreReceipt>, AppError> {
        RequestBatch::replay(self, id, &("restoreLegacyAge/v1", request))
    }

    pub fn restore_legacy_age_profiles(
        &self,
        id: RequestId,
        request: &RestoreRequest,
        legacy: &LegacyAgeMigration,
        expected_profiles: Option<&ProfileRevision>,
        expected_settings: Option<&ProfileRevision>,
    ) -> Result<RestoreReceipt, AppError> {
        if request.allow_unverified_subscription_tls
            && (!request.scope.settings || !legacy.archive_disables_subscription_tls_check())
        {
            return Err(invalid("subscriptionCertificateConsent"));
        }
        let expected_profiles = if request.scope.profiles {
            Some(expected_profiles.ok_or_else(|| conflict("previewId"))?)
        } else {
            None
        };
        let settings = if request.scope.settings {
            let archive = legacy
                .archive
                .as_ref()
                .ok_or_else(|| unsupported_legacy("legacySettingsArchive"))?;
            Some((
                expected_settings.ok_or_else(|| conflict("previewId"))?,
                archive,
            ))
        } else {
            None
        };
        self.commit_legacy(
            id,
            &("restoreLegacyAge/v1", request),
            legacy,
            expected_profiles,
            request.scope.profiles,
            |tx, receipt| {
                let mut issues = legacy.archive_issues(request.scope.settings);
                if let Some((expected, archive)) = settings {
                    let restored = restore_legacy_settings(
                        tx,
                        expected,
                        archive.user_agent.as_deref(),
                        &archive.presets,
                        archive.check_certificate,
                        request.allow_unverified_subscription_tls,
                        archive.theme,
                    )?;
                    if restored.kept_user_agent {
                        issues.push(unsupported_legacy("legacyUserAgentExisting"));
                    }
                    if let Some(field) = restored.certificate_notice {
                        issues.push(unsupported_legacy(field));
                    }
                    if let Some(field) = restored.theme_notice {
                        issues.push(unsupported_legacy(field));
                    }
                }
                issues.extend(receipt.reauthorization.iter().map(age_issue));
                Ok(RestoreReceipt {
                    preview_id: request.preview_id.clone(),
                    saved_revision: crate::profiles::config_revisions(tx)?.0,
                    restored_profile_ids: receipt.migrated_ids,
                    issues,
                })
            },
        )
    }

    fn commit_legacy<T: Serialize + serde::de::DeserializeOwned>(
        &self,
        request_id: RequestId,
        payload: &impl Serialize,
        legacy: &LegacyAgeMigration,
        expected: Option<&ProfileRevision>,
        restore_profiles: bool,
        finish: impl FnOnce(&Transaction<'_>, LegacyAgeReceipt) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let (receipt, pending) = RequestBatch::bind_with(
            self,
            request_id,
            payload,
            |tx, request| {
                if let Some(receipt) = request.result(tx, 0)? {
                    return Ok((receipt, Vec::new()));
                }
                if let Some(expected) = expected
                    && crate::profiles::config_revisions(tx)?.0 != *expected
                {
                    return Err(conflict("previewId"));
                }
                let mut receipt = LegacyAgeReceipt {
                    source_schema: legacy.schema,
                    migrated_ids: Vec::new(),
                    reauthorization: Vec::new(),
                };
                let mut pending = Vec::new();
                for profile in legacy.profiles.iter().filter(|_| restore_profiles) {
                    let id = profile.profile_id();
                    let for_profile = |error| profile_error(error, &id);
                    let collision: bool = db(tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM profiles WHERE id = ?1 OR label = ?2)",
                        params![profile.id, profile.label],
                        |row| row.get(0),
                    ))?;
                    if collision {
                        return Err(for_profile(conflict("legacyProfiles")));
                    }
                    if profile.kind != SourceKind::Remote {
                        let bytes = profile
                            .cache
                            .clone()
                            .ok_or_else(|| for_profile(invalid("legacyCache")))?;
                        let cache = self
                            .validate_source(
                                bytes,
                                None,
                                Some(ConfigFormat::Yaml),
                                false,
                                Vec::new(),
                            )
                            .map_err(for_profile)?;
                        insert_profile_row(
                            tx,
                            Some(profile.id),
                            &profile.label,
                            profile.kind,
                            None,
                        )
                        .map_err(for_profile)?;
                        put_cache(tx, profile.id, 1, &cache).map_err(for_profile)?;
                        if profile.kind == SourceKind::Custom {
                            db(tx.execute(
                                "UPDATE profiles SET last_success=?1, interval_seconds=?2 WHERE id=?3",
                                params![profile.last_success, profile.interval_ms / 1000, profile.id],
                            ))?;
                        }
                        restore_profile_script(tx, profile)?;
                        receipt.migrated_ids.push(id);
                        continue;
                    }
                    let mut remote = RemoteSubscription::new(profile.url.to_string());
                    remote.auto_update = profile.auto_update;
                    remote.interval = Duration::from_millis(profile.interval_ms);
                    let (mut remote, basic) = self.protect_remote(remote).map_err(for_profile)?;
                    pending.extend(basic);
                    if let Some(identity) = profile
                        .identity
                        .as_ref()
                        .filter(|_| !profile.needs_age_identity)
                    {
                        let entry = PendingCredential::store(&*self.io, identity, "ageCredential")
                            .map_err(for_profile)?;
                        remote.age_credential = Some(entry.reference().clone());
                        pending.push(entry);
                    }
                    insert_profile_row(
                        tx,
                        Some(profile.id),
                        &profile.label,
                        SourceKind::Remote,
                        Some(&remote),
                    )
                    .map_err(for_profile)?;
                    let recovery = if profile.needs_age_identity {
                        receipt.reauthorization.push(id.clone());
                        Some(age_issue(&id))
                    } else {
                        None
                    };
                    let usage = profile.usage.as_deref().and_then(legacy_usage);
                    db(tx.execute(
                    "UPDATE profiles SET last_success = ?1, usage = ?2, last_error = ?3 WHERE id = ?4",
                    params![profile.last_success, usage, recovery.as_ref().map(json_encode).transpose()?, profile.id],
                ))?;
                    if let Some(bytes) = &profile.cache {
                        let cache = if recovery.is_some() {
                            ValidatedSource::age_requiring_identity(bytes.clone())
                        } else {
                            self.validate_source(
                                bytes.clone(),
                                remote.age_credential.as_ref(),
                                None,
                                false,
                                Vec::new(),
                            )
                            .map_err(for_profile)?
                        };
                        put_cache(tx, profile.id, 1, &cache).map_err(for_profile)?;
                    }
                    restore_profile_script(tx, profile)?;
                    receipt.migrated_ids.push(id);
                }
                let next_order: i64 = db(tx.query_row(
                    "SELECT coalesce(max(enabled_order), -1) + 1 FROM profiles",
                    [],
                    |row| row.get(0),
                ))?;
                let mut enable =
                    db(tx.prepare("UPDATE profiles SET enabled_order = ?1 WHERE id = ?2"))?;
                for (i, id) in legacy
                    .enabled_ids
                    .iter()
                    .filter(|_| restore_profiles)
                    .enumerate()
                {
                    db(enable.execute(params![next_order + i as i64, id.0]))?;
                }
                let receipt = finish(tx, receipt)?;
                request.save(tx, 0, &receipt)?;
                Ok((receipt, pending))
            },
        )?;
        for entry in pending {
            entry.retain();
        }
        Ok(receipt)
    }
}

fn archive_script_links(tx: &Transaction<'_>) -> Result<HashMap<i64, Option<i64>>, AppError> {
    let links = all_rows(
        tx,
        "SELECT id, script_id FROM profiles WHERE script_id IS NOT NULL",
        [],
        |row| Ok((row.get(0)?, row.get::<_, i64>(1)?)),
    )?;
    if links.is_empty() {
        return Ok(HashMap::new());
    }
    let tables = all_rows(tx, "PRAGMA main.table_list('scripts')", [], |row| {
        Ok(row.get::<_, String>(0)? == "main" && row.get::<_, String>(2)? == "table")
    })?;
    let mut records = HashSet::new();
    if tables == [true] {
        let columns = all_rows(tx, "PRAGMA main.table_xinfo('scripts')", [], |row| {
            Ok((row.get::<_, String>(1)?, row.get::<_, i64>(6)?))
        })?;
        if columns.iter().all(|(_, hidden)| *hidden == 0)
            && columns.iter().any(|(name, _)| name == "id")
        {
            records.extend(all_rows(tx, "SELECT id FROM scripts", [], |row| {
                row.get::<_, i64>(0)
            })?);
        }
    }
    Ok(links
        .into_iter()
        .map(|(id, script)| (id, records.contains(&script).then_some(script)))
        .collect())
}

fn restore_profile_script(tx: &Transaction<'_>, profile: &LegacyProfile) -> Result<(), AppError> {
    if let Some(script) = &profile.script {
        db(tx.execute(
            "INSERT INTO profile_scripts (profile_id, revision, content) VALUES (?1, 1, ?2)",
            params![profile.id, script.as_ref()],
        ))?;
    }
    Ok(())
}

fn unsupported_legacy(field: &str) -> AppError {
    AppError {
        field: Some(field.into()),
        ..AppError::new(ErrorCode::UnsupportedConfig)
    }
}

fn age_issue(id: &ProfileId) -> AppError {
    profile_error(
        SourceAccessError::PermissionDenied.app_error("ageCredential"),
        id,
    )
}

fn legacy_file(root: &Path, name: &str) -> Result<Option<File>, AppError> {
    let path = root.join(name);
    let resolved = match fs::canonicalize(&path) {
        Ok(resolved) if resolved == path && resolved.is_file() => resolved,
        Ok(_) => return Err(invalid("legacyPath")),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if fs::symlink_metadata(&path).is_ok() {
                return Err(invalid("legacyPath"));
            }
            return Ok(None);
        }
        Err(_) => return Err(storage_error()),
    };
    let before = Handle::from_path(&resolved).map_err(|_| conflict("legacySnapshot"))?;
    let file = File::open(&resolved).map_err(|_| storage_error())?;
    if file_handle(&file)? != before
        || fs::canonicalize(&path).ok().as_ref() != Some(&path)
        || Handle::from_path(&path).ok().as_ref() != Some(&before)
    {
        return Err(conflict("legacySnapshot"));
    }
    Ok(Some(file))
}

fn file_handle(file: &File) -> Result<Handle, AppError> {
    file.try_clone()
        .and_then(Handle::from_file)
        .map_err(|_| storage_error())
}

type FileStamp = (u64, SystemTime);

#[cfg(unix)]
type ObservedFile = ((u64, u64), FileStamp);
#[cfg(not(unix))]
type ObservedFile = (Handle, FileStamp);

struct LegacyFiles<'a> {
    root: &'a Path,
    observed: Vec<(String, Option<ObservedFile>)>,
}

impl LegacyFiles<'_> {
    fn open(&mut self, name: impl Into<String>) -> Result<Option<File>, AppError> {
        let name = name.into();
        let file = legacy_file(self.root, &name)?;
        let stamp = file.as_ref().map(observed_file).transpose()?;
        self.observed.push((name, stamp));
        Ok(file)
    }

    fn verify(self) -> Result<(), AppError> {
        for (name, stamp) in self.observed {
            if legacy_file(self.root, &name)?
                .as_ref()
                .map(observed_file)
                .transpose()?
                != stamp
            {
                return Err(conflict("legacySnapshot"));
            }
        }
        Ok(())
    }
}

fn observed_file(file: &File) -> Result<ObservedFile, AppError> {
    #[cfg(unix)]
    {
        unix_observed_file(file).map_err(|_| storage_error())
    }
    #[cfg(not(unix))]
    {
        Ok((file_handle(file)?, file_stamp(file)?))
    }
}

#[cfg(unix)]
fn unix_observed_file(file: &File) -> std::io::Result<ObservedFile> {
    use std::os::unix::fs::MetadataExt;

    let metadata = file.metadata()?;
    Ok((
        (metadata.dev(), metadata.ino()),
        (metadata.len(), metadata.modified()?),
    ))
}

fn file_stamp(file: &File) -> Result<FileStamp, AppError> {
    let metadata = file.metadata().map_err(|_| storage_error())?;
    Ok((
        metadata.len(),
        metadata.modified().map_err(|_| storage_error())?,
    ))
}

fn require_checkpoint(root: &Path) -> Result<(), AppError> {
    // The bundled SQLite pager skips the WAL of a database opened as immutable.
    let wal = legacy_file(root, WAL)?
        .as_ref()
        .map(file_stamp)
        .transpose()?;
    if wal.is_some_and(|(bytes, _)| bytes != 0) || legacy_file(root, JOURNAL)?.is_some() {
        return Err(conflict("legacySnapshot"));
    }
    Ok(())
}

fn legacy_file_hash(root: &Path, name: &str) -> Result<Option<(usize, [u8; 32])>, AppError> {
    let Some(mut file) = legacy_file(root, name)? else {
        return Ok(None);
    };
    let before = file_stamp(&file)?;
    if before.0 > MAX_PROFILE_BYTES as u64 {
        return Err(invalid("legacySize"));
    }
    let mut bytes = Zeroizing::new([0u8; 64 * 1024]);
    let mut hash = Sha256::new();
    let mut total = 0;
    loop {
        let n = file.read(&mut *bytes).map_err(|_| storage_error())?;
        if n == 0 {
            break;
        }
        total += n;
        if total > MAX_PROFILE_BYTES {
            return Err(invalid("legacySize"));
        }
        let read = &bytes[..n];
        hash.update(read);
    }
    if file_stamp(&file)? != before {
        return Err(conflict("legacySnapshot"));
    }
    Ok(Some((total, hash.finalize().into())))
}

fn encrypted_header(file: &mut File) -> Result<bool, AppError> {
    let mut header = Vec::with_capacity(crate::sources::AGE_ARMOR_HEADER.len());
    file.take(header.capacity() as u64)
        .read_to_end(&mut header)
        .map_err(|_| storage_error())?;
    Ok(is_age(&header))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacySettings {
    current_profile_id: Option<i64>,
    profile_routing: Option<LegacyRouting>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyRouting {
    enabled_profile_ids: Option<Vec<i64>>,
}

fn read_enabled(files: &mut LegacyFiles<'_>) -> Result<Vec<i64>, AppError> {
    let config = if let Some(file) = files.open("config.json")? {
        bounded_read(file, SourceAccessError::Invalid, "legacySettings")?
    } else if let Some(file) = files.open("shared_preferences.json")? {
        let prefs = Zeroizing::new(bounded_read(
            file,
            SourceAccessError::Invalid,
            "legacySettings",
        )?);
        let prefs: serde_json::Value =
            serde_json::from_slice(&prefs).map_err(|_| invalid("legacySettings"))?;
        let Some(config) = prefs.get("flutter.config").or_else(|| prefs.get("config")) else {
            return Ok(Vec::new());
        };
        config
            .as_str()
            .ok_or_else(|| invalid("legacySettings"))?
            .as_bytes()
            .to_vec()
    } else {
        return Ok(Vec::new());
    };
    let config = Zeroizing::new(config);
    let config: LegacySettings =
        serde_json::from_slice(&config).map_err(|_| invalid("legacySettings"))?;
    let mut ids = config
        .profile_routing
        .and_then(|routing| routing.enabled_profile_ids)
        .unwrap_or_else(|| config.current_profile_id.into_iter().collect());
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(*id));
    Ok(ids)
}

fn legacy_usage(text: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Usage {
        upload: Option<u64>,
        download: Option<u64>,
        total: Option<u64>,
        expire: Option<u64>,
    }
    let usage: Usage = serde_json::from_str(text).ok()?;
    Some(
        crate::SubscriptionUserinfo {
            upload: usage.upload.unwrap_or_default(),
            download: usage.download.unwrap_or_default(),
            total: usage.total.unwrap_or_default(),
            expire: usage.expire.unwrap_or_default(),
        }
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_a_cache_file_invalidates_the_snapshot_even_with_the_same_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("config.json");
        fs::write(&path, b"{}").unwrap();
        let mut files = LegacyFiles {
            root: &root,
            observed: Vec::new(),
        };
        let original = files.open("config.json").unwrap().unwrap();
        let modified = original.metadata().unwrap().modified().unwrap();
        fs::rename(&path, root.join("previous.json")).unwrap();
        fs::write(&path, b"{}").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert_eq!(
            files.verify().unwrap_err().field.as_deref(),
            Some("legacySnapshot")
        );
    }
}
