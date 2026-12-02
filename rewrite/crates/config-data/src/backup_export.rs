use std::io::{Read, Seek, Write};

use flclash_contracts::{
    config::{ApplicationRules, SubscriptionUserAgent, Theme},
    model::{AppError, ErrorCode, ProfileId},
};
use rusqlite::{Connection, MAIN_DB, params, types::ValueRef};
use serde_json::json;
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::{
    ProfileStore, SubscriptionUserinfo,
    drafts::{DRAFT_CONFIRMATION_PENDING, DRAFT_JOIN},
    legacy_archive::{MAX_ARCHIVE, MAX_CONFIG, MAX_ENTRIES, MAX_EXPANDED},
    profiles::{PROFILE_JOIN, SourceKind, db, now, storage_error, unsupported_authored_resource},
    sources::{invalid, is_age},
    subscription_settings::read_settings,
};

pub(crate) const SCHEMA: &str = include_str!("flutter_backup_schema.sql");

const PROFILES: &str = "SELECT p.id, p.kind, coalesce(d.label, p.label) AS label, p.url,
    p.enabled_order, p.auto_update, p.interval_seconds, p.last_success, p.usage,
    c.original, coalesce(d.content, c.original) AS local_content,
    p.age_credential IS NOT NULL OR c.credential IS NOT NULL AS age_assigned,
    p.basic_credential IS NOT NULL OR c.proxy_password IS NOT NULL AS local_credentials,
    coalesce(d.resources, c.resources, '[]') <> '[]' AS external_resources,
    p.effective_draft_revision,
    (SELECT content FROM profile_scripts WHERE profile_id = p.id) AS script";

impl ProfileStore {
    pub fn write_local_backup(
        &self,
        output: impl Write + Seek,
    ) -> Result<(u32, Vec<AppError>), AppError> {
        let mut zip = ZipWriter::new(output);
        let receipt = self.write_backup_entries(|name, bytes| {
            zip.start_file(name, SimpleFileOptions::default())
                .map_err(|_| storage_error())?;
            zip.write_all(bytes).map_err(|_| storage_error())
        })?;
        let mut output = zip.finish().map_err(|_| storage_error())?;
        if output.stream_position().map_err(|_| storage_error())? > MAX_ARCHIVE {
            return Err(invalid("backupSize"));
        }
        Ok(receipt)
    }

    pub fn write_snippet_backup(
        &self,
        output: impl Write,
    ) -> Result<(u32, Vec<AppError>), AppError> {
        let mut tar = BackupTar::new(output);
        let receipt =
            self.write_backup_entries(|name, bytes| tar.entry(name, bytes.len() as u64, bytes))?;
        tar.finish()?;
        Ok(receipt)
    }

    fn write_backup_entries(
        &self,
        mut write: impl FnMut(&str, &[u8]) -> Result<(), AppError>,
    ) -> Result<(u32, Vec<AppError>), AppError> {
        self.read(|connection| {
            let source = db(connection.unchecked_transaction())?;
            let settings = read_settings(&source)?;
            let archive_database = db(Connection::open_in_memory())?;
            db(archive_database.execute_batch(SCHEMA))?;
            let legacy = db(archive_database.unchecked_transaction())?;
            let query = format!("{PROFILES} {PROFILE_JOIN} {DRAFT_JOIN} ORDER BY p.position, p.id");
            let mut statement = db(source.prepare(&query))?;
            let mut rows = db(statement.query([]))?;
            let mut budget = ArchiveBudget::default();
            let mut entry = |name: &str, bytes: &[u8]| {
                budget.account(bytes.len() as u64)?;
                write(name, bytes)
            };
            let mut written = 0;
            let mut enabled_ids = Vec::new();
            let mut issues = Vec::new();
            while let Some(row) = db(rows.next())? {
                let id: i64 = db(row.get("id"))?;
                let kind: i64 = db(row.get("kind"))?;
                let remote = kind == SourceKind::Remote as i64;
                let draft: Option<i64> = db(row.get("effective_draft_revision"))?;
                let source = if remote { "original" } else { "local_content" };
                let bytes = match db(row.get_ref(source))? {
                    ValueRef::Null => None,
                    ValueRef::Text(bytes) | ValueRef::Blob(bytes) => Some(bytes),
                    _ => return Err(storage_error()),
                };
                let encrypted = bytes.is_some_and(is_age);
                let age_assigned: bool = db(row.get("age_assigned"))?;
                let supported = !db(row.get::<_, bool>("local_credentials"))?
                    && !db(row.get::<_, bool>("external_resources"))?
                    && draft != Some(DRAFT_CONFIRMATION_PENDING)
                    && if remote {
                        draft.is_none() && (!age_assigned || encrypted)
                    } else {
                        !age_assigned && !encrypted && bytes
                            .and_then(|bytes| std::str::from_utf8(bytes).ok())
                            .and_then(|text| self.codec.parse_yaml(text).ok())
                            .is_some_and(|document| unsupported_authored_resource(&document, false).is_none())
                    };
                if !supported {
                    issues.push(omission("backupProfileOmitted", Some(ProfileId(id.to_string()))));
                    continue;
                }
                let url: Option<String> = db(row.get("url"))?;
                let label: String = db(row.get("label"))?;
                let script: Option<String> = db(row.get("script"))?;
                let script_id = script.as_ref().map(|_| id);
                let extend_type = if script_id.is_some() { "script" } else { "standard" };
                let last_update: Option<i64> = db(row.get("last_success"))?;
                let usage: Option<String> = db(row.get("usage"))?;
                let subscription_info = usage.as_deref().and_then(SubscriptionUserinfo::parse).map(|usage| {
                    json!({
                        "upload": usage.upload,
                        "download": usage.download,
                        "total": usage.total,
                        "expire": usage.expire,
                    }).to_string()
                });
                db(legacy.execute(
                    "INSERT INTO profiles (
                        id, type, label, url, last_update_date, auto_update, auto_update_duration_millis,
                        subscription_info, \"order\", script_id, extend_type, selected_map, unfold_set
                     ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'{}','[]')",
                    params![id, if remote {"url"} else {"file"}, label,
                        url.unwrap_or_default(), last_update,
                        db(row.get::<_, bool>("auto_update"))?,
                        db(row.get::<_, i64>("interval_seconds"))?.checked_mul(1000).ok_or_else(storage_error)?,
                        subscription_info, written, script_id, extend_type],
                ))?;
                if let Some(bytes) = bytes {
                    entry(&format!("profiles/{id}.yaml"), bytes)?;
                }
                if let Some(script) = script {
                    db(legacy.execute(
                        "INSERT INTO scripts (id, label, last_update_time, \"order\") VALUES (?1,?2,?3,?4)",
                        params![id, label, last_update.unwrap_or_else(now), written],
                    ))?;
                    entry(&format!("scripts/{id}.js"), script.as_bytes())?;
                }
                if let Some(order) = db(row.get::<_, Option<i64>>("enabled_order"))? {
                    enabled_ids.push((order, id));
                }
                if encrypted {
                    issues.push(AppError {
                        field: Some("backupAgeIdentity".into()),
                        profile_id: Some(ProfileId(id.to_string())),
                        ..AppError::new(ErrorCode::PermissionDenied)
                    });
                }
                written += 1;
            }
            if settings.application_rules != ApplicationRules::default()
                || settings.network.overrides.is_some()
                || settings.desktop.toggle_connection_shortcut.is_some()
            {
                issues.push(omission("backupSettingsOmitted", None));
            }
            enabled_ids.sort_unstable();
            let user_agent = match settings.network.subscription_user_agent {
                Some(SubscriptionUserAgent::Custom { value }) => Some(value),
                _ => None,
            };
            let theme = settings.appearance.theme.map(|theme| match theme {
                Theme::System => "system",
                Theme::Light => "light",
                Theme::Dark => "dark",
            });
            let config = json!({
                "version": 1,
                "profileRouting": { "enabledProfileIds": enabled_ids.into_iter().map(|(_, id)| id).collect::<Vec<_>>() },
                "patchClashConfig": { "global-ua": user_agent },
                "appSettingProps": {
                    "checkCertificate": settings.network.subscription_check_certificate,
                    "userAgents": settings.network.subscription_user_agent_presets.unwrap_or_default(),
                },
                "themeProps": { "themeMode": theme },
            });
            let config = serde_json::to_vec(&config).map_err(|_| storage_error())?;
            if config.len() as u64 > MAX_CONFIG {
                return Err(invalid("backupSize"));
            }
            db(legacy.commit())?;
            let database = db(archive_database.serialize(MAIN_DB))?;
            entry("database.sqlite", &database)?;
            entry("config.json", &config)?;
            Ok((written, issues))
        })
    }
}

pub(crate) struct BackupTar<W: Write> {
    tar: tar::Builder<xz2::write::XzEncoder<W>>,
    bytes: u64,
    entries: usize,
}

impl<W: Write> BackupTar<W> {
    pub fn new(output: W) -> Self {
        Self {
            tar: tar::Builder::new(xz2::write::XzEncoder::new(output, 6)),
            bytes: 1024,
            entries: 0,
        }
    }

    pub fn entry(&mut self, name: &str, size: u64, data: impl Read) -> Result<(), AppError> {
        let padded = |size: u64| size.div_ceil(512) * 512;
        let long_name = if name.len() > 100 {
            512 + padded((name.len() + 1) as u64)
        } else {
            0
        };
        self.bytes += 512 + padded(size) + long_name;
        self.entries += 1;
        if self.bytes > MAX_EXPANDED || self.entries > MAX_ENTRIES {
            return Err(invalid("backupSize"));
        }
        let mut header = tar::Header::new_gnu();
        header.set_size(size);
        header.set_mode(0o600);
        self.tar
            .append_data(&mut header, name, data)
            .map_err(|_| storage_error())
    }

    pub fn finish(self) -> Result<(), AppError> {
        self.tar
            .into_inner()
            .and_then(xz2::write::XzEncoder::finish)
            .map_err(|_| storage_error())?;
        Ok(())
    }
}

#[derive(Default)]
struct ArchiveBudget {
    expanded: u64,
    entries: usize,
}

impl ArchiveBudget {
    fn account(&mut self, len: u64) -> Result<(), AppError> {
        if self.entries == MAX_ENTRIES || len > MAX_EXPANDED - self.expanded {
            return Err(invalid("backupSize"));
        }
        self.expanded += len;
        self.entries += 1;
        Ok(())
    }
}

fn omission(field: &str, profile_id: Option<ProfileId>) -> AppError {
    AppError {
        field: Some(field.into()),
        profile_id,
        ..AppError::new(ErrorCode::UnsupportedConfig)
    }
}
