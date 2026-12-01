use crate::{
    ProfileStore, RemoteSubscription, SourceAccessError, SourceKind,
    credentials::PendingCredential,
    profiles::{
        all_rows, conflict, db, insert_profile_row, json_encode, profile_error, put_cache,
        storage_error,
    },
    requests::RequestBatch,
    sources::{MAX_PROFILE_BYTES, ValidatedSource, bounded_read, invalid, is_age},
};
use flclash_contracts::model::{AppError, ProfileId, RequestId};
use rusqlite::{Connection, OpenFlags, limits::Limit, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{ErrorKind, Read, Seek, Write},
    path::Path,
    time::{Duration, SystemTime},
};
use zeroize::Zeroizing;

const DATABASE: &str = "database.sqlite";
const WAL: &str = "database.sqlite-wal";
const JOURNAL: &str = "database.sqlite-journal";
const MAX_LEGACY_ROW_BYTES: i32 = 1024 * 1024;

/// An in-memory snapshot of age-backed subscriptions from a user-selected legacy directory.
pub struct LegacyAgeMigration {
    schema: i64,
    profiles: Vec<LegacyProfile>,
    enabled_ids: Vec<ProfileId>,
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
    url: Zeroizing<String>,
    identity: Option<Zeroizing<String>>,
    last_success: Option<i64>,
    auto_update: bool,
    interval_ms: u64,
    usage: Option<String>,
    cache: Option<Vec<u8>>,
}

impl LegacyProfile {
    fn profile_id(&self) -> ProfileId {
        ProfileId(self.id.to_string())
    }

    fn needs_age_identity(&self) -> bool {
        self.identity.is_none() && self.cache.as_deref().is_some_and(is_age)
    }
}

impl LegacyAgeMigration {
    /// Read a stopped legacy installation or an extracted backup from an explicit directory.
    /// Read enabled IDs from config.json or the Windows shared_preferences.json export.
    /// Retain this snapshot through confirmation so apply uses the same data as preview.
    pub fn stage(directory: &Path) -> Result<Self, AppError> {
        if directory.as_os_str().is_empty() {
            return Err(invalid("legacyDirectory"));
        }
        let root = fs::canonicalize(directory).map_err(|_| invalid("legacyDirectory"))?;
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let staged = builder
            .prefix("flclash-legacy-")
            .tempdir()
            .map_err(|_| storage_error())?;
        if legacy_file(&root, JOURNAL)?.is_some() {
            return Err(conflict("legacySnapshot"));
        }
        let database = copy_legacy_file(&root, DATABASE, Some(&staged.path().join(DATABASE)))?;
        let wal = copy_legacy_file(&root, WAL, Some(&staged.path().join(WAL)))?;
        if database.is_none() {
            return Err(invalid("legacyDatabase"));
        }

        // SQLite may create or write WAL sidecars next to an opened database.
        let mut db_copy = db(Connection::open_with_flags(
            staged.path().join(DATABASE),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        ))?;
        db(db_copy.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_LEGACY_ROW_BYTES))?;
        db(db_copy.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA temp_store = MEMORY;"))?;
        let tx = db(db_copy.transaction())?;
        let schema: i64 = db(tx.query_row("PRAGMA user_version", [], |row| row.get(0)))?;
        if !matches!(schema, 23..=26) {
            return Err(invalid("legacySchema"));
        }
        let profiles = all_rows(
            &tx,
            "SELECT id, label, url, age_secret_key, last_update_date, auto_update,
                    auto_update_duration_millis, subscription_info
             FROM profiles WHERE type = 'url' ORDER BY \"order\" IS NULL, \"order\", id",
            [],
            |row| {
                Ok(LegacyProfile {
                    id: row.get(0)?,
                    label: row.get(1)?,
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
                })
            },
        )?;
        db(tx.commit())?;
        drop(db_copy);
        staged.close().map_err(|_| storage_error())?;

        let mut files = LegacyFiles {
            root: &root,
            observed: Vec::new(),
        };
        let mut age_profiles = Vec::new();
        let mut total_bytes = 0usize;
        for mut profile in profiles {
            let path = format!("profiles/{}.yaml", profile.id);
            let mut cache = files.open(path)?;
            if profile.identity.is_none()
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
            if let Some(mut file) = cache {
                file.rewind().map_err(|_| storage_error())?;
                let bytes = bounded_read(&mut file, SourceAccessError::Invalid, "legacyCache")?;
                total_bytes += bytes.len();
                if total_bytes > MAX_PROFILE_BYTES {
                    return Err(invalid("legacySize"));
                }
                profile.cache = Some(bytes);
            }
            age_profiles.push(profile);
        }
        let ids: HashSet<_> = age_profiles.iter().map(|profile| profile.id).collect();
        let enabled_ids = read_enabled(&mut files)?
            .into_iter()
            .filter(|id| ids.contains(id))
            .map(|id| ProfileId(id.to_string()))
            .collect();
        files.verify()?;
        if legacy_file(&root, JOURNAL)?.is_some()
            || copy_legacy_file(&root, DATABASE, None)? != database
            || copy_legacy_file(&root, WAL, None)? != wal
        {
            return Err(conflict("legacySnapshot"));
        }
        Ok(Self {
            schema,
            profiles: age_profiles,
            enabled_ids,
        })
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
                    needs_age_identity: profile.needs_age_identity(),
                })
                .collect(),
            enabled_ids: self.enabled_ids.clone(),
        }
    }
}

impl ProfileStore {
    /// Commit a confirmed snapshot and its receipt to the private profile store in one transaction.
    /// Pass the same request ID to replay a committed receipt. A different request
    /// whose profiles collide with existing IDs, labels or subscription URLs fails.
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
        let (receipt, pending) = RequestBatch::bind_with(
            self,
            request_id,
            &payload,
            |tx, request| {
                if let Some(receipt) = request.result(tx, 0)? {
                    return Ok((receipt, Vec::new()));
                }
                let mut receipt = LegacyAgeReceipt {
                    source_schema: legacy.schema,
                    migrated_ids: Vec::new(),
                    reauthorization: Vec::new(),
                };
                let mut pending = Vec::new();
                for profile in &legacy.profiles {
                    let id = profile.profile_id();
                    let for_profile = |error| profile_error(error, &id);
                    let mut remote = RemoteSubscription::new(profile.url.to_string());
                    remote.auto_update = profile.auto_update;
                    remote.interval = Duration::from_millis(profile.interval_ms);
                    let key = remote.storage_key().map_err(for_profile)?;
                    let collision: bool = db(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM profiles WHERE id = ?1 OR label = ?2 OR url_key = ?3)",
                    params![profile.id, profile.label, key],
                    |row| row.get(0),
                ))?;
                    if collision {
                        return Err(for_profile(conflict("legacyProfiles")));
                    }
                    let (mut remote, basic) = self.protect_remote(remote).map_err(for_profile)?;
                    pending.extend(basic);
                    if let Some(identity) = &profile.identity {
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
                    let recovery = if profile.needs_age_identity() {
                        receipt.reauthorization.push(id.clone());
                        Some(for_profile(
                            SourceAccessError::PermissionDenied.app_error("ageCredential"),
                        ))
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
                    receipt.migrated_ids.push(id);
                }
                let next_order: i64 = db(tx.query_row(
                    "SELECT coalesce(max(enabled_order), -1) + 1 FROM profiles",
                    [],
                    |row| row.get(0),
                ))?;
                let mut enable =
                    db(tx.prepare("UPDATE profiles SET enabled_order = ?1 WHERE id = ?2"))?;
                for (i, id) in legacy.enabled_ids.iter().enumerate() {
                    db(enable.execute(params![next_order + i as i64, id.0]))?;
                }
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

fn legacy_file(root: &Path, name: &str) -> Result<Option<File>, AppError> {
    let path = root.join(name);
    match fs::canonicalize(&path) {
        Ok(resolved) if resolved == path && resolved.is_file() => {
            File::open(resolved).map(Some).map_err(|_| storage_error())
        }
        Ok(_) => Err(invalid("legacyPath")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(storage_error()),
    }
}

type FileStamp = (u64, SystemTime);

struct LegacyFiles<'a> {
    root: &'a Path,
    observed: Vec<(String, Option<FileStamp>)>,
}

impl LegacyFiles<'_> {
    fn open(&mut self, name: impl Into<String>) -> Result<Option<File>, AppError> {
        let name = name.into();
        let file = legacy_file(self.root, &name)?;
        let stamp = file.as_ref().map(file_stamp).transpose()?;
        self.observed.push((name, stamp));
        Ok(file)
    }

    fn verify(self) -> Result<(), AppError> {
        for (name, stamp) in self.observed {
            if legacy_file(self.root, &name)?
                .as_ref()
                .map(file_stamp)
                .transpose()?
                != stamp
            {
                return Err(conflict("legacySnapshot"));
            }
        }
        Ok(())
    }
}

fn file_stamp(file: &File) -> Result<FileStamp, AppError> {
    let metadata = file.metadata().map_err(|_| storage_error())?;
    Ok((
        metadata.len(),
        metadata.modified().map_err(|_| storage_error())?,
    ))
}

fn copy_legacy_file(
    root: &Path,
    name: &str,
    destination: Option<&Path>,
) -> Result<Option<[u8; 32]>, AppError> {
    let Some(mut file) = legacy_file(root, name)? else {
        return Ok(None);
    };
    let before = file_stamp(&file)?;
    if before.0 > MAX_PROFILE_BYTES as u64 {
        return Err(invalid("legacySize"));
    }
    let mut copy = destination
        .map(File::create)
        .transpose()
        .map_err(|_| storage_error())?;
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
        if let Some(copy) = &mut copy {
            copy.write_all(read).map_err(|_| storage_error())?;
        }
    }
    if file_stamp(&file)? != before {
        return Err(conflict("legacySnapshot"));
    }
    Ok(Some(hash.finalize().into()))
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
