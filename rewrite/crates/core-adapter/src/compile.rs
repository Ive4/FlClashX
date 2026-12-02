use crate::CoreRpc;
use flclash_contracts::{
    config::{ApplicationRoute, ProfileInputs, SettingsOverrides},
    model::{AppError, ErrorCode, ProfileId},
    ports::PreparedConfig,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BuildReply {
    document: Value,
    active_source_ids: Vec<ProfileId>,
    match_fallback_source: Option<ProfileId>,
    issues: Vec<AppError>,
}

pub(crate) async fn prepare(
    rpc: &impl CoreRpc,
    inputs: ProfileInputs,
    provider_user_agent: Option<&str>,
) -> Result<PreparedConfig, AppError> {
    let Some(primary_profile) = inputs.enabled_ids.first().cloned() else {
        return Err(error(ErrorCode::ValidationFailed, "enabledIds"));
    };
    let enabled: HashSet<_> = inputs.enabled_ids.iter().collect();
    if enabled.len() != inputs.enabled_ids.len() {
        return Err(error(ErrorCode::ValidationFailed, "enabledIds"));
    }
    if !matches!(
        inputs.application_rules.default_route,
        ApplicationRoute::Profile {}
    ) || inputs
        .application_rules
        .rules
        .iter()
        .any(|rule| !matches!(rule.route, ApplicationRoute::Profile {}))
    {
        return Err(error(ErrorCode::UnsupportedConfig, "applicationRules"));
    }

    let selected = inputs
        .sources
        .iter()
        .filter(|source| enabled.contains(&source.id));
    let mut seen = HashSet::new();
    let mut sources = Vec::new();
    for source in selected {
        if !seen.insert(&source.id) {
            return Err(error(ErrorCode::ValidationFailed, "sources"));
        }
        sources.push(json!({"id":source.id,"yaml":source.content,"format":source.format}));
    }
    let mut issues: Vec<_> = inputs
        .enabled_ids
        .iter()
        .filter(|id| !seen.contains(id))
        .map(|id| AppError {
            profile_id: Some(id.clone()),
            ..error(ErrorCode::ValidationFailed, "sources")
        })
        .collect();
    if sources.is_empty() {
        return Err(issues.remove(0));
    }

    let mut overrides = overrides(inputs.overrides)?;
    if let Some(agent) = provider_user_agent {
        overrides["global-ua"] = agent.into();
    }
    let reply = rpc
        .call(
            "buildProfile",
            json!({"rewrite":{"sources":sources,"overrides":overrides}}),
        )
        .await
        .map_err(AppError::from)?;
    let reply: BuildReply = serde_json::from_value(reply)
        .map_err(|_| error(ErrorCode::NetworkUnavailable, "buildProfile"))?;
    if !reply.document.is_object() || reply.active_source_ids.is_empty() {
        return Err(error(ErrorCode::NetworkUnavailable, "buildProfile"));
    }
    issues.extend(reply.issues);
    Ok(PreparedConfig {
        revision: inputs.base_revision,
        primary_profile,
        active_source_ids: reply.active_source_ids,
        match_fallback_source: reply.match_fallback_source,
        compiled_content: reply.document.to_string(),
        issues,
    })
}

fn overrides(settings: SettingsOverrides) -> Result<Value, AppError> {
    if settings.authentication.is_some() {
        return Err(error(
            ErrorCode::UnsupportedConfig,
            "overrides.authentication",
        ));
    }
    let mut patch = json!({
        "mode":settings.mode,
        "ipv6":settings.ipv6,
        "allow-lan":settings.allow_lan,
        "mixed-port":settings.mixed_port
    });
    if let Some(dns) = settings.dns {
        if !dns.servers.is_empty() {
            patch["dns"] = json!({"nameserver":dns.servers});
        }
        let mut hosts = serde_json::Map::new();
        for host in dns.hosts {
            if hosts.insert(host.domain, json!(host.addresses)).is_some() {
                return Err(error(ErrorCode::ValidationFailed, "overrides.dns.hosts"));
            }
        }
        if !hosts.is_empty() {
            patch["hosts"] = Value::Object(hosts);
        }
    }
    Ok(patch)
}

pub(crate) fn error(code: ErrorCode, field: &str) -> AppError {
    AppError {
        field: Some(field.into()),
        ..AppError::new(code)
    }
}
