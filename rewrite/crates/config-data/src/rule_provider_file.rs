use crate::{ProfileStore, profiles::unsupported_authored_resource, sources::check_size};
use flclash_contracts::{
    config::{ConfigFormat, ProfileDraft, ResourceKind, ResourceRef, RuleProviderFileTarget},
    model::{AppError, ErrorCode, ProfileId, ProviderRef},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::IpAddr;

pub const MAX_RULE_PROVIDER_FILE_BYTES: usize = 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RuleProviderFile {
    pub(crate) provider: String,
    pub(crate) text: String,
}

impl ProfileStore {
    pub fn check_rule_provider_file_target(
        &self,
        target: &RuleProviderFileTarget,
    ) -> Result<ProfileDraft, AppError> {
        let detail = self.detail(&target.id)?;
        if detail.summary.draft_revision != target.expected {
            return Err(crate::profiles::conflict("expected"));
        }
        if detail.draft.format != ConfigFormat::Yaml
            || detail.draft.content.is_empty()
            || detail
                .issues
                .iter()
                .any(|issue| issue.field.as_deref() == Some("ageCredential"))
        {
            return Err(unsupported());
        }
        self.inline_rule_provider(&detail.draft.content, &target.provider, Vec::new())?;
        Ok(detail.draft)
    }

    fn inline_rule_provider(
        &self,
        content: &str,
        provider: &str,
        payload: Vec<&str>,
    ) -> Result<String, AppError> {
        if provider.trim().is_empty() || provider.len() > 128 {
            return Err(crate::sources::invalid("provider"));
        }
        let mut document = self.codec.parse_yaml(content).map_err(|_| unsupported())?;
        let mapping = document
            .get_mut("rule-providers")
            .and_then(|providers| providers.get_mut(provider))
            .and_then(Value::as_object_mut)
            .ok_or_else(unsupported)?;
        if mapping.get("type").and_then(Value::as_str) != Some("file")
            || mapping.get("format").and_then(Value::as_str) != Some("text")
            || mapping.get("behavior").and_then(Value::as_str) != Some("ipcidr")
            || !mapping
                .get("path")
                .and_then(Value::as_str)
                .is_some_and(|path| !path.is_empty())
            || mapping
                .keys()
                .any(|key| !matches!(key.as_str(), "type" | "format" | "behavior" | "path"))
        {
            return Err(unsupported());
        }
        mapping.remove("path");
        mapping.insert("type".into(), json!("inline"));
        mapping.insert("payload".into(), json!(payload));
        if unsupported_authored_resource(&document, false).is_some() {
            return Err(unsupported());
        }
        let compiled = serde_json::to_string(&document).map_err(|_| unsupported())?;
        check_size(compiled.len())?;
        Ok(compiled)
    }

    pub(crate) fn materialize_rule_provider_file(
        &self,
        content: &str,
        file: &RuleProviderFile,
    ) -> Result<String, AppError> {
        let payload: Vec<_> = file
            .text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect();
        if file.text.len() > MAX_RULE_PROVIDER_FILE_BYTES
            || payload.is_empty()
            || payload.iter().any(|line| !valid_cidr(line))
        {
            return Err(crate::sources::invalid("ruleProviderFile"));
        }
        self.inline_rule_provider(content, &file.provider, payload)
    }
}

impl RuleProviderFile {
    pub(crate) fn reference(&self, id: &ProfileId) -> ResourceRef {
        ResourceRef {
            kind: ResourceKind::RuleProvider,
            provider: ProviderRef {
                source_id: id.clone(),
                name: self.provider.clone(),
            },
        }
    }
}

fn valid_cidr(value: &str) -> bool {
    let Some((address, prefix)) = value.split_once('/') else {
        return false;
    };
    if !prefix.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let (Ok(address), Ok(prefix)) = (address.parse::<IpAddr>(), prefix.parse::<u8>()) else {
        return false;
    };
    prefix <= if address.is_ipv4() { 32 } else { 128 }
}

fn unsupported() -> AppError {
    AppError {
        field: Some("ruleProviderFile".into()),
        ..AppError::new(ErrorCode::UnsupportedConfig)
    }
}
