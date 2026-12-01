use crate::{
    ProfileStore,
    profiles::{conflict, db, unsupported_authored_resource},
    sources::{SourceAccessError, check_size, invalid, is_age},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use flclash_contracts::{
    config::{ConfigFormat, ProfileDraft, ResourceKind, ResourceRef, RuleProviderFileTarget},
    model::{AppError, CredentialRef, ErrorCode, ProfileId, ProviderRef},
};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::IpAddr;
use zeroize::Zeroizing;

pub const MAX_RULE_PROVIDER_FILE_BYTES: usize = 1024 * 1024;
pub const MAX_RULE_PROVIDER_INPUT_BYTES: usize = 2 * MAX_RULE_PROVIDER_FILE_BYTES;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RuleProviderFile {
    provider: String,
    #[serde(flatten)]
    payload: RuleProviderPayload,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum RuleProviderPayload {
    Encrypted { age: EncryptedRuleProviderFile },
    Plain { text: String },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct EncryptedRuleProviderFile {
    encoded: String,
    credential: CredentialRef,
}

pub(crate) fn install_schema(tx: &Transaction<'_>) -> Result<(), AppError> {
    db(tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS rule_provider_credentials (reference TEXT PRIMARY KEY)",
    ))
}

impl ProfileStore {
    pub(crate) fn prepare_rule_provider_file(
        &self,
        content: &str,
        provider: &str,
        bytes: Zeroizing<Vec<u8>>,
        identity: Option<(&CredentialRef, &str)>,
    ) -> Result<RuleProviderFile, AppError> {
        let payload = if is_age(&bytes) {
            if bytes.len() > MAX_RULE_PROVIDER_INPUT_BYTES {
                return Err(invalid("ruleProviderFile"));
            }
            let (credential, identity) = identity.ok_or_else(age_identity_error)?;
            let decrypted = self.codec.decrypt_age(&bytes, identity)?;
            self.compile_rule_provider(content, provider, rule_provider_text(&decrypted)?)?;
            // Journal the reference before writing to the vault so a crash can leave a retryable cleanup.
            self.write(|tx| {
                db(tx.execute(
                    "INSERT INTO rule_provider_credentials (reference) VALUES (?1)",
                    [credential.0.to_string()],
                ))?;
                Ok(())
            })?;
            RuleProviderPayload::Encrypted {
                age: EncryptedRuleProviderFile {
                    encoded: STANDARD.encode(&bytes),
                    credential: credential.clone(),
                },
            }
        } else {
            let text = rule_provider_text(&bytes)?;
            self.compile_rule_provider(content, provider, text)?;
            RuleProviderPayload::Plain {
                text: text.to_owned(),
            }
        };
        Ok(RuleProviderFile {
            provider: provider.to_owned(),
            payload,
        })
    }

    pub(crate) fn store_rule_provider_identity(
        &self,
        tx: &Transaction<'_>,
        file: &RuleProviderFile,
        identity: Option<&str>,
    ) -> Result<(), AppError> {
        let RuleProviderPayload::Encrypted { age } = &file.payload else {
            return Ok(());
        };
        let reserved = db(tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM rule_provider_credentials WHERE reference = ?1)",
            [age.credential.0.to_string()],
            |row| row.get::<_, bool>(0),
        ))?;
        if !reserved {
            return Err(conflict("ageCredential"));
        }
        self.io
            .store_credential_at(&age.credential, identity.ok_or_else(age_identity_error)?)
            .map_err(|error| error.app_error("ageCredential"))
    }

    pub(crate) fn collect_rule_provider_identities(&self) {
        let _ = self.write(|tx| {
            let has_entries = db(tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM rule_provider_credentials)",
                [],
                |row| row.get::<_, bool>(0),
            ))?;
            if !has_entries {
                return Ok(());
            }
            let mut query = db(tx.prepare(
                "WITH referenced AS (
                    SELECT json_extract(d.rule_provider_file, '$.age.credential') AS reference
                    FROM profiles AS p JOIN profile_drafts AS d ON p.id = d.profile_id
                    WHERE d.revision = p.effective_draft_revision OR d.revision = (
                        SELECT max(revision) FROM profile_drafts WHERE profile_id = p.id
                    )
                    UNION
                    SELECT json_extract(draft_rule_provider_file, '$.age.credential')
                    FROM profile_applied_sources
                 )
                 SELECT reference FROM rule_provider_credentials
                 EXCEPT SELECT reference FROM referenced",
            ))?;
            let orphaned = db(query.query_map([], |row| row.get(0)))?;
            let orphaned = db(orphaned.collect::<rusqlite::Result<Vec<String>>>())?;
            for reference in orphaned {
                let id = serde_json::from_value(Value::String(reference.clone()))
                    .map_err(|_| crate::profiles::storage_error())?;
                if self.io.remove_credential(&id).is_ok() {
                    db(tx.execute(
                        "DELETE FROM rule_provider_credentials WHERE reference = ?1",
                        [reference],
                    ))?;
                }
            }
            Ok(())
        });
    }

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
        match &file.payload {
            RuleProviderPayload::Plain { text } => {
                self.compile_rule_provider(content, &file.provider, text)
            }
            RuleProviderPayload::Encrypted { age } => {
                if age.encoded.len() > MAX_RULE_PROVIDER_INPUT_BYTES.div_ceil(3) * 4 {
                    return Err(invalid("ruleProviderFile"));
                }
                let ciphertext = STANDARD
                    .decode(&age.encoded)
                    .map_err(|_| invalid("ruleProviderFile"))?;
                if ciphertext.len() > MAX_RULE_PROVIDER_INPUT_BYTES || !is_age(&ciphertext) {
                    return Err(invalid("ruleProviderFile"));
                }
                let identity = self
                    .io
                    .age_identity(&age.credential)
                    .map_err(|error| error.app_error("ageCredential"))?;
                let plaintext = self.codec.decrypt_age(&ciphertext, &identity)?;
                self.compile_rule_provider(content, &file.provider, rule_provider_text(&plaintext)?)
            }
        }
    }

    fn compile_rule_provider(
        &self,
        content: &str,
        provider: &str,
        text: &str,
    ) -> Result<String, AppError> {
        if text.len() > MAX_RULE_PROVIDER_FILE_BYTES {
            return Err(invalid("ruleProviderFile"));
        }
        let payload: Vec<_> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect();
        if payload.is_empty() || payload.iter().any(|line| !valid_cidr(line)) {
            return Err(invalid("ruleProviderFile"));
        }
        self.inline_rule_provider(content, provider, payload)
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

fn rule_provider_text(bytes: &[u8]) -> Result<&str, AppError> {
    std::str::from_utf8(bytes).map_err(|_| invalid("ruleProviderFile"))
}

fn age_identity_error() -> AppError {
    SourceAccessError::PermissionDenied.app_error("ageCredential")
}
