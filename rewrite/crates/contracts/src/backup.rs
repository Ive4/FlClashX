use crate::model::{AppError, FileGrant, ProfileId, ProfileRevision, RequestId, uuid_string};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BackupLocation {
    LocalFile { grant: FileGrant },
    CloudAccount { account_id: CloudAccountId },
}

uuid_string!(CloudAccountId);
uuid_string!(RestorePreviewId);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SnippetProvider {
    Github,
    Gitee,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnippetBackup {
    pub id: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnippetAccount {
    pub id: CloudAccountId,
    pub provider: SnippetProvider,
    pub login: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnippetAuthorization {
    pub id: RequestId,
    pub provider: SnippetProvider,
    pub user_code: String,
    pub retry_after_ms: u32,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct SnippetSecret(pub String);

impl std::fmt::Debug for SnippetSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SnippetSecret(..)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnippetUploadReceipt {
    pub account: CloudAccountId,
    pub backup: SnippetBackup,
    pub written_profiles: u32,
    pub issues: Vec<AppError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebDavAccount {
    pub id: CloudAccountId,
    pub base_url: String,
    pub file_name: String,
    pub username: String,
    pub has_password: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebDavAccountInput {
    pub expected: Option<CloudAccountId>,
    pub base_url: String,
    pub file_name: String,
    pub username: String,
    pub password: Option<String>,
}

impl std::fmt::Debug for WebDavAccountInput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("WebDavAccountInput(..)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WebDavFile {
    pub etag: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreRequest {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_unverified_subscription_tls: bool,
    pub scope: RestoreScope,
    pub policy: ConflictPolicy,
    pub application_rule_sync_mode: ApplicationRuleSyncMode,
    pub preview_id: RestorePreviewId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreScope {
    pub profiles: bool,
    pub settings: bool,
    pub application_rules: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ConflictPolicy {
    KeepExisting,
    ReplaceExisting,
    KeepBoth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ApplicationRuleSyncMode {
    /// Merge same-platform rules. A local rule takes precedence on conflict.
    Merge,
    LocalOnly,
    /// Keep valid local rules if the cloud backup lacks a matching platform.
    CloudOnly,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestorePreview {
    pub preview_id: RestorePreviewId,
    pub scope: RestoreScope,
    pub policy: ConflictPolicy,
    pub compatible_profile_ids: Vec<ProfileId>,
    pub available_rule_sync_modes: Vec<ApplicationRuleSyncMode>,
    pub retained_destination_rules: u32,
    pub issues: Vec<AppError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreReceipt {
    pub preview_id: RestorePreviewId,
    pub saved_revision: ProfileRevision,
    pub restored_profile_ids: Vec<ProfileId>,
    pub issues: Vec<AppError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportReceipt {
    pub destination: BackupLocation,
    pub written_profiles: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<AppError>,
}
