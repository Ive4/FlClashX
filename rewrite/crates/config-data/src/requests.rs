use crate::profiles::{ProfileStore, conflict, db, json_encode, storage_error};
use flclash_contracts::model::{AppError, ProfileId, RequestId};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::io::Write;

pub(crate) struct RequestBatch(String);

impl RequestBatch {
    pub fn bind(
        store: &ProfileStore,
        id: RequestId,
        payload: &impl Serialize,
    ) -> Result<Self, AppError> {
        Self::bind_with(store, id, payload, |_, batch| Ok(batch))
    }

    pub fn bind_with<T>(
        store: &ProfileStore,
        id: RequestId,
        payload: &impl Serialize,
        write: impl FnOnce(&Transaction<'_>, Self) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let id = id.0.to_string();
        let fingerprint = fingerprint(payload)?;
        store.write(|tx| {
            db(tx.execute(
                "INSERT OR IGNORE INTO profile_requests (id, fingerprint) VALUES (?1, ?2)",
                params![id, fingerprint.as_slice()],
            ))?;
            let same: bool = db(tx.query_row(
                "SELECT fingerprint = ?2 FROM profile_requests WHERE id = ?1",
                params![id, fingerprint.as_slice()],
                |row| row.get(0),
            ))?;
            if same {
                write(tx, Self(id))
            } else {
                Err(request_conflict())
            }
        })
    }

    pub fn replay<T: DeserializeOwned>(
        store: &ProfileStore,
        id: &RequestId,
        payload: &impl Serialize,
    ) -> Result<Option<T>, AppError> {
        let id = id.0.to_string();
        let fingerprint = fingerprint(payload)?;
        store.read(|connection| {
            let same: Option<bool> = db(connection
                .query_row(
                    "SELECT fingerprint = ?2 FROM profile_requests WHERE id = ?1",
                    params![id, fingerprint.as_slice()],
                    |row| row.get(0),
                )
                .optional())?;
            match same {
                Some(true) => Self(id).result(connection, 0),
                Some(false) => Err(request_conflict()),
                None => Ok(None),
            }
        })
    }

    pub fn refresh_targets(
        &self,
        store: &ProfileStore,
        observed: Vec<ProfileId>,
    ) -> Result<Vec<ProfileId>, AppError> {
        store.write(|tx| {
            db(tx.execute(
                "UPDATE profile_requests SET refresh_targets = ?2 WHERE id = ?1 AND refresh_targets IS NULL",
                params![self.0, json_encode(&observed)?],
            ))?;
            let targets: String = db(tx.query_row(
                "SELECT refresh_targets FROM profile_requests WHERE id = ?1",
                [&self.0],
                |row| row.get(0),
            ))?;
            serde_json::from_str(&targets).map_err(|_| storage_error())
        })
    }

    pub fn refresh_owner(&self, tx: &Transaction<'_>) -> Result<Option<String>, AppError> {
        db(tx.query_row(
            "SELECT refresh_owner FROM profile_requests WHERE id = ?1",
            [&self.0],
            |row| row.get(0),
        ))
    }

    pub fn set_refresh_owner(&self, tx: &Transaction<'_>, owner: &str) -> Result<(), AppError> {
        db(tx.execute(
            "UPDATE profile_requests SET refresh_owner = ?2 WHERE id = ?1",
            params![self.0, owner],
        ))?;
        Ok(())
    }

    pub fn result<T: DeserializeOwned>(
        &self,
        connection: &Connection,
        index: usize,
    ) -> Result<Option<T>, AppError> {
        let json: Option<String> = db(connection
            .query_row(
                "SELECT result FROM profile_request_results WHERE request_id = ?1 AND item_index = ?2",
                params![self.0, index],
                |row| row.get(0),
            )
            .optional())?;
        json.map(|result| serde_json::from_str(&result).map_err(|_| storage_error()))
            .transpose()
    }

    pub fn save(
        &self,
        tx: &Transaction<'_>,
        index: usize,
        result: &impl Serialize,
    ) -> Result<(), AppError> {
        db(tx.execute(
            "INSERT INTO profile_request_results (request_id, item_index, result) VALUES (?1, ?2, ?3)",
            params![self.0, index, json_encode(result)?],
        ))?;
        Ok(())
    }
}

struct Fingerprint(Sha256);

fn fingerprint(payload: &impl Serialize) -> Result<[u8; 32], AppError> {
    let mut hash = Fingerprint(Sha256::new());
    serde_json::to_writer(&mut hash, payload).map_err(|_| storage_error())?;
    Ok(hash.0.finalize().into())
}

fn request_conflict() -> AppError {
    AppError {
        retryable: false,
        ..conflict("requestId")
    }
}

impl Write for Fingerprint {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
