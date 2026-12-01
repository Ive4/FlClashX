use flclash_contracts::model::{AppError, FileGrant, ProfileId, ProfileRevision, RequestId};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::{
    ProfileStore,
    profiles::{conflict, db, profile_error, profile_number},
    requests::RequestBatch,
    script_draft::{ensure_script_draft, script_error},
};

pub(crate) fn install_schema(tx: &Transaction<'_>) -> Result<(), AppError> {
    db(tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS profile_scripts (
            profile_id INTEGER PRIMARY KEY REFERENCES profiles(id) ON DELETE CASCADE,
            revision INTEGER NOT NULL CHECK (revision > 0),
            content TEXT NOT NULL
        )",
    ))
}

impl ProfileStore {
    pub fn saved_script_receipt(
        &self,
        request: &RequestId,
        id: &ProfileId,
        expected: &ProfileRevision,
        previous: Option<&ProfileRevision>,
        grant: &FileGrant,
    ) -> Result<Option<ProfileRevision>, AppError> {
        RequestBatch::replay(
            self,
            request,
            &("script.save", id, expected, previous, grant),
        )
    }

    pub fn save_script_request(
        &self,
        request: RequestId,
        id: &ProfileId,
        expected: &ProfileRevision,
        previous: Option<&ProfileRevision>,
        grant: &FileGrant,
        script: &str,
    ) -> Result<ProfileRevision, AppError> {
        let number = profile_number(id).map_err(|error| profile_error(error, id))?;
        if script.len() > crate::profile_script::MAX_SCRIPT_BYTES || script.trim().is_empty() {
            return Err(script_error(
                id,
                "scriptFile",
                flclash_contracts::model::ErrorCode::ValidationFailed,
            ));
        }
        RequestBatch::bind_with(
            self,
            request,
            &("script.save", id, expected, previous, grant),
            |tx, batch| {
                if let Some(receipt) = batch.result(tx, 0)? {
                    return Ok(receipt);
                }
                ensure_script_draft(tx, id, expected, number)?;
                if saved_script_revision(tx, number)?.as_ref() != previous {
                    return Err(profile_error(conflict("scriptRevision"), id));
                }
                let revision: i64 = db(tx.query_row(
                    "INSERT INTO profile_scripts (profile_id, revision, content) VALUES (?1, 1, ?2)
                ON CONFLICT (profile_id) DO UPDATE SET
                    revision = revision + (content <> excluded.content), content = excluded.content
                RETURNING revision",
                    params![number, script],
                    |row| row.get(0),
                ))?;
                let revision = ProfileRevision(revision.to_string());
                batch.save(tx, 0, &revision)?;
                Ok(revision)
            },
        )
    }

    pub fn saved_script(
        &self,
        id: &ProfileId,
        revision: &ProfileRevision,
    ) -> Result<String, AppError> {
        let for_profile = |error| profile_error(error, id);
        let number = profile_number(id).map_err(for_profile)?;
        self.read(|connection| {
            db(connection.query_row(
                "SELECT content FROM profile_scripts WHERE profile_id = ?1 AND CAST(revision AS TEXT) = ?2",
                params![number, revision.0],
                |row| row.get(0),
            ).optional())?.ok_or_else(|| conflict("scriptRevision"))
        }).map_err(for_profile)
    }
}

fn saved_script_revision(
    connection: &Connection,
    number: i64,
) -> Result<Option<ProfileRevision>, AppError> {
    let revision: Option<i64> = db(connection
        .query_row(
            "SELECT revision FROM profile_scripts WHERE profile_id = ?1",
            [number],
            |row| row.get(0),
        )
        .optional())?;
    Ok(revision.map(|value| ProfileRevision(value.to_string())))
}
