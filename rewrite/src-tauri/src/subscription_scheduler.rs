use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use flclash_config_data::{ProfileStore, RefreshSchedule, RefreshStatus};
use flclash_contracts::model::ProfileId;
use flclash_desktop_host::DesktopHost;
use tokio::{sync::mpsc, task::JoinHandle, time::Instant};

const POLL_INTERVAL: Duration = Duration::from_secs(20 * 60);
const CLAIM_RECHECK: Duration = Duration::from_secs(5);

pub(crate) struct SubscriptionScheduler {
    migrated: mpsc::UnboundedSender<Vec<ProfileId>>,
    stopped: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl SubscriptionScheduler {
    pub(crate) fn start(store: Arc<ProfileStore>, host: DesktopHost) -> Self {
        let (migrated, mut migrations) = mpsc::unbounded_channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let active = {
            let stopped = stopped.clone();
            let host = host.clone();
            move || !stopped.load(Ordering::Acquire) && host.allows_background_refresh()
        };
        let mut next_poll = Instant::now() + POLL_INTERVAL;
        let task = tokio::spawn(async move {
            let mut schedule = RefreshSchedule::MissingEnabled;
            let mut deferred = HashSet::new();
            let mut recheck = Instant::now();
            while active() {
                let periodic = matches!(schedule, RefreshSchedule::Due);
                let store = store.clone();
                let host = host.clone();
                let active = active.clone();
                let pass = tokio::task::spawn_blocking(move || {
                    let mut busy = Vec::new();
                    store.refresh_scheduled(schedule, &active, |outcome| {
                        if !periodic && outcome.status == RefreshStatus::Deferred {
                            busy.push(outcome.profile_id);
                        }
                        if outcome.status == RefreshStatus::Updated && active() {
                            host.publish_saved_profile_revision(
                                store.profile_config_revisions()?.0,
                            );
                        }
                        Ok(())
                    })?;
                    Ok::<_, flclash_contracts::model::AppError>(busy)
                })
                .await;
                match pass {
                    Ok(Ok(busy)) => {
                        if deferred.is_empty() {
                            recheck = Instant::now() + CLAIM_RECHECK;
                        }
                        deferred.extend(busy);
                    }
                    Ok(Err(error)) => eprintln!("Subscription refresh failed: {:?}", error.code),
                    Err(_) => eprintln!("Subscription refresh worker interrupted"),
                }
                if periodic {
                    next_poll = Instant::now() + POLL_INTERVAL;
                }
                schedule = tokio::select! {
                    _ = tokio::time::sleep_until(next_poll) => RefreshSchedule::Due,
                    _ = tokio::time::sleep_until(recheck), if !deferred.is_empty() => {
                        RefreshSchedule::MissingEnabledIds(deferred.drain().collect())
                    }
                    ids = migrations.recv() => match ids {
                        Some(ids) => RefreshSchedule::MissingEnabledIds(ids),
                        None => break,
                    }
                };
            }
        });
        Self {
            migrated,
            stopped,
            task,
        }
    }

    pub(crate) fn recover_migrated(&self, ids: &[ProfileId]) {
        if !ids.is_empty() {
            let _ = self.migrated.send(ids.to_vec());
        }
    }

    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.task.abort();
    }
}

impl Drop for SubscriptionScheduler {
    fn drop(&mut self) {
        self.stop();
    }
}
