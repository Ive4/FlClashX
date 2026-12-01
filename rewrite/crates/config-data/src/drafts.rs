use crate::{
    ProfileStore, SourceAccessError,
    profiles::{
        PROFILE_JOIN, column_exists, conflict, db, decimal_number, decode_format, encode_format,
        json_column, json_encode, missing_profile, profile_error, profile_number, storage_error,
        unique_label,
    },
    requests::RequestBatch,
    sources::{AGE_ARMOR_HEADER, AGE_BINARY_HEADER, check_size, clean_label, invalid},
};
use flclash_contracts::{
    config::{ProfileDetail, ProfileDraft, ProfileSummary, ResourceRef},
    model::{AppError, ProfileId, ProfileRevision, RequestId},
    wire::ProfileWriteReply,
};
use rusqlite::{
    OptionalExtension, Row, Transaction, params,
    types::{Type, ValueRef},
};
use std::{collections::HashSet, mem};

pub(crate) const DRAFT_JOIN: &str = "LEFT JOIN profile_drafts AS d ON d.profile_id = p.id
    AND d.revision = (SELECT max(revision) FROM profile_drafts WHERE profile_id = p.id)";

// A rename invalidates an editor using the cache or empty seed until the first save.
pub(crate) const DRAFT_FIELDS: &str = "p.id, coalesce(d.label, p.label) AS label,
    coalesce(d.format, c.format, 0) AS draft_format,
    coalesce(d.revision, coalesce(c.revision, 0) + p.draft_label_revision) AS draft_revision";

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
    ))
}

impl ProfileStore {
    /// Read the saved draft or the current editor seed in one SQLite snapshot.
    pub fn detail(&self, id: &ProfileId) -> Result<ProfileDetail, AppError> {
        let for_profile = |error| profile_error(error, id);
        let number = profile_number(id).map_err(for_profile)?;
        self.read(|connection| {
            let sql = format!(
                "SELECT {DRAFT_FIELDS}, coalesce(d.resources, c.resources) AS resources,
                    CASE WHEN d.revision IS NOT NULL THEN d.content
                         WHEN c.credential IS NOT NULL
                            OR substr(c.original, 1, length(?2)) = CAST(?2 AS BLOB)
                            OR substr(c.original, 1, length(?3)) = CAST(?3 AS BLOB) THEN NULL
                         ELSE coalesce(c.content, c.original, '') END AS content
                 {PROFILE_JOIN} {DRAFT_JOIN} WHERE p.id = ?1"
            );
            let (summary, draft, age_protected) = db(connection
                .query_row(
                    &sql,
                    params![number, AGE_ARMOR_HEADER, AGE_BINARY_HEADER],
                    |row| {
                        Ok((
                            summary_row(row)?,
                            draft_row(row)?,
                            row.get_ref("content")? == ValueRef::Null,
                        ))
                    },
                )
                .optional())?
            .ok_or_else(|| missing_profile(id))?;
            let issues = age_protected
                .then(|| SourceAccessError::PermissionDenied.app_error("ageCredential"))
                .map(for_profile)
                .into_iter()
                .collect();
            Ok(ProfileDetail {
                summary,
                draft,
                issues,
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
        self.save_draft_summary(&id, expected, draft, None)
            .map(|summary| summary.draft_revision)
    }

    /// Return the committed summary without a second read that could see a newer edit.
    pub fn save_draft_reply(
        &self,
        id: ProfileId,
        expected: ProfileRevision,
        draft: ProfileDraft,
    ) -> Result<ProfileWriteReply, AppError> {
        let profile = self.save_draft_summary(&id, expected, draft, None)?;
        Ok(ProfileWriteReply::SaveDraft { profile })
    }

    pub fn save_draft_request(
        &self,
        request_id: RequestId,
        id: ProfileId,
        expected: ProfileRevision,
        draft: ProfileDraft,
    ) -> Result<ProfileWriteReply, AppError> {
        let profile = self.save_draft_summary(&id, expected, draft, Some(request_id))?;
        Ok(ProfileWriteReply::SaveDraft { profile })
    }

    fn save_draft_summary(
        &self,
        id: &ProfileId,
        expected: ProfileRevision,
        draft: ProfileDraft,
        request_id: Option<RequestId>,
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
                "SELECT {DRAFT_FIELDS}, coalesce(d.resources, c.resources) AS resources
                 {PROFILE_JOIN} {DRAFT_JOIN} WHERE p.id = ?1"
            );
            let (summary, resources) = db(tx
                .query_row(&sql, [number], |row| {
                    let resources: Option<Vec<ResourceRef>> = json_column(row, "resources")?;
                    Ok((summary_row(row)?, resources.unwrap_or_default()))
                })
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
            let mut known: HashSet<_> = resources
                .iter()
                .map(|item| (&item.provider, mem::discriminant(&item.kind)))
                .collect();
            let mut retained: Vec<_> = resources.iter().collect();
            retained.extend(
                draft
                    .resources
                    .iter()
                    .filter(|item| known.insert((&item.provider, mem::discriminant(&item.kind)))),
            );
            let resources = json_encode(&retained)?;
            db(tx.execute(
                "UPDATE profiles SET label = ?1 WHERE id = ?2",
                params![label, number],
            ))?;
            db(tx.execute(
                "INSERT INTO profile_drafts (profile_id, revision, label, format, content, resources)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![number, revision, label, encode_format(draft.format), draft.content, resources],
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
            Ok(summary)
        };

        match request_id {
            Some(request_id) => RequestBatch::bind_with(
                self,
                request_id,
                &("saveDraft/v1", id, &expected, &draft),
                |tx, request| save(tx, Some(request)),
            ),
            None => self.write(|tx| save(tx, None)),
        }
        .map_err(for_profile)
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
        "INSERT INTO profile_drafts (profile_id, revision, label, format, content, resources)
         SELECT profile_id, ?1, ?2, format, content, resources FROM profile_drafts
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

fn validate_resource_ids(resources: &[ResourceRef]) -> Result<(), AppError> {
    if resources.iter().any(|item| {
        let id = &item.provider.source_id.0;
        id.is_empty() || !id.bytes().all(|digit| digit.is_ascii_digit())
    }) {
        return Err(invalid("resources"));
    }
    Ok(())
}
