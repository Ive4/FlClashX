use crate::HostIntent;
use flclash_contracts::model::{AppError, ErrorCode, RequestId, SessionId};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, mem};

const WINDOW_SIZE: usize = 256;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestFence {
    pub(crate) session_id: SessionId,
    pub(crate) epoch: u64,
}

impl RequestFence {
    pub(crate) fn initial(session_id: SessionId) -> Self {
        Self {
            session_id,
            epoch: 0,
        }
    }
}

type Window<T> = HashMap<RequestId, (HostIntent, T)>;

pub(crate) struct Replay<T> {
    pub(crate) epoch: u64,
    current: Window<T>,
    previous: Window<T>,
}

impl<T: Clone> Replay<T> {
    pub(crate) fn lookup(
        &self,
        epoch: u64,
        id: &RequestId,
        intent: HostIntent,
    ) -> Result<Option<T>, AppError> {
        let current = self.current.get(id).map(|entry| (self.epoch, entry));
        let previous = || self.previous.get(id).map(|entry| (self.epoch - 1, entry));
        if let Some((original, (recorded, reply))) = current.or_else(previous) {
            if epoch != original {
                return Err(stale_fence());
            }
            if intent != *recorded {
                return Err(AppError::new(ErrorCode::ValidationFailed));
            }
            return Ok(Some(reply.clone()));
        }
        if epoch == self.epoch {
            Ok(None)
        } else {
            Err(stale_fence())
        }
    }

    pub(crate) fn record(&mut self, id: RequestId, intent: HostIntent, reply: T) {
        self.current.insert(id, (intent, reply));
        if self.current.len() == WINDOW_SIZE {
            self.previous = mem::take(&mut self.current);
            self.epoch += 1;
        }
    }
}

impl<T> Default for Replay<T> {
    fn default() -> Self {
        Self {
            epoch: 0,
            current: HashMap::new(),
            previous: HashMap::new(),
        }
    }
}

pub(crate) fn stale_fence() -> AppError {
    AppError {
        field: Some("requestFence".into()),
        ..AppError::new(ErrorCode::StaleSession)
    }
}
