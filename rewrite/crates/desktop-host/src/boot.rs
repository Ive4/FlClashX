use async_trait::async_trait;
use flclash_contracts::model::{Sequence, SessionId};
use flclash_contracts::{
    config::ProfileInputs,
    model::{AppError, ByteCount, Mode},
    ports::{TakeoverIntent, TakeoverRequirements},
    runtime::{
        ActiveConfig, AppSnapshot, BRIDGE_VERSION, Capabilities, CoreObservation, CoreStatus,
        EventCursor, PermissionCapability, RuntimePhase, RuntimeState, TakeoverState,
        TakeoverStatus, TrafficSummary,
    },
};

pub struct BootConfig {
    pub primary: ProfileInputs,
    pub last_known_good: Option<ProfileInputs>,
    pub safe_mode: bool,
    pub takeover: TakeoverRequirements,
    pub capabilities: Capabilities,
}

#[async_trait]
pub trait PermissionPort: Send + Sync {
    /// This probe may be dropped on a newer intent. Platform writes belong to TakeoverPort.
    async fn authorize(&self, intent: &TakeoverIntent) -> Result<(), AppError>;
}

pub(crate) fn snapshot(config: &BootConfig, session_id: SessionId) -> AppSnapshot {
    let mut snapshot = AppSnapshot {
        version: BRIDGE_VERSION,
        cursor: EventCursor {
            session_id,
            sequence: Sequence("0".into()),
        },
        state: RuntimeState {
            phase: RuntimePhase::Stopped {},
            core: stopped_core(),
            takeover: off(),
            config: ActiveConfig {
                primary_profile: config.primary.enabled_ids.first().cloned(),
                active_source_ids: Vec::new(),
                saved_revision: Some(config.primary.base_revision.clone()),
                running_revision: None,
                latest_apply: None,
            },
            update: None,
        },
        capabilities: config.capabilities.clone(),
    };
    if config.safe_mode {
        disable_takeover(&mut snapshot.capabilities);
    }
    snapshot
}

pub(crate) fn disable_takeover(capabilities: &mut Capabilities) {
    capabilities.system_proxy = false;
    capabilities.tun = false;
    capabilities.managed_per_app_vpn = false;
}

pub(crate) fn stopped_core() -> CoreObservation {
    let zero = ByteCount("0".into());
    CoreObservation {
        status: CoreStatus::Stopped,
        mode: Mode::Rule,
        selected_nodes: Vec::new(),
        node_count: 0,
        traffic: TrafficSummary {
            upload_bytes: zero.clone(),
            download_bytes: zero.clone(),
            upload_rate: zero.clone(),
            download_rate: zero,
        },
    }
}

pub(crate) fn off() -> TakeoverState {
    TakeoverState {
        local_listener: TakeoverStatus::Off,
        system_proxy: TakeoverStatus::Off,
        tun: TakeoverStatus::Off,
        vpn: TakeoverStatus::Off,
        vpn_http_proxy: TakeoverStatus::Off,
    }
}

pub(crate) fn permission(desired: TakeoverRequirements) -> Option<PermissionCapability> {
    match desired {
        TakeoverRequirements { vpn: true, .. }
        | TakeoverRequirements {
            vpn_http_proxy: true,
            ..
        } => Some(PermissionCapability::Vpn),
        TakeoverRequirements { tun: true, .. } => Some(PermissionCapability::Tun),
        TakeoverRequirements {
            system_proxy: true, ..
        } => Some(PermissionCapability::SystemProxy),
        _ => None,
    }
}
