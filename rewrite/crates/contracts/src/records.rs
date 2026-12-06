use crate::model::{ByteCount, NodeRef, ProfileId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordsQuery {
    pub feed: RecordFeed,
    pub filters: RecordsFilters,
    pub sort: RecordsSort,
    pub cursor: Option<String>,
    pub limit: u16,
    #[serde(rename = "includeRuleOptions", skip_serializing_if = "Option::is_none")]
    pub include_rule_options: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RecordFeed {
    Recent,
    Active,
    Dns,
    Logs,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordsFilters {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub application_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outbound: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<ConnectionNetwork>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<RecordRange>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RecordsSort {
    Newest,
    Oldest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordRange {
    pub from: String,
    pub until: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordsPage {
    pub cursor: Option<String>,
    pub rows: Vec<RecordRow>,
    pub completeness: FeedCompleteness,
    #[serde(rename = "ruleOptions", skip_serializing_if = "Option::is_none")]
    pub rule_options: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FeedCompleteness {
    Complete,
    Partial,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionNetwork {
    Tcp,
    Udp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionOutcome {
    Routing,
    Dialing,
    Connected,
    Rejected,
    RouteFailed,
    DialFailed,
    RelayFailed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "camelCase", deny_unknown_fields)]
pub enum ConnectionDns {
    Resolved {
        #[schemars(with = "Vec<String>")]
        answers: Vec<std::net::IpAddr>,
    },
    NoAnswer,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionDiagnostic {
    pub outcome: ConnectionOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outbound: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns: Option<ConnectionDns>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordRouteHop {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_id: Option<ProfileId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RecordRow {
    Connection {
        id: String,
        observed_at: String,
        destination: String,
        application_id: Option<String>,
        node: Option<NodeRef>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        chains: Vec<RecordRouteHop>,
        #[serde(skip_serializing_if = "Option::is_none")]
        rule: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        rule_payload: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        diagnostic: Option<ConnectionDiagnostic>,
        active: bool,
        uploaded: ByteCount,
        downloaded: ByteCount,
    },
    Dns {
        id: String,
        observed_at: String,
        domain: String,
        initiator: Option<String>,
        answers: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        upstream: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ttl_seconds: Option<u32>,
    },
    Log {
        id: String,
        observed_at: String,
        level: LogLevel,
        redacted_message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LogLevel {
    Debug,
    Info,
    Warning,
    Error,
}
