use crate::{
    ProfileStore, SourceAccessError,
    profiles::{
        PROFILE_JOIN, column_exists, conflict, db, decimal_number, decode_format, encode_format,
        json_column, json_encode, missing_profile, profile_error, profile_number, storage_error,
        unique_label,
    },
    requests::RequestBatch,
    rule_provider_file::RuleProviderFile,
    sources::{AGE_ARMOR_HEADER, AGE_BINARY_HEADER, check_size, clean_label, invalid, is_age},
};
use flclash_contracts::{
    config::{
        ProfileDetail, ProfileDraft, ProfileResources, ProfileSummary, ResourceRef,
        RuleProviderFileTarget,
    },
    model::{AppError, CredentialRef, FileGrant, ProfileId, ProfileRevision, RequestId},
    wire::ProfileWriteReply,
};
use rusqlite::{
    OptionalExtension, Row, Transaction, params,
    types::{Type, ValueRef},
};
use std::{collections::HashSet, mem};
use zeroize::Zeroizing;

#[derive(serde::Serialize)]
pub struct RuleProviderFileRequest<'a> {
    pub target: &'a RuleProviderFileTarget,
    pub grant: &'a FileGrant,
    pub viewer: &'a [u8; 16],
}

pub(crate) const DRAFT_JOIN: &str = "LEFT JOIN profile_drafts AS d ON d.profile_id = p.id
    AND d.revision = (SELECT max(revision) FROM profile_drafts WHERE profile_id = p.id)";
pub(crate) const EFFECTIVE_DRAFT_JOIN: &str = "LEFT JOIN profile_drafts AS e
    ON e.profile_id = p.id AND e.revision = p.effective_draft_revision";

// A rename invalidates an editor using the cache or empty seed until the first save.
pub(crate) const DRAFT_FIELDS: &str = "p.id, coalesce(d.label, p.label) AS label,
    coalesce(d.format, c.format, 0) AS draft_format,
    coalesce(d.revision, coalesce(c.revision, 0) + p.draft_label_revision) AS draft_revision";

const EDITOR_CONTENT: &str = "CASE WHEN d.revision IS NOT NULL THEN d.content
    WHEN c.credential IS NOT NULL
        OR substr(c.original, 1, length(?2)) = CAST(?2 AS BLOB)
        OR substr(c.original, 1, length(?3)) = CAST(?3 AS BLOB) THEN NULL
    ELSE coalesce(c.content, c.original, '') END";

pub(crate) const DRAFT_CONFIRMATION_PENDING: i64 = 0;

pub(crate) fn draft_confirmation_error(id: &ProfileId) -> AppError {
    profile_error(invalid("draftConfirmation"), id)
}

pub(crate) fn install_schema(tx: &Transaction<'_>) -> Result<(), AppError> {
    if !column_exists(tx, "profiles", "draft_label_revision")? {
        db(tx.execute_batch(
            "ALTER TABLE profiles ADD COLUMN draft_label_revision INTEGER NOT NULL DEFAULT 0",
        ))?;
    }
    db(tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS profile_drafts (
            profile_id INTEGER NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            revision INTEGER NOT NULL CHECK (revision > 0),
            label TEXT NOT NULL,
            format INTEGER NOT NULL,
            content TEXT NOT NULL,
            resources TEXT NOT NULL,
            PRIMARY KEY (profile_id, revision)
        )",
    ))?;
    if !column_exists(tx, "profiles", "effective_draft_revision")? {
        db(tx.execute_batch("ALTER TABLE profiles ADD COLUMN effective_draft_revision INTEGER"))?;
        db(tx.execute(
            "UPDATE profiles AS p SET effective_draft_revision = (
                SELECT CASE
                    WHEN c.revision IS NULL AND first_draft.revision > 1 + p.draft_label_revision THEN ?3
                    WHEN last_draft.format <> coalesce(c.format, 0)
                    OR replace(last_draft.content, char(13) || char(10), char(10)) <> CASE WHEN c.credential IS NOT NULL
                        OR substr(c.original, 1, length(?1)) = CAST(?1 AS BLOB)
                        OR substr(c.original, 1, length(?2)) = CAST(?2 AS BLOB) THEN ''
                        ELSE replace(coalesce(c.content, CAST(c.original AS TEXT), ''), char(13) || char(10), char(10)) END
                    OR last_draft.resources <> coalesce(c.resources, '[]') THEN last_draft.revision
                END FROM profile_drafts AS first_draft
                JOIN profile_drafts AS last_draft ON last_draft.profile_id = first_draft.profile_id
                LEFT JOIN profile_cache AS c ON c.profile_id = p.id
                    AND c.revision = first_draft.revision - 1 - p.draft_label_revision
                WHERE first_draft.profile_id = p.id
                AND first_draft.revision = (SELECT min(revision) FROM profile_drafts WHERE profile_id = p.id)
                AND last_draft.revision = (SELECT max(revision) FROM profile_drafts WHERE profile_id = p.id)
             ) WHERE EXISTS (SELECT 1 FROM profile_drafts WHERE profile_id = p.id)",
            params![AGE_ARMOR_HEADER, AGE_BINARY_HEADER, DRAFT_CONFIRMATION_PENDING],
        ))?;
        db(tx.execute(
            "UPDATE profile_config_versions SET saved_revision = saved_revision + 1
             WHERE EXISTS (SELECT 1 FROM profiles WHERE enabled_order IS NOT NULL
                 AND effective_draft_revision IS NOT NULL)",
            [],
        ))?;
    }
    Ok(())
}

impl ProfileStore {
    pub fn profile_resources(&self, id: &ProfileId) -> Result<ProfileResources, AppError> {
        let for_profile = |error| profile_error(error, id);
        let number = profile_number(id).map_err(for_profile)?;
        self.read(|connection| {
            let sql = format!(
                "SELECT coalesce(d.resources, c.resources) AS resources,
                    (SELECT revision FROM profile_scripts WHERE profile_id = p.id) AS script_revision
                 {PROFILE_JOIN} {DRAFT_JOIN} WHERE p.id = ?1"
            );
            db(connection
                .query_row(&sql, [number], |row| {
                    let revision: Option<i64> = row.get("script_revision")?;
                    Ok(ProfileResources {
                        id: id.clone(),
                        files: json_column(row, "resources")?.unwrap_or_default(),
                        saved_script_revision: revision.map(|value| ProfileRevision(value.to_string())),
                    })
                })
                .optional())?
                .ok_or_else(|| missing_profile(id))
        })
        .map_err(for_profile)
    }

    /// Read the saved draft or the current editor seed in one SQLite snapshot.
    pub fn detail(&self, id: &ProfileId) -> Result<ProfileDetail, AppError> {
        let for_profile = |error| profile_error(error, id);
        let number = profile_number(id).map_err(for_profile)?;
        self.read(|connection| {
            let sql = format!(
                "SELECT {DRAFT_FIELDS}, coalesce(d.resources, c.resources) AS resources,
                    {EDITOR_CONTENT} AS content, p.effective_draft_revision,
                    (SELECT revision FROM profile_scripts WHERE profile_id = p.id) AS script_revision
                 {PROFILE_JOIN} {DRAFT_JOIN} WHERE p.id = ?1"
            );
            let (summary, draft, age_protected, effective, script_revision) = db(connection
                .query_row(
                    &sql,
                    params![number, AGE_ARMOR_HEADER, AGE_BINARY_HEADER],
                    |row| {
                        Ok((
                            summary_row(row)?,
                            draft_row(row)?,
                            row.get_ref("content")? == ValueRef::Null,
                            row.get::<_, Option<i64>>("effective_draft_revision")?,
                            row.get::<_, Option<i64>>("script_revision")?,
                        ))
                    },
                )
                .optional())?
            .ok_or_else(|| missing_profile(id))?;
            let mut issues: Vec<_> = age_protected
                .then(|| SourceAccessError::PermissionDenied.app_error("ageCredential"))
                .map(for_profile)
                .into_iter()
                .collect();
            if effective == Some(DRAFT_CONFIRMATION_PENDING) {
                issues.push(draft_confirmation_error(id));
            }
            Ok(ProfileDetail {
                summary,
                draft,
                issues,
                saved_script_revision: script_revision.map(|revision| ProfileRevision(revision.to_string())),
            })
        })
        .map_err(for_profile)
    }

    /// Read a saved draft version. Before the first save, use cache history for original bytes.
    pub fn draft_at(
        &self,
        id: &ProfileId,
        revision: &ProfileRevision,
    ) -> Result<Option<ProfileDraft>, AppError> {
        let for_profile = |error| profile_error(error, id);
        let number = profile_number(id).map_err(for_profile)?;
        let revision =
            decimal_number(&revision.0).ok_or_else(|| for_profile(invalid("revision")))?;
        self.read(|connection| {
            db(connection
                .query_row(
                    "SELECT label, format AS draft_format, content, resources FROM profile_drafts
                     WHERE profile_id = ?1 AND revision = ?2",
                    params![number, revision],
                    draft_row,
                )
                .optional())
        })
        .map_err(for_profile)
    }

    /// Append a draft version without touching the downloaded cache or the runtime inputs.
    pub fn save_draft(
        &self,
        id: ProfileId,
        expected: ProfileRevision,
        draft: ProfileDraft,
    ) -> Result<ProfileRevision, AppError> {
        self.save_draft_summary(&id, expected, draft, None, None)
            .map(|summary| summary.draft_revision)
    }

    /// Return the committed summary without a second read that could see a newer edit.
    pub fn save_draft_reply(
        &self,
        id: ProfileId,
        expected: ProfileRevision,
        draft: ProfileDraft,
    ) -> Result<ProfileWriteReply, AppError> {
        let profile = self.save_draft_summary(&id, expected, draft, None, None)?;
        Ok(ProfileWriteReply::SaveDraft { profile })
    }

    pub fn save_draft_request(
        &self,
        request_id: RequestId,
        id: ProfileId,
        expected: ProfileRevision,
        draft: ProfileDraft,
    ) -> Result<ProfileWriteReply, AppError> {
        let profile = self.save_draft_summary(&id, expected, draft, Some(request_id), None)?;
        Ok(ProfileWriteReply::SaveDraft { profile })
    }

    pub fn rule_provider_file_receipt(
        &self,
        request: &RequestId,
        approval: &RuleProviderFileRequest<'_>,
    ) -> Result<Option<ProfileSummary>, AppError> {
        RequestBatch::replay(self, request, &("saveRuleProviderFile/v2", approval))
    }

    pub fn save_rule_provider_file(
        &self,
        request: RequestId,
        approval: &RuleProviderFileRequest<'_>,
        bytes: Zeroizing<Vec<u8>>,
        identity: Option<(&CredentialRef, &str)>,
    ) -> Result<ProfileSummary, AppError> {
        let target = approval.target;
        let draft = self.check_rule_provider_file_target(target)?;
        let file =
            self.prepare_rule_provider_file(&draft.content, &target.provider, bytes, identity)?;
        self.save_draft_summary(
            &target.id,
            target.expected.clone(),
            draft,
            Some(request),
            Some((approval, file, identity.map(|(_, key)| key))),
        )
    }

    fn save_draft_summary(
        &self,
        id: &ProfileId,
        expected: ProfileRevision,
        draft: ProfileDraft,
        request_id: Option<RequestId>,
        approved_file: Option<(&RuleProviderFileRequest<'_>, RuleProviderFile, Option<&str>)>,
    ) -> Result<ProfileSummary, AppError> {
        let for_profile = |error| profile_error(error, id);
        let save = |tx: &Transaction<'_>, request: Option<RequestBatch>| {
            if let Some(request) = &request
                && let Some(summary) = request.result(tx, 0)?
            {
                return Ok(summary);
            }

            let number = profile_number(id)?;
            let expected_number = decimal_number(&expected.0).ok_or_else(|| invalid("expected"))?;
            let label = clean_label(&draft.label).ok_or_else(|| invalid("label"))?;
            check_size(draft.content.len())?;
            validate_resource_ids(&draft.resources)?;

            let sql = format!(
                "SELECT {DRAFT_FIELDS}, coalesce(d.resources, c.resources) AS resources,
                    {EDITOR_CONTENT} AS content, p.effective_draft_revision,
                    d.credential AS draft_credential, c.credential AS cache_credential,
                    d.rule_provider_file
                 {PROFILE_JOIN} {DRAFT_JOIN} WHERE p.id = ?1"
            );
            let (summary, previous, effective, draft_credential, cache_credential, previous_file) =
                db(tx
                    .query_row(
                        &sql,
                        params![number, AGE_ARMOR_HEADER, AGE_BINARY_HEADER],
                        |row| {
                            Ok((
                                summary_row(row)?,
                                draft_row(row)?,
                                row.get::<_, Option<i64>>("effective_draft_revision")?,
                                row.get::<_, Option<String>>("draft_credential")?,
                                row.get::<_, Option<String>>("cache_credential")?,
                                json_column::<RuleProviderFile>(row, "rule_provider_file")?,
                            ))
                        },
                    )
                    .optional())?
                .ok_or_else(|| missing_profile(id))?;
            if summary.draft_revision != expected {
                return Err(conflict("expected"));
            }

            let revision = next_revision(expected_number)?;
            let label = if draft.label == summary.label {
                summary.label
            } else {
                unique_label(tx, &label, Some(number))?
            };
            let content_changed = !editor_lines(&previous.content).eq(editor_lines(&draft.content));
            let keep_file = !content_changed && previous.format == draft.format;
            let file = approved_file
                .as_ref()
                .map(|(_, file, _)| file)
                .or_else(|| previous_file.as_ref().filter(|_| keep_file));
            let previous_ref = previous_file.as_ref().map(|file| file.reference(id));
            let mut known = HashSet::new();
            let mut retained: Vec<_> = previous
                .resources
                .iter()
                .chain(&draft.resources)
                .filter(|resource| Some(*resource) != previous_ref.as_ref())
                .filter(|resource| {
                    known.insert((&resource.provider, mem::discriminant(&resource.kind)))
                })
                .cloned()
                .collect();
            if let Some(file) = file {
                if !retained.is_empty() {
                    return Err(invalid("resources"));
                }
                retained.push(file.reference(id));
            }
            let credential = if is_age(draft.content.as_bytes()) {
                if content_changed {
                    cache_credential
                } else {
                    draft_credential.or(cache_credential)
                }
            } else {
                None
            };
            let config_changed = effective == Some(DRAFT_CONFIRMATION_PENDING)
                || previous.format != draft.format
                || content_changed
                || retained != previous.resources
                || file != previous_file.as_ref();
            let resources = json_encode(&retained)?;
            let snapshot = file.map(json_encode).transpose()?;
            db(tx.execute(
                "UPDATE profiles SET label = ?1 WHERE id = ?2",
                params![label, number],
            ))?;
            if config_changed {
                db(tx.execute(
                    "UPDATE profiles SET effective_draft_revision = ?1 WHERE id = ?2",
                    params![revision, number],
                ))?;
                db(tx.execute(
                    "UPDATE profile_config_versions SET saved_revision = saved_revision + 1
                     WHERE EXISTS (SELECT 1 FROM profiles WHERE id = ?1 AND enabled_order IS NOT NULL)",
                    [number],
                ))?;
            }
            db(tx.execute(
                "INSERT INTO profile_drafts (profile_id, revision, label, format, content, resources, credential, rule_provider_file)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![number, revision, label, encode_format(draft.format), draft.content, resources, credential, snapshot],
            ))?;
            let summary = ProfileSummary {
                id: summary.id,
                label,
                format: draft.format,
                draft_revision: ProfileRevision(revision.to_string()),
            };
            if let Some(request) = request {
                request.save(tx, 0, &summary)?;
            }
            if let Some((_, file, identity)) = &approved_file {
                self.store_rule_provider_identity(tx, file, *identity)?;
            }
            Ok(summary)
        };

        let result = match (request_id, approved_file.as_ref()) {
            (Some(request_id), Some((approval, _, _))) => RequestBatch::bind_with(
                self,
                request_id,
                &("saveRuleProviderFile/v2", approval),
                |tx, request| save(tx, Some(request)),
            ),
            (Some(request_id), None) => RequestBatch::bind_with(
                self,
                request_id,
                &("saveDraft/v1", id, &expected, &draft),
                |tx, request| save(tx, Some(request)),
            ),
            (None, _) => self.write(|tx| save(tx, None)),
        };
        self.collect_rule_provider_identities();
        result.map_err(for_profile)
    }
}

pub(crate) fn rename(
    tx: &Transaction<'_>,
    number: i64,
    label: &str,
    current_revision: &ProfileRevision,
) -> Result<(), AppError> {
    let current = decimal_number(&current_revision.0).ok_or_else(storage_error)?;
    let next = next_revision(current)?;
    let saved = db(tx.execute(
        "INSERT INTO profile_drafts (profile_id, revision, label, format, content, resources, credential, rule_provider_file)
         SELECT profile_id, ?1, ?2, format, content, resources, credential, rule_provider_file FROM profile_drafts
         WHERE profile_id = ?3 AND revision = ?4",
        params![next, label, number, current],
    ))?;
    db(tx.execute(
        "UPDATE profiles SET label = ?1, draft_label_revision = draft_label_revision + ?2
         WHERE id = ?3",
        params![label, saved == 0, number],
    ))?;
    Ok(())
}

pub(crate) fn summary_row(row: &Row<'_>) -> rusqlite::Result<ProfileSummary> {
    Ok(ProfileSummary {
        id: ProfileId(row.get::<_, i64>("id")?.to_string()),
        label: row.get("label")?,
        format: decode_format(row.get("draft_format")?)?,
        draft_revision: ProfileRevision(row.get::<_, i64>("draft_revision")?.to_string()),
    })
}

fn draft_row(row: &Row<'_>) -> rusqlite::Result<ProfileDraft> {
    let index = row.as_ref().column_index("content")?;
    let content = match row.get_ref(index)? {
        ValueRef::Null => String::new(),
        ValueRef::Blob(bytes) => str::from_utf8(bytes).map(str::to_owned).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(index, Type::Blob, Box::new(error))
        })?,
        _ => row.get(index)?,
    };
    Ok(ProfileDraft {
        label: row.get("label")?,
        format: decode_format(row.get("draft_format")?)?,
        content,
        resources: json_column(row, "resources")?.unwrap_or_default(),
    })
}

fn next_revision(current: i64) -> Result<i64, AppError> {
    current.checked_add(1).ok_or_else(storage_error)
}

fn editor_lines(content: &str) -> impl Iterator<Item = &str> {
    // WebView textareas normalize CRLF when they submit even an untouched field.
    content
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
}

fn validate_resource_ids(resources: &[ResourceRef]) -> Result<(), AppError> {
    if resources.iter().any(|item| {
        let id = &item.provider.source_id.0;
        id.is_empty() || !id.bytes().all(|digit| digit.is_ascii_digit())
    }) {
        return Err(invalid("resources"));
    }
    Ok(())
}
