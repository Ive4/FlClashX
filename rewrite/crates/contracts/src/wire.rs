use crate::{
    backup::{
        BackupLocation, ConflictPolicy, ExportReceipt, RestorePreview, RestoreReceipt,
        RestoreRequest, RestoreScope,
    },
    config::{
        ApplyReceipt, ImportItem, ImportResult, ProfileDetail, ProfileDraft, ProfileList,
        ProfilePreview, ProfileSummary, SettingsPatch, SettingsState,
    },
    model::{
        AppError, ErrorCode, FileGrant, GroupOrNode, Mode, NodeRef, ProfileId, ProfileRevision,
        RequestId, uuid_string,
    },
    records::{RecordRange, RecordRow, RecordsPage, RecordsQuery},
    runtime::{
        AppEvent, AppSnapshot, BRIDGE_VERSION, CoreReply, HostReceipt, PermissionCapability,
        RuntimeDetail,
    },
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

pub const SNAPSHOT_COMMAND: &str = "app_snapshot";
pub const READ_COMMAND: &str = "app_read";
pub const WRITE_COMMAND: &str = "app_write";

pub fn decode_snapshot(payload: Value) -> Result<AppSnapshot, AppError> {
    decode_versioned(payload)
}

pub fn decode_event(payload: Value) -> Result<AppEvent, AppError> {
    decode_versioned(payload)
}

fn decode_versioned<T: DeserializeOwned>(payload: Value) -> Result<T, AppError> {
    match payload.get("version").and_then(Value::as_u64) {
        Some(version) if version == u64::from(BRIDGE_VERSION) => {
            serde_json::from_value(payload).map_err(|_| AppError::new(ErrorCode::ValidationFailed))
        }
        Some(_) => Err(AppError::new(ErrorCode::VersionConflict)),
        None => Err(AppError::new(ErrorCode::ValidationFailed)),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReadRequest {
    Runtime { query: RuntimeQuery },
    Profiles { query: ProfileQuery },
    Settings { query: SettingsQuery },
    Records { query: RecordQuery },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RuntimeQuery {
    Detail {},
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ProfileQuery {
    List {},
    Detail {
        id: ProfileId,
    },
    Preview {
        id: ProfileId,
        revision: ProfileRevision,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SettingsQuery {
    Get {},
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RecordQuery {
    Page { query: RecordsQuery },
    Detail { id: String },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WriteRequest {
    pub request_id: RequestId,
    pub action: WriteAction,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WriteAction {
    Runtime { action: RuntimeAction },
    Profiles { action: ProfileAction },
    Settings { action: SettingsAction },
    Records { action: RecordAction },
    Backup { action: BackupAction },
    Native { action: NativeAction },
    Update { action: UpdateAction },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RuntimeAction {
    SetConnection { running: bool },
    SetMode { mode: Mode },
    SelectNode { node: NodeRef },
    TestDelay { target: GroupOrNode },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ProfileAction {
    Import {
        items: Vec<ImportItem>,
    },
    Refresh {
        ids: Vec<ProfileId>,
    },
    SaveDraft {
        id: ProfileId,
        expected: ProfileRevision,
        draft: ProfileDraft,
    },
    SetEnabled {
        ids: Vec<ProfileId>,
    },
    Apply {
        expected: ProfileRevision,
        revision: ProfileRevision,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SettingsAction {
    Save {
        patch: Box<SettingsPatch>,
        expected: ProfileRevision,
    },
    ConfirmReconnect {
        revision: ProfileRevision,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RecordAction {
    Close { id: String },
    CloseAll {},
    ClearDns {},
    ExportLogs { range: RecordRange },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum BackupAction {
    Preview {
        source: BackupLocation,
        scope: RestoreScope,
        policy: ConflictPolicy,
    },
    Restore {
        request: RestoreRequest,
    },
    Export {
        destination: BackupLocation,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum NativeAction {
    OpenPermission { capability: PermissionCapability },
    ScanQr {},
    SelectFile {},
    ConfirmClearData { token: ClearDataToken },
    Exit {},
}

uuid_string!(ClearDataToken);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum UpdateAction {
    Check { channel: UpdateChannel },
    Install { offer_id: UpdateOfferId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum UpdateChannel {
    Stable,
    Preview,
}

uuid_string!(UpdateOfferId);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReadReply {
    Runtime { detail: RuntimeDetail },
    Profiles { reply: ProfileReadReply },
    Settings { settings: SettingsState },
    Records { reply: RecordReadReply },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ProfileReadReply {
    List { list: ProfileList },
    Detail { detail: ProfileDetail },
    Preview { preview: ProfilePreview },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RecordReadReply {
    Page { page: RecordsPage },
    Detail { row: RecordRow },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WriteReply {
    Runtime { reply: RuntimeWriteReply },
    Profiles { reply: ProfileWriteReply },
    Settings { receipt: ApplyReceipt },
    Records { reply: RecordWriteReply },
    Backup { reply: BackupReply },
    Native { reply: NativeReply },
    Update { reply: UpdateReply },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RuntimeWriteReply {
    Host { receipt: HostReceipt },
    Core { reply: CoreReply },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ProfileWriteReply {
    Import {
        results: Vec<ImportResult>,
    },
    Refresh {
        profiles: Vec<ProfileSummary>,
        issues: Vec<AppError>,
    },
    SaveDraft {
        profile: ProfileSummary,
    },
    SetEnabled {
        list: ProfileList,
    },
    Apply {
        receipt: ApplyReceipt,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RecordWriteReply {
    Ack {},
    ExportLogs { destination: FileGrant, rows: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum BackupReply {
    Preview { preview: RestorePreview },
    Restore { receipt: RestoreReceipt },
    Export { receipt: ExportReceipt },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum NativeReply {
    Permission {
        capability: PermissionCapability,
        granted: bool,
    },
    Qr {
        content: Option<String>,
    },
    File {
        grant: Option<FileGrant>,
    },
    Ack {
        receipt: HostReceipt,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum UpdateReply {
    Current {},
    Available {
        offer_id: UpdateOfferId,
        version: String,
    },
    Progress {
        offer_id: UpdateOfferId,
        percent: u8,
    },
    Installed {
        offer_id: UpdateOfferId,
        verified_version: String,
    },
}
