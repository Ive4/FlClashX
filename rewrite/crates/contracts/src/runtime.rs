use crate::{
    config::ApplyReceipt,
    model::{
        AppError, ByteCount, ErrorCode, GroupOrNode, GroupRef, Mode, NodeRef, ProfileId,
        ProfileRevision, RequestId, Sequence, SessionId,
    },
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const BRIDGE_VERSION: u16 = 1;
pub const RUNTIME_EVENT: &str = "flclash://runtime-v1";

pub fn validate_bridge_version(version: u16) -> Result<(), AppError> {
    if version == BRIDGE_VERSION {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::VersionConflict))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppSnapshot {
    pub version: u16,
    pub cursor: EventCursor,
    pub state: RuntimeState,
    pub capabilities: Capabilities,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventCursor {
    pub session_id: SessionId,
    pub sequence: Sequence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorDecision {
    Ignore,
    Apply,
    Resnapshot,
}

impl EventCursor {
    pub fn apply(&mut self, frame: &AppEvent) -> CursorDecision {
        if frame.cursor.session_id != self.session_id || frame.cursor.sequence <= self.sequence {
            return CursorDecision::Ignore;
        }

        if validate_bridge_version(frame.version).is_err()
            || frame.previous_sequence != self.sequence
            || !frame.cursor.sequence.follows(&self.sequence)
        {
            return CursorDecision::Resnapshot;
        }

        self.sequence = frame.cursor.sequence.clone();
        CursorDecision::Apply
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppEvent {
    pub version: u16,
    pub cursor: EventCursor,
    pub previous_sequence: Sequence,
    pub delta: RuntimeDelta,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RuntimeDelta {
    Phase { phase: RuntimePhase },
    Core { core: CoreSnapshot },
    Takeover { takeover: TakeoverState },
    Config { config: ActiveConfig },
    Traffic { traffic: TrafficSummary },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeState {
    pub phase: RuntimePhase,
    pub core: CoreSnapshot,
    pub takeover: TakeoverState,
    pub config: ActiveConfig,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RuntimePhase {
    Stopped {},
    Starting {},
    AwaitingPermission { capability: PermissionCapability },
    Running {},
    Stopping {},
    Suspended {},
    Failed { error: AppError },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PermissionCapability {
    SystemProxy,
    Tun,
    Vpn,
    QrCameraImport,
    BackgroundControls,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CoreSnapshot {
    pub status: CoreStatus,
    pub mode: Mode,
    pub running_revision: Option<ProfileRevision>,
    pub selected_nodes: Vec<NodeRef>,
    pub node_count: u32,
    pub traffic: TrafficSummary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CoreStatus {
    Stopped,
    Starting,
    Ready,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TakeoverState {
    pub local_listener: TakeoverStatus,
    pub system_proxy: TakeoverStatus,
    pub tun: TakeoverStatus,
    pub vpn: TakeoverStatus,
    pub vpn_http_proxy: TakeoverStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TakeoverStatus {
    Off,
    Applying,
    On,
    Failed,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActiveConfig {
    pub primary_profile: Option<ProfileId>,
    pub active_source_ids: Vec<ProfileId>,
    pub saved_revision: Option<ProfileRevision>,
    pub running_revision: Option<ProfileRevision>,
    pub latest_apply: Option<ApplyReceipt>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrafficSummary {
    pub upload_bytes: ByteCount,
    pub download_bytes: ByteCount,
    pub upload_rate: ByteCount,
    pub download_rate: ByteCount,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Capabilities {
    pub desktop_app_routes: bool,
    pub system_proxy: bool,
    pub tun: bool,
    pub managed_per_app_vpn: bool,
    pub android_package_lists: bool,
    pub qr_image_import: bool,
    pub qr_camera_import: bool,
    pub background_controls: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeDetail {
    pub state: RuntimeState,
    pub groups: Vec<NodeGroup>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeGroup {
    pub group: GroupRef,
    pub nodes: Vec<NodeSummary>,
    pub selected: Option<NodeRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeSummary {
    pub node: NodeRef,
    pub delay_ms: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostReceipt {
    pub request_id: RequestId,
    pub disposition: IntentDisposition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum IntentDisposition {
    Applied,
    Coalesced,
    Superseded,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CoreReply {
    Accepted {},
    Delay {
        target: GroupOrNode,
        samples: Vec<NodeSummary>,
    },
}
