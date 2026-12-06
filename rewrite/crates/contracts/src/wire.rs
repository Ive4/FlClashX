use crate::{
    backup::{
        BackupLocation, ConflictPolicy, ExportReceipt, RestorePreview, RestoreReceipt,
        RestoreRequest, RestoreScope, CloudAccountId, SnippetAccount, SnippetAuthorization, SnippetBackup, SnippetProvider,
        SnippetSecret, SnippetUploadReceipt, WebDavAccount, WebDavAccountInput, WebDavFile,
    },
    config::{
        ApplyReceipt, ImportItem, ImportResult, LoginLaunchStatus, ProfileDetail, ProfileDraft, ProfileList,
        ProfilePreview, ProfileResources, ProfileSubscriptionSchedule, ProfileSummary, SettingsPatch, SettingsState,
    },
    model::{
        AppError, DurationSeconds, ErrorCode, FileGrant, GroupOrNode, GroupRef, Mode, NodeRef, ProfileId, ProfileRevision,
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
use zeroize::{Zeroize, Zeroizing};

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
    Resources {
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
    WebDav {},
    SnippetAccount { provider: SnippetProvider },
    Get {},
    ApplicationGroups {},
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
#[serde(transparent)]
pub struct ProfileImportSecret(String);

impl ProfileImportSecret {
    pub fn into_secret(mut self) -> Zeroizing<String> {
        Zeroizing::new(std::mem::take(&mut self.0))
    }
}

impl Drop for ProfileImportSecret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SubscriptionIdentityEdit {
    Paste { value: ProfileImportSecret },
    File {},
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ProfileAction {
    Import {
        items: Vec<ImportItem>,
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(rename = "ageIdentity", skip_serializing_if = "Option::is_none")]
        age_identity: Option<ProfileImportSecret>,
    },
    ImportLocalProxy {
        label: String,
        address: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        username: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        password: Option<ProfileImportSecret>,
    },
    Refresh {
        ids: Vec<ProfileId>,
    },
    RepairSubscription {
        id: ProfileId,
        expected: ProfileRevision,
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<ProfileImportSecret>,
        #[serde(skip_serializing_if = "Option::is_none")]
        identity: Option<SubscriptionIdentityEdit>,
    },
    SaveSubscriptionSchedule {
        expected: ProfileSubscriptionSchedule,
        #[serde(rename = "autoUpdate")]
        auto_update: bool,
        #[serde(rename = "intervalSeconds", skip_serializing_if = "Option::is_none")]
        interval_seconds: Option<DurationSeconds>,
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
    Reorder {
        expected: Vec<ProfileId>,
        ids: Vec<ProfileId>,
    },
    Delete {
        id: ProfileId,
        expected: ProfileRevision,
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
    SetLaunchAtLogin {
        enabled: bool,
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
        #[serde(rename = "expectedEtag", default, skip_serializing_if = "Option::is_none")]
        expected_etag: Option<String>,
    },
    ExportLocal {},
    SaveWebDav { input: WebDavAccountInput },
    RemoveWebDav { account: CloudAccountId },
    InspectWebDav { account: CloudAccountId },
    ConnectSnippet {
        provider: SnippetProvider,
        expected: Option<CloudAccountId>,
        token: SnippetSecret,
    },
    DisconnectSnippet { provider: SnippetProvider, account: CloudAccountId },
    BeginSnippetAuthorization { provider: SnippetProvider, expected: Option<CloudAccountId> },
    PollSnippetAuthorization { provider: SnippetProvider, authorization: RequestId },
    OpenSnippetAuthorization { provider: SnippetProvider, authorization: RequestId },
    CancelSnippetAuthorization { provider: SnippetProvider, authorization: RequestId },
    ListSnippets { account: CloudAccountId },
    UploadSnippet {
        account: CloudAccountId,
        target: Option<SnippetBackup>,
        password: SnippetSecret,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        merge: bool,
    },
    PreviewSnippet {
        account: CloudAccountId,
        backup: SnippetBackup,
        password: SnippetSecret,
        scope: RestoreScope,
        policy: ConflictPolicy,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum NativeAction {
    OpenPermission {
        capability: PermissionCapability,
    },
    ScanQr {},
    ScanQrImage {},
    SelectFile {},
    SelectApplication {},
    CopySubscriptionLink {
        id: ProfileId,
    },
    ShowSubscriptionQr {
        id: ProfileId,
    },
    ExportProfile {
        id: ProfileId,
        expected: ProfileRevision,
    },
    SelectRuleProviderFile {
        target: crate::config::RuleProviderFileTarget,
    },
    SelectScriptFile {
        #[serde(rename = "saveFor", skip_serializing_if = "Option::is_none")]
        save_for: Option<ProfileId>,
    },
    CheckTunPackage {},
    InstallTunPackage {},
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
    ApplicationGroups { groups: Vec<GroupRef> },
    WebDav { account: Option<WebDavAccount> },
    SnippetAccount {
        provider: SnippetProvider,
        account: Option<SnippetAccount>,
        #[serde(rename = "browserAuthorization", default, skip_serializing_if = "std::ops::Not::not")]
        browser_authorization: bool,
    },
    Records { reply: RecordReadReply },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ProfileReadReply {
    List { list: ProfileList },
    Detail { detail: ProfileDetail },
    Resources { resources: ProfileResources },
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
    SetLaunchAtLogin { status: LoginLaunchStatus },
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
    RepairSubscription {
        profile: ProfileSummary,
    },
    SaveSubscriptionSchedule {
        schedule: ProfileSubscriptionSchedule,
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
    Reorder {
        list: ProfileList,
    },
    Delete {
        id: ProfileId,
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
    ExportCancelled {},
    WebDavAccount { account: Option<WebDavAccount> },
    WebDavStatus { account: CloudAccountId, file: Option<WebDavFile> },
    SnippetAccount { provider: SnippetProvider, account: Option<SnippetAccount> },
    SnippetAuthorization { challenge: SnippetAuthorization },
    SnippetAuthorizationAck { authorization: RequestId },
    Snippets { account: CloudAccountId, backups: Vec<SnippetBackup> },
    SnippetUploaded { receipt: SnippetUploadReceipt },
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
    Application {
        #[serde(rename = "applicationId")]
        application_id: Option<String>,
    },
    SubscriptionLinkCopied {
        id: ProfileId,
    },
    SubscriptionQr {
        id: ProfileId,
        #[schemars(regex(pattern = "^iVBORw0KGgo[A-Za-z0-9+/]{1,131060}={0,2}$"))]
        png: String,
    },
    ProfileExported {
        id: ProfileId,
        saved: bool,
    },
    TunPackage {
        status: TunPackageStatus,
    },
    ClearDataPrepared {
        challenge: ClearDataChallenge,
    },
    Ack {
        receipt: HostReceipt,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TunPackageStatus {
    Missing,
    Installed,
    InstallerOpened,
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
