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
    records::{ConnectionNetwork, RecordRange, RecordRow, RecordsPage, RecordsQuery},
    runtime::{
        AppEvent, AppSnapshot, BRIDGE_VERSION, CoreReply, HostReceipt, PermissionCapability,
        RuntimeDetail, validate_bridge_version,
    },
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

pub use crate::model::UpdateOfferId;

pub const SNAPSHOT_COMMAND: &str = "app_snapshot";
pub const READ_COMMAND: &str = "app_read";
pub const WRITE_COMMAND: &str = "app_write";

pub fn decode_snapshot(payload: Value) -> Result<AppSnapshot, AppError> {
    decode_versioned(payload)
}

pub fn decode_event(payload: Value) -> Result<AppEvent, AppError> {
    decode_versioned(payload)
}

fn decode_versioned<T: DeserializeOwned>(mut payload: Value) -> Result<T, AppError> {
    let version = payload
        .get("version")
        .and_then(Value::as_f64)
        .filter(|version| (0.0..=f64::from(u16::MAX)).contains(version) && version.fract() == 0.0)
        .ok_or_else(|| AppError::new(ErrorCode::ValidationFailed))?;
    validate_bridge_version(version as u16)?;
    payload["version"] = Value::from(BRIDGE_VERSION);
    serde_json::from_value(payload).map_err(|_| AppError::new(ErrorCode::ValidationFailed))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReadRequest {
    Runtime { query: RuntimeQuery },
    Profiles { query: ProfileQuery },
    Editor { query: EditorQuery },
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

uuid_string!(EditorDocumentId);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum EditorQuery {
    MatchingBracket {
        document: EditorDocumentId,
        version: u32,
        generation: u32,
        offset: u32,
    },
    Folds {
        document: EditorDocumentId,
        version: u32,
        generation: u32,
        first_line: u32,
        line_count: u16,
        tab_size: u8,
    },
    Guides {
        document: EditorDocumentId,
        version: u32,
        generation: u32,
        first_line: u32,
        line_count: u16,
        tab_size: u8,
    },
    WordCompletions {
        document: EditorDocumentId,
        version: u32,
        generation: u32,
        prefix: String,
    },
    SameText {
        document: EditorDocumentId,
        version: u32,
        generation: u32,
        start: u32,
        end: u32,
        text: String,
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
    Editor { action: EditorAction },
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
    StartWithSystemProxy {},
    RetryWithPort {
        port: u16,
        #[serde(rename = "systemProxy")]
        system_proxy: bool,
    },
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
    SaveRuleProviderFile {
        target: crate::config::RuleProviderFileTarget,
        grant: FileGrant,
    },
    PreviewScript {
        id: ProfileId,
        expected: ProfileRevision,
        grant: FileGrant,
        content: String,
    },
    SaveScript {
        id: ProfileId,
        expected: ProfileRevision,
        #[serde(rename = "scriptRevision", skip_serializing_if = "Option::is_none")]
        script_revision: Option<ProfileRevision>,
        grant: FileGrant,
    },
    PreviewSavedScript {
        id: ProfileId,
        expected: ProfileRevision,
        #[serde(rename = "scriptRevision")]
        script_revision: ProfileRevision,
        content: String,
    },
    SetEnabled {
        ids: Vec<ProfileId>,
    },
    Apply {
        expected: ProfileRevision,
        revision: ProfileRevision,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum EditorAction {
    Open {
        id: ProfileId,
        expected: ProfileRevision,
    },
    Replace {
        document: EditorDocumentId,
        version: u32,
        start: u32,
        end: u32,
        text: String,
    },
    Release {
        document: EditorDocumentId,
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
    OpenPermission {
        capability: PermissionCapability,
    },
    ScanQr {},
    SelectFile {},
    SelectRuleProviderFile {
        target: crate::config::RuleProviderFileTarget,
    },
    SelectScriptFile {
        #[serde(rename = "saveFor", skip_serializing_if = "Option::is_none")]
        save_for: Option<ProfileId>,
    },
    PrepareClearData {},
    ConfirmClearData {
        token: ClearDataToken,
    },
    Exit {},
}

uuid_string!(ClearDataToken);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClearDataChallenge {
    /// The host issues this token for one confirmation and enforces expiry.
    pub token: ClearDataToken,
    pub expires_in_seconds: u16,
}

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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReadReply {
    Runtime { detail: RuntimeDetail },
    Profiles { reply: ProfileReadReply },
    Editor { reply: EditorReadReply },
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
pub enum EditorReadReply {
    MatchingBracket {
        document: EditorDocumentId,
        version: u32,
        generation: u32,
        offset: Option<u32>,
    },
    Folds {
        document: EditorDocumentId,
        version: u32,
        generation: u32,
        folds: Vec<EditorFold>,
    },
    Guides {
        document: EditorDocumentId,
        version: u32,
        generation: u32,
        guides: Vec<EditorGuide>,
    },
    WordCompletions {
        document: EditorDocumentId,
        version: u32,
        generation: u32,
        words: Vec<String>,
    },
    SameText {
        document: EditorDocumentId,
        version: u32,
        generation: u32,
        same: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditorFold {
    pub start_line: u32,
    pub end_line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditorGuide {
    pub start_line: u32,
    pub end_line: u32,
    pub indent_level: u32,
    pub leading_spaces: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RecordReadReply {
    Page {
        page: RecordsPage,
    },
    Detail {
        row: RecordRow,
        #[serde(skip_serializing_if = "Option::is_none")]
        network: Option<ConnectionNetwork>,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WriteReply {
    Runtime { reply: RuntimeWriteReply },
    Profiles { reply: ProfileWriteReply },
    Editor { reply: EditorWriteReply },
    Settings { reply: SettingsWriteReply },
    Records { reply: RecordWriteReply },
    Backup { reply: BackupReply },
    Native { reply: NativeReply },
    Update { reply: UpdateReply },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SettingsWriteReply {
    Save { receipt: ApplyReceipt },
    ConfirmReconnect { receipt: ApplyReceipt },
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
    PreviewScript {
        id: ProfileId,
        expected: ProfileRevision,
        content: ScriptPreviewContent,
    },
    SaveScript {
        id: ProfileId,
        expected: ProfileRevision,
        #[serde(rename = "scriptRevision")]
        script_revision: ProfileRevision,
    },
    PreviewSavedScript {
        id: ProfileId,
        expected: ProfileRevision,
        #[serde(rename = "scriptRevision")]
        script_revision: ProfileRevision,
        content: ScriptPreviewContent,
    },
    SetEnabled {
        list: ProfileList,
    },
    Apply {
        receipt: ApplyReceipt,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct ScriptPreviewContent(pub String);

impl std::fmt::Debug for ScriptPreviewContent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ScriptPreviewContent(..)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum EditorWriteReply {
    Opened {
        document: EditorDocumentId,
        version: u32,
    },
    Replaced {
        document: EditorDocumentId,
        version: u32,
    },
    Released {
        document: EditorDocumentId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RecordWriteReply {
    Closed { id: String },
    ClosedAll {},
    DnsCleared {},
    ExportLogs { destination: FileGrant, rows: u32 },
    LogExportCancelled {},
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
    ClearDataPrepared {
        challenge: ClearDataChallenge,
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
    Installed {
        offer_id: UpdateOfferId,
        verified_version: String,
    },
}
