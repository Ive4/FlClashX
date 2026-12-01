use crate::{CoreRpc, RpcError};
use flclash_contracts::{
    model::{AppError, ErrorCode, GroupOrNode, GroupRef, NodeRef, ProfileId},
    runtime::{ActiveConfig, CoreReply, CoreSnapshot, CoreStatus, NodeGroup, NodeSummary},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU16,
    slice,
};

/// Nodes on the host's current Core connection and applied configuration.
/// The host checks the lease again before publishing a reply.
pub struct CoreNodes<'a> {
    rpc: &'a dyn CoreRpc,
    config: &'a ActiveConfig,
}

impl<'a> CoreNodes<'a> {
    pub fn new(rpc: &'a dyn CoreRpc, config: &'a ActiveConfig) -> Self {
        Self { rpc, config }
    }

    pub async fn read_groups(&self) -> Result<Vec<NodeGroup>, AppError> {
        self.check_revision().await?;
        if self.config.running_revision.is_none() {
            return Ok(Vec::new());
        }
        let proxies = self.proxies().await?;
        self.check_revision().await?;
        proxies.groups(&self.config.active_source_ids)
    }

    /// The host serializes this write with activation and other selections.
    pub async fn select_node(&self, node: NodeRef) -> Result<CoreReply, AppError> {
        let proxies = self.running_proxies().await?;
        let group = proxies.find_group(&node.group, &self.config.active_source_ids)?;
        let member = group.member(&node.name)?;
        if !matches!(
            group.proxy.kind.as_str(),
            "Selector" | "URLTest" | "Fallback"
        ) {
            return Err(invalid_target());
        }

        let reply = self
            .rpc
            .call(
                "changeProxyVerified",
                json!({"group-name":group.proxy.name,"proxy-name":member.name}),
            )
            .await;
        self.check_revision().await?;
        let reply: ChangeReply = decode(reply?)?;
        if !reply.message.is_empty() {
            return Err(invalid_target());
        }
        Ok(CoreReply::NodeSelected { node })
    }

    pub async fn test_delay(&self, target: GroupOrNode) -> Result<CoreReply, AppError> {
        let reference = match &target {
            GroupOrNode::Group { group } => group,
            GroupOrNode::Node { node } => &node.group,
        };
        let proxies = self.running_proxies().await?;
        let group = proxies.find_group(reference, &self.config.active_source_ids)?;
        let members = match &target {
            GroupOrNode::Group { .. } => group.members.as_slice(),
            GroupOrNode::Node { node } => slice::from_ref(group.member(&node.name)?),
        };
        if members.is_empty() {
            return Err(invalid_target());
        }
        if members.iter().all(|member| member.ambiguous) {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        let url = group.proxy.test_url.as_deref().unwrap_or("");
        let mut samples = Vec::new();
        for member in members {
            if member.ambiguous {
                continue;
            }
            let name = member.name;
            // A zero request timeout leaves the configured probe budget to Core.
            let reply = self
                .rpc
                .call(
                    "testGroupMemberDelay",
                    json!({"group-name":group.proxy.name,"proxy-name":name,"test-url":url,"timeout":0}),
                )
                .await?;
            self.check_revision().await?;
            if let Some(delay_ms) = measured_delay(reply, name, url)? {
                samples.push(NodeSummary {
                    node: group.node_ref(member),
                    delay_ms: Some(delay_ms),
                });
            }
        }
        if samples.is_empty() {
            return Err(AppError {
                retryable: true,
                ..AppError::new(ErrorCode::NetworkUnavailable)
            });
        }
        Ok(CoreReply::Delay { target, samples })
    }

    async fn check_revision(&self) -> Result<(), AppError> {
        let reply = self.rpc.call("getConfigSnapshot", Value::Null).await?;
        if reply.get("runningRevision").is_none() {
            return Err(RpcError::Protocol.into());
        }
        let snapshot: CoreSnapshot = decode(reply)?;
        if snapshot.running_revision != self.config.running_revision {
            return Err(AppError::new(ErrorCode::VersionConflict));
        }
        if snapshot.running_revision.is_some() && snapshot.observation.status != CoreStatus::Ready {
            return Err(AppError::new(ErrorCode::StaleSession));
        }
        Ok(())
    }

    async fn running_proxies(&self) -> Result<Proxies, AppError> {
        if self.config.running_revision.is_none() {
            return Err(AppError::new(ErrorCode::StaleSession));
        }
        self.check_revision().await?;
        let proxies = self.proxies().await?;
        self.check_revision().await?;
        Ok(proxies)
    }

    async fn proxies(&self) -> Result<Proxies, AppError> {
        Ok(decode(self.rpc.call("getProxies", Value::Null).await?)?)
    }
}

#[derive(Deserialize)]
struct Proxies {
    all: Vec<String>,
    proxies: HashMap<String, Proxy>,
}

impl Proxies {
    fn get(&self, name: &str) -> Result<&Proxy, RpcError> {
        self.proxies
            .get(name)
            .filter(|proxy| proxy.name == name)
            .ok_or(RpcError::Protocol)
    }

    fn groups(&self, active_sources: &[ProfileId]) -> Result<Vec<NodeGroup>, AppError> {
        let sources: HashSet<&str> = active_sources.iter().map(|id| id.0.as_str()).collect();
        let mut seen = HashSet::new();
        let mut groups = Vec::new();
        for name in &self.all {
            let proxy = self.get(name)?;
            if name == "GLOBAL" || proxy.hidden || !seen.insert(name) {
                continue;
            }
            let (source_id, label) = name
                .strip_prefix("flclash-")
                .and_then(|scoped| scoped.split_once('-'))
                .filter(|(source, label)| sources.contains(source) && !label.is_empty())
                .ok_or(RpcError::Protocol)?;
            let reference = GroupRef {
                source_id: ProfileId(source_id.into()),
                name: label.into(),
            };
            groups.push(self.project_group(proxy, &reference)?.summary());
        }
        Ok(groups)
    }

    fn find_group(
        &self,
        reference: &GroupRef,
        active_sources: &[ProfileId],
    ) -> Result<Group<'_>, AppError> {
        let name = format!("flclash-{}-{}", reference.source_id.0, reference.name);
        if reference.name.is_empty()
            || !active_sources.contains(&reference.source_id)
            || !self.all.contains(&name)
        {
            return Err(invalid_target());
        }
        let proxy = self.get(&name)?;
        if proxy.hidden {
            return Err(invalid_target());
        }
        self.project_group(proxy, reference)
    }

    fn project_group<'a>(
        &'a self,
        proxy: &'a Proxy,
        reference: &GroupRef,
    ) -> Result<Group<'a>, AppError> {
        let all = proxy.all.as_deref().ok_or(RpcError::Protocol)?;
        let prefix = format!("flclash-{}-", reference.source_id.0);
        let delays = proxy.member_delays.as_deref();
        let ambiguities = proxy.ambiguous_members.as_ref();
        if delays.is_some_and(|delays| delays.len() != all.len()) {
            return Err(RpcError::Protocol.into());
        }
        let mut members: Vec<Member<'a>> = Vec::with_capacity(all.len());
        let mut indexes = HashMap::new();
        for (index, name) in all.iter().enumerate() {
            let label = member_name(name, &prefix)?;
            if let Some(&prior) = indexes.get(label) {
                let prior: &mut Member<'_> = &mut members[prior];
                if prior.name != name {
                    return Err(AppError::new(ErrorCode::UnsupportedConfig));
                }
                if ambiguities.is_none() {
                    prior.ambiguous = true;
                    prior.delay_ms = None;
                }
                continue;
            }
            self.get(name)?;
            indexes.insert(label, members.len());
            let ambiguous = ambiguities.is_some_and(|names| names.contains(name));
            let delay_ms = if ambiguous {
                None
            } else {
                delays
                    .and_then(|delays| delays[index])
                    .map(|delay| u32::from(delay.get()))
            };
            members.push(Member {
                name,
                label,
                delay_ms,
                ambiguous,
            });
        }
        Ok(Group {
            reference: reference.clone(),
            proxy,
            members,
        })
    }
}

#[derive(Deserialize)]
struct Proxy {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    all: Option<Vec<String>>,
    now: Option<String>,
    #[serde(rename = "testUrl")]
    test_url: Option<String>,
    #[serde(rename = "memberDelays")]
    member_delays: Option<Vec<Option<NonZeroU16>>>,
    #[serde(rename = "ambiguousMembers")]
    ambiguous_members: Option<HashSet<String>>,
    #[serde(default)]
    hidden: bool,
}

impl Proxy {
    fn selectable(&self) -> bool {
        matches!(self.kind.as_str(), "Selector" | "URLTest" | "Fallback")
    }
}

struct Member<'a> {
    name: &'a str,
    label: &'a str,
    delay_ms: Option<u32>,
    ambiguous: bool,
}

struct Group<'a> {
    reference: GroupRef,
    proxy: &'a Proxy,
    members: Vec<Member<'a>>,
}

impl Group<'_> {
    fn member(&self, label: &str) -> Result<&Member<'_>, AppError> {
        let member = self
            .members
            .iter()
            .find(|member| member.label == label)
            .ok_or_else(invalid_target)?;
        if member.ambiguous {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        Ok(member)
    }

    fn node_ref(&self, member: &Member<'_>) -> NodeRef {
        NodeRef {
            group: self.reference.clone(),
            name: member.label.into(),
        }
    }

    fn summary(self) -> NodeGroup {
        let nodes: Vec<_> = self
            .members
            .iter()
            .map(|member| NodeSummary {
                node: self.node_ref(member),
                delay_ms: member.delay_ms,
            })
            .collect();
        // LoadBalance reports a representative member for API compatibility.
        let selected = self
            .proxy
            .selectable()
            .then(|| {
                self.members
                    .iter()
                    .find(|member| {
                        !member.ambiguous && self.proxy.now.as_deref() == Some(member.name)
                    })
                    .map(|member| self.node_ref(member))
            })
            .flatten();
        NodeGroup {
            group: self.reference,
            nodes,
            selected,
        }
    }
}

fn member_name<'a>(name: &'a str, prefix: &str) -> Result<&'a str, RpcError> {
    if matches!(
        name,
        "DIRECT" | "REJECT" | "REJECT-DROP" | "PASS" | "PASS-RULE" | "COMPATIBLE"
    ) {
        return Ok(name);
    }
    name.strip_prefix(prefix)
        .filter(|label| !label.is_empty())
        .ok_or(RpcError::Protocol)
}

#[derive(Deserialize)]
struct ChangeReply {
    message: String,
    #[serde(rename = "changed")]
    _changed: bool,
}

#[derive(Deserialize)]
struct DelayReply {
    url: String,
    name: String,
    value: i64,
}

fn measured_delay(reply: Value, name: &str, url: &str) -> Result<Option<u32>, RpcError> {
    if reply.is_null() {
        return Ok(None);
    }
    let reply: DelayReply = decode(reply)?;
    if reply.name != name || reply.url.is_empty() || (!url.is_empty() && reply.url != url) {
        return Err(RpcError::Protocol);
    }
    match reply.value {
        1..=65_535 => Ok(Some(reply.value as u32)),
        -1 | -2 => Ok(None),
        _ => Err(RpcError::Protocol),
    }
}

fn decode<T: DeserializeOwned>(reply: Value) -> Result<T, RpcError> {
    serde_json::from_value(reply).map_err(|_| RpcError::Protocol)
}

fn invalid_target() -> AppError {
    AppError::new(ErrorCode::ValidationFailed)
}
