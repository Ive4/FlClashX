use crate::RequestFence;
use flclash_contracts::{
    model::{AppError, ErrorCode},
    runtime::EventCursor,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct WindowToken(Uuid);

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct AttachmentCredential(Uuid);

impl AttachmentCredential {
    pub fn as_bytes(&self) -> &[u8; 16] {
        self.0.as_bytes()
    }
}

impl std::str::FromStr for AttachmentCredential {
    type Err = uuid::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse().map(Self)
    }
}

impl fmt::Debug for AttachmentCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AttachmentCredential(..)")
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachRequest {
    pub expected: WindowToken,
    /// Generate a random ID per claim and keep it private for exact retries.
    pub client_id: Uuid,
}

impl fmt::Debug for AttachRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AttachRequest")
            .field("expected", &self.expected)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachedSession {
    pub window: WindowToken,
    pub credential: AttachmentCredential,
    pub cursor: EventCursor,
    pub core_pid: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackgroundStatus {
    pub window: WindowToken,
    pub attached: bool,
    pub cursor: EventCursor,
    pub fence: RequestFence,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DetachDisposition {
    Detached,
    TrayUnavailable,
    Superseded,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DetachReceipt {
    pub disposition: DetachDisposition,
    pub status: BackgroundStatus,
}

pub(crate) struct WindowSession {
    pub(crate) token: WindowToken,
    claim: Option<WindowClaim>,
}

struct WindowClaim {
    request: AttachRequest,
    credential: AttachmentCredential,
}

impl Default for WindowSession {
    fn default() -> Self {
        Self {
            token: WindowToken(Uuid::new_v4()),
            claim: None,
        }
    }
}

impl WindowSession {
    pub(crate) fn is_attached(&self) -> bool {
        self.claim.is_some()
    }

    pub(crate) fn attach(
        &mut self,
        request: AttachRequest,
    ) -> Result<AttachmentCredential, AppError> {
        if let Some(claim) = &self.claim
            && claim.request == request
        {
            return Ok(claim.credential);
        }
        if self.is_attached() || self.token != request.expected {
            return Err(AppError::new(ErrorCode::VersionConflict));
        }
        self.token = WindowToken(Uuid::new_v4());
        let credential = AttachmentCredential(Uuid::new_v4());
        self.claim = Some(WindowClaim {
            request,
            credential,
        });
        Ok(credential)
    }

    pub(crate) fn authorizes(&self, credential: AttachmentCredential) -> bool {
        self.claim
            .as_ref()
            .is_some_and(|claim| claim.credential == credential)
    }

    pub(crate) fn detach(&mut self, token: WindowToken, tray_ready: bool) -> DetachDisposition {
        if self.token != token || !self.is_attached() {
            return DetachDisposition::Superseded;
        }
        if !tray_ready {
            return DetachDisposition::TrayUnavailable;
        }
        *self = Self::default();
        DetachDisposition::Detached
    }
}
