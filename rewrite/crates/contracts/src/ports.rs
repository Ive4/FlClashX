use crate::{
    config::{ApplyReceipt, ProfileInputs},
    model::{AppError, ProfileId, ProfileRevision, Sequence, SessionId},
    runtime::{ActiveConfig, CoreSnapshot, TakeoverState},
};
use async_trait::async_trait;

pub struct PreparedConfig {
    pub revision: ProfileRevision,
    pub primary_profile: ProfileId,
    pub active_source_ids: Vec<ProfileId>,
    pub match_fallback_source: Option<ProfileId>,
    pub compiled_content: String,
    pub issues: Vec<AppError>,
}

#[async_trait]
pub trait CorePort: Send + Sync {
    async fn prepare(&self, inputs: ProfileInputs) -> Result<PreparedConfig, AppError>;
    async fn activate(
        &self,
        expected: Option<ProfileRevision>,
        candidate: PreparedConfig,
    ) -> Result<ApplyReceipt, AppError>;
    async fn snapshot(&self) -> Result<CoreSnapshot, AppError>;
    async fn archive_recent_connections(&self, _owner_pid: u32, _config: &ActiveConfig) {}
}

pub struct TakeoverIntent {
    pub session_id: SessionId,
    pub sequence: Sequence,
    pub desired: TakeoverRequirements,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct TakeoverRequirements {
    pub local_listener: bool,
    pub system_proxy: bool,
    pub tun: bool,
    pub vpn: bool,
    pub vpn_http_proxy: bool,
}

pub struct TakeoverReport {
    pub session_id: SessionId,
    pub sequence: Sequence,
    pub status: TakeoverState,
    pub issues: Vec<AppError>,
}

#[async_trait]
pub trait TakeoverPort: Send + Sync {
    async fn reconcile(&self, intent: TakeoverIntent) -> Result<TakeoverReport, AppError>;
}
