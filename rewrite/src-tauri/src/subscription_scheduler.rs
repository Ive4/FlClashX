use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use flclash_config_data::{ProfileStore, RefreshSchedule, RefreshStatus};
use flclash_contracts::model::ProfileId;
use flclash_desktop_host::DesktopHost;
use tokio::{
    sync::mpsc,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior},
};

const POLL_INTERVAL: Duration = Duration::from_secs(20 * 60);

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
        let mut poll = tokio::time::interval_at(Instant::now() + POLL_INTERVAL, POLL_INTERVAL);
        poll.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let task = tokio::spawn(async move {
            let mut schedule = RefreshSchedule::MissingEnabled;
            while active() {
                let store = store.clone();
                let host = host.clone();
                let active = active.clone();
                let pass = tokio::task::spawn_blocking(move || {
                    store.refresh_scheduled(schedule, &active, |outcome| {
                        if outcome.status == RefreshStatus::Updated && active() {
                            host.publish_saved_profile_revision(
                                store.profile_config_revisions()?.0,
                            );
                        }
                        Ok(())
                    })
                })
                .await;
                match pass {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => eprintln!("Subscription refresh failed: {:?}", error.code),
                    Err(_) => eprintln!("Subscription refresh worker interrupted"),
                }
                schedule = tokio::select! {
                    _ = poll.tick() => RefreshSchedule::Due,
                    ids = migrations.recv() => match ids {
                        Some(ids) => RefreshSchedule::Migrated(ids),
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
