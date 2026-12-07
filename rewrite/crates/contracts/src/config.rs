use crate::model::{
    AppError, ByteCount, CredentialRef, DurationSeconds, FileGrant, GroupRef, Mode, ProfileId,
    ProfileRevision, ProviderRef, UnixSeconds,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileInputs {
    pub base_revision: ProfileRevision,
    pub enabled_ids: Vec<ProfileId>,
    pub sources: Vec<ConfigSource>,
    pub overrides: SettingsOverrides,
    pub application_rules: ApplicationRules,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigSource {
    pub id: ProfileId,
    pub revision: ProfileRevision,
    pub format: ConfigFormat,
    pub content: String,
}

impl std::fmt::Debug for ConfigSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ConfigSource")
            .field("id", &self.id)
            .field("revision", &self.revision)
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ConfigFormat {
    Yaml,
    ProxyList,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ipv6: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_lan: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mixed_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns: Option<DnsOverrides>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authentication: Option<CredentialRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DnsOverrides {
    pub servers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bootstrap_servers: Vec<String>,
    pub hosts: Vec<HostOverride>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostOverride {
    pub domain: String,
    pub addresses: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplicationRules {
    pub default_route: ApplicationRoute,
    pub rules: Vec<ApplicationRule>,
}

impl Default for ApplicationRules {
    fn default() -> Self {
        Self {
            default_route: ApplicationRoute::Profile {},
            rules: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplicationRule {
    pub application: ApplicationRef,
    pub route: ApplicationRoute,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ApplicationRef {
    DesktopProgram { application_id: String },
    AndroidPackage { package_name: String },
    ManagedIosApp { bundle_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ApplicationRoute {
    Profile {},
    Direct {},
    Reject {},
    Group {
        target: GroupRouteTarget,
        fallback: ApplicationRouteFallback,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum GroupRouteTarget {
    Manual { candidate: GroupCandidate },
    Automatic { candidates: GroupCandidates },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupCandidate {
    pub group: GroupRef,
    pub node_name_filter: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "Vec<GroupCandidate>")]
pub struct GroupCandidates(#[schemars(length(min = 1))] Vec<GroupCandidate>);

impl GroupCandidates {
    pub fn as_slice(&self) -> &[GroupCandidate] {
        &self.0
    }
}

impl TryFrom<Vec<GroupCandidate>> for GroupCandidates {
    type Error = &'static str;

    fn try_from(candidates: Vec<GroupCandidate>) -> Result<Self, Self::Error> {
        if candidates.is_empty() {
            return Err("automatic app routing requires a candidate");
        }
        Ok(Self(candidates))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ApplicationRouteFallback {
    Reject,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyReceipt {
    pub saved_revision: ProfileRevision,
    pub running_revision: Option<ProfileRevision>,
    pub active_source_ids: Vec<ProfileId>,
    pub issues: Vec<AppError>,
    pub effect: ApplyEffect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ApplyEffect {
    DraftOnly,
    LiveUpdate,
    Reload,
    ReconnectRequired,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceRef {
    pub provider: ProviderRef,
    pub kind: ResourceKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleProviderFileTarget {
    pub id: ProfileId,
    pub expected: ProfileRevision,
    pub provider: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ResourceKind {
    ProxyProvider,
    RuleProvider,
    Geodata,
    Script,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileSummary {
    pub id: ProfileId,
    pub label: String,
    pub format: ConfigFormat,
    pub draft_revision: ProfileRevision,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileDraft {
    pub label: String,
    pub format: ConfigFormat,
    pub content: String,
    pub resources: Vec<ResourceRef>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileDetail {
    pub summary: ProfileSummary,
    pub draft: ProfileDraft,
    pub issues: Vec<AppError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_script_revision: Option<ProfileRevision>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileResources {
    pub id: ProfileId,
    pub files: Vec<ResourceRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_script_revision: Option<ProfileRevision>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileList {
    pub profiles: Vec<ProfileSummary>,
    pub enabled_ids: Vec<ProfileId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subscription_usage: Vec<ProfileSubscriptionUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subscription_schedules: Vec<ProfileSubscriptionSchedule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileSubscriptionSchedule {
    pub id: ProfileId,
    pub auto_update: bool,
    pub interval_seconds: DurationSeconds,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileSubscriptionUsage {
    pub id: ProfileId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota: Option<SubscriptionQuota>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<UnixSeconds>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubscriptionQuota {
    pub used: ByteCount,
    pub total: ByteCount,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfilePreview {
    pub id: ProfileId,
    pub revision: ProfileRevision,
    pub redacted_yaml: String,
    pub issues: Vec<AppError>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ImportItem {
    Url { url: String },
    Text { content: String },
    File { grant: FileGrant },
    Draft { draft: ProfileDraft },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ImportResult {
    Imported { profile: ProfileSummary },
    Failed { error: AppError },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub appearance: Option<AppearanceSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub application_rules: Option<ApplicationRules>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop: Option<DesktopSettings>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsState {
    pub revision: ProfileRevision,
    pub appearance: AppearanceSettings,
    pub network: NetworkSettings,
    pub application_rules: ApplicationRules,
    pub resources: ResourceSettings,
    pub desktop: DesktopSettings,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_shortcut_status: Option<ConnectionShortcutStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_launch_status: Option<LoginLaunchStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ConnectionShortcutStatus {
    Disabled {},
    Registered {},
    Unavailable { error: AppError },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum LoginLaunchStatus {
    Disabled {},
    Registered {},
    RequiresApproval {},
    Unavailable { error: AppError },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppearanceSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<Theme>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home_sections: Option<Vec<HomeSection>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HomeSection {
    Network,
    Profile,
    Traffic,
    Records,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NetworkSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_user_agent: Option<SubscriptionUserAgent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_user_agent_presets: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_check_certificate: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_proxy: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tun: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vpn_http_proxy: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overrides: Option<SettingsOverrides>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SubscriptionUserAgent {
    #[default]
    Default,
    Custom {
        value: String,
    },
}

impl SubscriptionUserAgent {
    pub fn header_value(&self) -> &str {
        match self {
            Self::Default => "FlClashX",
            Self::Custom { value } => value,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_update: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_connect: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_in_background: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub silent_start: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toggle_connection_shortcut: Option<String>,
}
