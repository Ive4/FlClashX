use crate::{
    ProfileMetadata, ProfileStore, RemoteSubscription, SourceKind,
    imports::unwrap_subscription_link,
    profiles::{
        Candidate, REMOTE_FIELDS, all_rows, conflict, db, decimal_number, json_encode, metadata,
        missing_profile, now, profile_error, profile_number, put_cache, remote_row, storage_error,
        write_remote_settings,
    },
    refresh_workers::{RefreshWorker, RefreshWorkers},
    requests::RequestBatch,
    sources::{FetchFailure, IdentitySelector, ImportIdentity, SourceAccessError, invalid},
};
use flclash_contracts::{
    config::ProfileSummary,
    model::{AppError, ProfileId, ProfileRevision, RequestId},
    wire::ProfileWriteReply,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefreshStatus {
    Updated,
    Unchanged,
    Expired,
    Failed,
    Skipped,
    Deferred,
    Superseded,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshOutcome {
    pub index: usize,
    pub profile_id: ProfileId,
    pub status: RefreshStatus,
    pub profile: Option<ProfileSummary>,
    pub cached_hash: Option<String>,
    pub cached_revision: Option<ProfileRevision>,
    pub error: Option<AppError>,
}

impl RefreshOutcome {
    fn new(
        index: usize,
        id: &ProfileId,
        status: RefreshStatus,
        metadata: Option<ProfileMetadata>,
        error: Option<AppError>,
    ) -> Self {
        let (profile, cached_hash, cached_revision) =
            metadata.map_or((None, None, None), |entry| {
                (
                    Some(entry.summary),
                    entry.cached_hash,
                    entry.cached_revision,
                )
            });
        Self {
            index,
            profile_id: id.clone(),
            status,
            profile,
            cached_hash,
            cached_revision,
            error,
        }
    }

    pub fn wire_reply(outcomes: Vec<Self>) -> ProfileWriteReply {
        let mut profiles = Vec::new();
        let mut issues = Vec::new();
        for outcome in outcomes {
            if let Some(profile) = outcome.profile {
                profiles.push(profile);
            }
            if let Some(error) = outcome.error {
                issues.push(error);
            }
        }
        ProfileWriteReply::Refresh { profiles, issues }
    }
}

pub enum RefreshSchedule {
    MissingEnabled,
    MissingEnabledIds(Vec<ProfileId>),
    Due,
}

#[derive(Clone, Copy)]
enum RefreshMode<'a> {
    Manual,
    MissingEnabled(&'a dyn Fn() -> bool),
    Due(&'a dyn Fn() -> bool),
}

impl RefreshMode<'_> {
    fn active(self) -> bool {
        match self {
            Self::Manual => true,
            Self::MissingEnabled(active) | Self::Due(active) => active(),
        }
    }
}

struct RefreshAttempt {
    generation: i64,
    remote: RemoteSubscription,
}

enum Claim {
    Accepted(RefreshAttempt),
    Missing,
    Skipped,
    Busy,
}

pub enum SubscriptionIdentityChange<'a> {
    Paste(&'a str),
    File(&'a dyn Fn() -> Result<ImportIdentity, SourceAccessError>),
}

pub struct SubscriptionRepair<'a> {
    pub id: &'a ProfileId,
    pub expected: &'a ProfileRevision,
    pub url: Option<&'a str>,
    pub identity: Option<SubscriptionIdentityChange<'a>>,
}

impl ProfileStore {
    pub fn repair_subscription(
        &self,
        request_id: RequestId,
        repair: SubscriptionRepair<'_>,
        authorize: impl Fn() -> Result<(), AppError>,
    ) -> Result<ProfileSummary, AppError> {
        let SubscriptionRepair { id, expected, url, identity } = repair;
        if url.is_none() && identity.is_none() {
            return Err(profile_error(invalid("remoteConnection"), id));
        }
        let number = profile_number(id)?;
        let intent = match &identity {
            None => ("keep", None),
            Some(SubscriptionIdentityChange::Paste(secret)) => ("paste", Some(*secret)),
            Some(SubscriptionIdentityChange::File(_)) => ("file", None),
        };
        authorize()?;
        let batch = RequestBatch::bind(self, request_id, &("repairSubscription/v1", id, expected, url, intent))?;
        let base = match self.read(|db| {
            if let Some(reply) = batch.result(db, 0)? {
                return Ok(Err(reply));
            }
            verify_repair_target(db, id, number, expected).map(Ok)
        })? {
            Ok(base) => base,
            Err(reply) => return Ok(reply),
        };
        let mut proposed = base.clone();
        if let Some(url) = url {
            proposed.url = unwrap_subscription_link(url.trim()).map_err(|error| profile_error(error, id))?.into_owned();
            proposed.authentication = None;
        }
        if identity.is_some() {
            proposed.age_credential = None;
        }
        let select = || match &identity {
            Some(SubscriptionIdentityChange::Paste(secret)) => Ok(ImportIdentity::New(Zeroizing::new((*secret).to_owned()))),
            Some(SubscriptionIdentityChange::File(select)) => select(),
            None => Err(SourceAccessError::PermissionDenied),
        };
        let (protected, auth) = self.protect_remote(proposed).map_err(|error| profile_error(error, id))?;
        let (mut candidate, age) = self.fetch_import(&protected, identity.as_ref().map(|_| &select as IdentitySelector<'_>))
            .map_err(|failure| profile_error(failure.error, id))?;
        if identity.is_some() && candidate.cache.credential.is_none() {
            return Err(profile_error(invalid("subscriptionPlaintext"), id));
        }
        let (reply, committed) = self.write(|tx| {
            authorize()?;
            if let Some(reply) = batch.result(tx, 0)? {
                return Ok((reply, false));
            }
            let current = verify_repair_target(tx, id, number, expected)?;
            if current.url != base.url || current.age_credential != base.age_credential
                || current.authentication != base.authentication
            {
                return Err(profile_error(conflict("remoteConnection"), id));
            }
            let remote = candidate.remote.as_mut().ok_or_else(storage_error)?;
            remote.auto_update = current.auto_update;
            remote.interval = current.interval;
            write_remote_settings(tx, id, number, remote, true)?;
            let generation = db(tx.query_row(
                "UPDATE profiles SET last_attempt = ?1 WHERE id = ?2 RETURNING refresh_attempt",
                params![now(), number], |row| row.get(0),
            ))?;
            let outcome = finish_refresh(tx, 0, id, number, generation, Ok(candidate))?;
            let reply = outcome.profile.ok_or_else(storage_error)?;
            batch.save(tx, 0, &reply)?;
            Ok((reply, true))
        })?;
        if committed {
            for credential in [auth, age].into_iter().flatten() {
                credential.retain();
            }
        }
        Ok(reply)
    }

    /// Refresh explicit sources. An empty list refreshes all remote profiles.
    pub fn refresh(&self, ids: Vec<ProfileId>) -> Result<Vec<RefreshOutcome>, AppError> {
        let ids = if ids.is_empty() {
            self.refresh_ids(RefreshMode::Manual)?
        } else {
            ids
        };
        self.refresh_many(ids, RefreshMode::Manual, None, None)
    }

    pub fn refresh_request(
        &self,
        request: RequestId,
        ids: Vec<ProfileId>,
    ) -> Result<Vec<RefreshOutcome>, AppError> {
        self.refresh_request_selecting_identity(request, ids, None)
    }

    pub fn refresh_request_selecting_identity(
        &self,
        request: RequestId,
        ids: Vec<ProfileId>,
        select: Option<&dyn Fn(usize) -> Result<ImportIdentity, SourceAccessError>>,
    ) -> Result<Vec<RefreshOutcome>, AppError> {
        let batch = RequestBatch::bind(self, request, &("refresh/v1", &ids))?;
        let ids = if ids.is_empty() {
            batch.refresh_targets(self, self.refresh_ids(RefreshMode::Manual)?)?
        } else {
            ids
        };
        self.refresh_many(ids, RefreshMode::Manual, Some(&batch), select)
    }

    /// Schedule on a blocking worker after the host finishes attaching.
    pub fn refresh_missing_enabled(&self) -> Result<Vec<RefreshOutcome>, AppError> {
        self.collect_scheduled(RefreshSchedule::MissingEnabled)
    }

    /// Schedule on each host poll. A failure leaves the source due at the next poll.
    pub fn refresh_due(&self) -> Result<Vec<RefreshOutcome>, AppError> {
        self.collect_scheduled(RefreshSchedule::Due)
    }

    fn collect_scheduled(
        &self,
        schedule: RefreshSchedule,
    ) -> Result<Vec<RefreshOutcome>, AppError> {
        let mut outcomes = Vec::new();
        self.refresh_scheduled(schedule, &|| true, |mut result| {
            if result.status == RefreshStatus::Deferred {
                result.status = RefreshStatus::Skipped;
            }
            outcomes.push(result);
            Ok(())
        })?;
        Ok(outcomes)
    }

    pub fn refresh_scheduled(
        &self,
        schedule: RefreshSchedule,
        active: &dyn Fn() -> bool,
        mut completed: impl FnMut(RefreshOutcome) -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        let mode = match schedule {
            RefreshSchedule::MissingEnabled | RefreshSchedule::MissingEnabledIds(_) => {
                RefreshMode::MissingEnabled(active)
            }
            RefreshSchedule::Due => RefreshMode::Due(active),
        };
        let ids = match schedule {
            RefreshSchedule::MissingEnabledIds(ids) => ids,
            _ => self.refresh_ids(mode)?,
        };
        let mut worker = None;
        for (index, id) in ids.iter().enumerate() {
            if !active() {
                break;
            }
            completed(self.refresh_one(index, id, mode, None, &mut worker, None)?)?;
        }
        Ok(())
    }

    fn refresh_ids(&self, mode: RefreshMode<'_>) -> Result<Vec<ProfileId>, AppError> {
        let filter = match mode {
            RefreshMode::Manual => "",
            RefreshMode::MissingEnabled(_) => "
                AND enabled_order IS NOT NULL AND NOT EXISTS (
                    SELECT 1 FROM profile_cache WHERE profile_id = p.id
                )",
            RefreshMode::Due(_) => "
                AND auto_update = 1 AND (last_success IS NULL OR last_success <= ?2 - interval_seconds)",
        };
        let sql =
            format!("SELECT id FROM profiles AS p WHERE kind = ?1 {filter} ORDER BY position, id");
        self.read(|conn| {
            let bindings = [SourceKind::Remote as i64, now()];
            let bindings = if matches!(mode, RefreshMode::Due(_)) {
                &bindings[..]
            } else {
                &bindings[..1]
            };
            all_rows(conn, &sql, rusqlite::params_from_iter(bindings), |row| {
                Ok(ProfileId(row.get::<_, i64>(0)?.to_string()))
            })
        })
    }

    fn refresh_many(
        &self,
        ids: Vec<ProfileId>,
        mode: RefreshMode<'_>,
        request: Option<&RequestBatch>,
        select: Option<&dyn Fn(usize) -> Result<ImportIdentity, SourceAccessError>>,
    ) -> Result<Vec<RefreshOutcome>, AppError> {
        let mut completed: HashMap<ProfileId, RefreshOutcome> = HashMap::new();
        let mut outcomes = Vec::with_capacity(ids.len());
        let mut worker = None;
        for (index, id) in ids.into_iter().enumerate() {
            let mut outcome = if let Some(previous) = completed.get(&id) {
                previous.clone()
            } else {
                let for_slot = select.map(|select| move || select(index));
                let outcome = self.refresh_one(
                    index,
                    &id,
                    mode,
                    request,
                    &mut worker,
                    for_slot.as_ref().map(|select| select as IdentitySelector),
                )?;
                completed.insert(id, outcome.clone());
                outcome
            };
            outcome.index = index;
            outcomes.push(outcome);
        }
        Ok(outcomes)
    }

    fn refresh_one(
        &self,
        index: usize,
        id: &ProfileId,
        mode: RefreshMode<'_>,
        request: Option<&RequestBatch>,
        worker: &mut Option<RefreshWorker>,
        select: Option<IdentitySelector<'_>>,
    ) -> Result<RefreshOutcome, AppError> {
        let number = match profile_number(id) {
            Ok(number) => number,
            Err(error) => {
                return Ok(RefreshOutcome::new(
                    index,
                    id,
                    RefreshStatus::Failed,
                    None,
                    Some(error),
                ));
            }
        };
        let work = self.write(|tx| {
            if !mode.active() {
                return Ok(Err(RefreshOutcome::new(
                    index,
                    id,
                    RefreshStatus::Skipped,
                    None,
                    None,
                )));
            }
            if let Some(batch) = request
                && let Some(saved) = batch.result(tx, index)?
            {
                return Ok(Err(saved));
            }
            if worker.is_none() {
                if let Some(batch) = request
                    && self
                        .refresh_workers
                        .is_live(batch.refresh_owner(tx)?.as_deref())?
                {
                    return Ok(Err(RefreshOutcome::new(
                        index,
                        id,
                        RefreshStatus::Deferred,
                        metadata(tx, number)?,
                        Some(profile_error(conflict("refresh"), id)),
                    )));
                }
                let claim = self.refresh_workers.start()?;
                if let Some(batch) = request {
                    batch.set_refresh_owner(tx, claim.name())?;
                }
                *worker = Some(claim);
            }
            let owner = worker.as_ref().ok_or_else(storage_error)?.name();
            match claim_refresh(tx, number, mode, &self.refresh_workers, owner)? {
                Claim::Accepted(attempt) => Ok(Ok(attempt)),
                Claim::Missing => Ok(Err(RefreshOutcome::new(
                    index,
                    id,
                    RefreshStatus::Failed,
                    None,
                    Some(missing_profile(id)),
                ))),
                Claim::Busy => Ok(Err(RefreshOutcome::new(
                    index,
                    id,
                    RefreshStatus::Deferred,
                    metadata(tx, number)?,
                    None,
                ))),
                Claim::Skipped => {
                    let entry = metadata(tx, number)?;
                    let skipped =
                        RefreshOutcome::new(index, id, RefreshStatus::Skipped, entry, None);
                    if let Some(batch) = request {
                        batch.save(tx, index, &skipped)?;
                    }
                    Ok(Err(skipped))
                }
            }
        })?;
        let attempt = match work {
            Ok(attempt) => attempt,
            Err(outcome) => return Ok(outcome),
        };
        let (candidate, pending) = match self.fetch_import(&attempt.remote, select) {
            Ok((candidate, pending)) => (Ok(candidate), pending),
            Err(error) => (Err(error), None),
        };
        let (outcome, retained) = self.write(|tx| {
            // Admit the completed download only after acquiring the SQLite writer.
            if !mode.active() {
                db(tx.execute(
                    "UPDATE profiles SET refresh_owner = NULL WHERE id = ?1 AND refresh_attempt = ?2",
                    params![number, attempt.generation],
                ))?;
                return Ok((RefreshOutcome::new(index, id, RefreshStatus::Skipped, None, None), false));
            }
            if let Some(batch) = request
                && let Some(saved) = batch.result(tx, index)?
            {
                return Ok((saved, false));
            }
            let outcome = finish_refresh(tx, index, id, number, attempt.generation, candidate)?;
            let retained = matches!(
                outcome.status,
                RefreshStatus::Updated | RefreshStatus::Unchanged
            );
            if retained && let Some(batch) = request {
                batch.save(tx, index, &outcome)?;
            }
            Ok((outcome, retained))
        })?;
        if retained && let Some(entry) = pending {
            entry.retain();
        }
        Ok(outcome)
    }
}

fn verify_repair_target(
    connection: &Connection, id: &ProfileId, number: i64, expected: &ProfileRevision,
) -> Result<RemoteSubscription, AppError> {
    let current = metadata(connection, number)?.ok_or_else(|| missing_profile(id))?;
    if &current.summary.draft_revision != expected {
        return Err(profile_error(conflict("remoteConnection"), id));
    }
    let sql = format!("SELECT {REMOTE_FIELDS} FROM profiles WHERE id = ?1");
    db(connection.query_row(&sql, [number], remote_row))?
        .ok_or_else(|| profile_error(invalid("remote"), id))
}

fn claim_refresh(
    tx: &Transaction<'_>,
    id: i64,
    mode: RefreshMode<'_>,
    workers: &RefreshWorkers,
    owner: &str,
) -> Result<Claim, AppError> {
    let sql = format!(
        "SELECT {REMOTE_FIELDS}, refresh_attempt, refresh_owner, last_success, enabled_order
        FROM profiles WHERE id = ?1"
    );
    let destination = db(tx
        .query_row(&sql, [id], |row| {
            Ok((
                remote_row(row)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<i64>>(7)?,
                row.get::<_, Option<i64>>(8)?,
            ))
        })
        .optional())?;
    let Some((remote, generation, previous_owner, last_success, enabled_order)) = destination
    else {
        return Ok(Claim::Missing);
    };
    let Some(remote) = remote else {
        return Ok(Claim::Skipped);
    };
    let timestamp = now();
    let eligible = match mode {
        RefreshMode::Manual => true,
        RefreshMode::MissingEnabled(_) => {
            enabled_order.is_some()
                && !db(tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM profile_cache WHERE profile_id = ?1)",
                    [id],
                    |row| row.get::<_, bool>(0),
                ))?
        }
        RefreshMode::Due(_) => {
            remote.auto_update
                && last_success.is_none_or(|last| {
                    last.saturating_add(remote.interval.as_secs() as i64) <= timestamp
                })
        }
    };
    if !eligible {
        return Ok(Claim::Skipped);
    }
    let previous_live = workers.is_live(previous_owner.as_deref())?;
    if previous_live && !matches!(mode, RefreshMode::Manual) {
        return Ok(Claim::Busy);
    }
    let generation = generation.checked_add(1).ok_or_else(storage_error)?;
    db(tx.execute(
        "UPDATE profiles SET refresh_attempt = ?1, last_attempt = ?2, refresh_owner = ?3 WHERE id = ?4",
        params![generation, timestamp, owner, id],
    ))?;
    Ok(Claim::Accepted(RefreshAttempt { generation, remote }))
}

fn finish_refresh(
    tx: &Transaction<'_>,
    index: usize,
    id: &ProfileId,
    number: i64,
    generation: i64,
    candidate: Result<Candidate, FetchFailure>,
) -> Result<RefreshOutcome, AppError> {
    let current: Option<i64> = db(tx
        .query_row(
            "SELECT refresh_attempt FROM profiles WHERE id = ?1",
            [number],
            |row| row.get(0),
        )
        .optional())?;
    let before = metadata(tx, number)?;
    if current != Some(generation) {
        return Ok(RefreshOutcome::new(
            index,
            id,
            RefreshStatus::Superseded,
            before,
            Some(profile_error(conflict("refresh"), id)),
        ));
    }
    let (status, error) = match candidate {
        Ok(candidate) => {
            let before = before.ok_or_else(storage_error)?;
            let credential: Option<String> = db(tx
                .query_row(
                    "SELECT credential FROM current_profile_cache WHERE profile_id = ?1",
                    [number],
                    |row| row.get(0),
                )
                .optional())?
            .flatten();
            let used_credential = candidate
                .cache
                .credential
                .as_ref()
                .map(json_encode)
                .transpose()?;
            let unchanged = before.cached_hash.as_ref() == Some(&candidate.cache.hash)
                && credential == used_credential;
            if !unchanged {
                let previous = before
                    .cached_revision
                    .as_ref()
                    .map_or("0", |revision| revision.0.as_str());
                let revision = decimal_number(previous)
                    .and_then(|value| value.checked_add(1))
                    .ok_or_else(storage_error)?;
                put_cache(tx, number, revision, &candidate.cache)?;
            }
            db(tx.execute(
                "UPDATE profiles SET last_success = ?1, usage = ?2, last_error = NULL,
                    age_credential = ?4, refresh_owner = NULL WHERE id = ?3",
                params![
                    now(),
                    candidate.usage.map(|usage| usage.to_string()),
                    number,
                    candidate
                        .remote
                        .as_ref()
                        .and_then(|remote| remote.age_credential.as_ref())
                        .map(json_encode)
                        .transpose()?
                ],
            ))?;
            (
                if unchanged {
                    RefreshStatus::Unchanged
                } else {
                    RefreshStatus::Updated
                },
                None,
            )
        }
        Err(failure) => {
            let error = profile_error(failure.error, id);
            let status = if error.field.as_deref() == Some("expire") {
                RefreshStatus::Expired
            } else {
                RefreshStatus::Failed
            };
            db(tx.execute(
                "UPDATE profiles SET last_error = ?1, refresh_owner = NULL, usage = coalesce(?2, usage)
                 WHERE id = ?3",
                params![
                    json_encode(&error)?,
                    failure.usage.map(|usage| usage.to_string()),
                    number,
                ],
            ))?;
            (status, Some(error))
        }
    };
    let entry = metadata(tx, number)?;
    Ok(RefreshOutcome::new(index, id, status, entry, error))
}
