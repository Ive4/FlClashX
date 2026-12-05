use crate::credentials::{PROXY_PASSWORD_POINTER, PendingCredential, local_proxy_content};
use crate::profiles::{Candidate, ProfileStore, RemoteSubscription, SourceKind};
use crate::subscription_userinfo::SubscriptionUserinfo;
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::{MultiGzDecoder, ZlibDecoder};
use flclash_contracts::{
    config::{ConfigFormat, ResourceRef},
    model::{AppError, CredentialRef, ErrorCode, FileGrant},
};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    time::Duration,
};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

pub const MAX_PROFILE_BYTES: usize = 128 * 1024 * 1024;
const MAX_URL_BYTES: usize = 16 * 1024;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_LABEL_CHARS: usize = 128;
pub(crate) const AGE_ARMOR_HEADER: &str = "-----BEGIN AGE ENCRYPTED FILE-----";
pub(crate) const AGE_BINARY_HEADER: &str = "age-encryption.org/v1";
const RESERVED_NAMES: &[&str] = &[
    "DIRECT",
    "REJECT",
    "REJECT-DROP",
    "COMPATIBLE",
    "PASS",
    "PASS-RULE",
    "GLOBAL",
];

pub enum ImportIdentity {
    Existing(CredentialRef),
    New(Zeroizing<String>),
}

pub(crate) type IdentitySelector<'a> = &'a dyn Fn() -> Result<ImportIdentity, SourceAccessError>;

pub trait ProfileIo: Send + Sync {
    fn download_settings(&self, url: &Url) -> Result<DownloadSettings, SourceAccessError>;
    /// Apply the timeout through body EOF and keep authorization on the original origin.
    fn download(&self, request: DownloadRequest<'_>) -> Result<Download, SourceAccessError>;
    fn open_grant(&self, grant: &FileGrant) -> Result<GrantedFile, SourceAccessError>;
    fn age_identity(
        &self,
        reference: &CredentialRef,
    ) -> Result<Zeroizing<String>, SourceAccessError>;

    /// Create a fresh, immutable entry and return after the value is durable.
    fn store_credential(&self, _value: &str) -> Result<CredentialRef, SourceAccessError> {
        Err(SourceAccessError::PermissionDenied)
    }

    fn resolve_credential(
        &self,
        _reference: &CredentialRef,
    ) -> Result<Zeroizing<String>, SourceAccessError> {
        Err(SourceAccessError::PermissionDenied)
    }

    fn store_credential_at(
        &self,
        _reference: &CredentialRef,
        _value: &str,
    ) -> Result<(), SourceAccessError> {
        Err(SourceAccessError::PermissionDenied)
    }

    fn remove_credential(&self, _reference: &CredentialRef) -> Result<(), SourceAccessError> {
        Err(SourceAccessError::PermissionDenied)
    }

    /// Best-effort cleanup of an entry allocated for an uncommitted operation.
    fn discard_credential(&self, reference: &CredentialRef) {
        let _ = self.remove_credential(reference);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceAccessError {
    PermissionDenied,
    Unavailable,
    Expired,
    Invalid,
}

impl SourceAccessError {
    pub(crate) fn app_error(self, field: &'static str) -> AppError {
        let (code, retryable) = match self {
            Self::PermissionDenied => (ErrorCode::PermissionDenied, false),
            Self::Unavailable => (ErrorCode::NetworkUnavailable, true),
            Self::Expired | Self::Invalid => (ErrorCode::ValidationFailed, false),
        };
        AppError {
            field: Some(field.into()),
            retryable,
            ..AppError::new(code)
        }
    }

    fn download_error(self) -> AppError {
        self.app_error(if self == Self::Expired {
            "expire"
        } else {
            "download"
        })
    }
}

pub struct GrantedFile {
    pub display_name: String,
    pub body: Box<dyn Read + Send>,
}

pub struct Download {
    pub body: Box<dyn Read + Send>,
    pub disposition: Option<String>,
    pub profile_title: Option<String>,
    pub subscription_userinfo: Option<String>,
}

pub struct DownloadRequest<'a> {
    pub url: &'a Url,
    pub authorization: Option<&'a str>,
    pub settings: &'a DownloadSettings,
    pub timeout: Duration,
    pub max_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubscriptionRoute {
    Direct,
    ApplicationProxy {
        port: u16,
        credential: Option<CredentialRef>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadSettings {
    pub user_agent: String,
    pub route: SubscriptionRoute,
    pub check_certificate: bool,
}

impl DownloadSettings {
    pub fn direct(user_agent: String) -> Self {
        Self {
            user_agent,
            route: SubscriptionRoute::Direct,
            check_certificate: true,
        }
    }
}

type ParseDocument = fn(&str) -> anyhow::Result<Value>;
type DecryptProfile = fn(&[u8], &str) -> anyhow::Result<Vec<u8>>;
type DecodeLinks = fn(&str) -> anyhow::Result<Vec<Value>>;

#[derive(Clone, Copy)]
pub struct ProfileCodec {
    parse_document: ParseDocument,
    decrypt_profile: DecryptProfile,
    decode_links: DecodeLinks,
}

impl ProfileCodec {
    /// Bind the host's pure profile parser and validator, age decoder, and share-link decoder.
    pub fn new(
        parse_document: ParseDocument,
        decrypt_profile: DecryptProfile,
        decode_links: DecodeLinks,
    ) -> Self {
        Self {
            parse_document,
            decrypt_profile,
            decode_links,
        }
    }

    pub(crate) fn decrypt_age(
        &self,
        bytes: &[u8],
        identity: &str,
    ) -> Result<Zeroizing<Vec<u8>>, AppError> {
        (self.decrypt_profile)(bytes, identity)
            .map(Zeroizing::new)
            .map_err(|_| SourceAccessError::PermissionDenied.app_error("ageCredential"))
    }

    pub(crate) fn parse_yaml(&self, text: &str) -> anyhow::Result<Value> {
        (self.parse_document)(text)
    }

    pub(crate) fn proxy_document(&self, text: &str) -> Result<Value, AppError> {
        let mut proxies = (self.decode_links)(text).map_err(|_| invalid("content"))?;
        if proxies.is_empty() {
            return Err(invalid("content"));
        }
        let mut used: HashSet<String> = RESERVED_NAMES.iter().map(|name| (*name).into()).collect();
        let mut next_suffix = HashMap::new();
        for proxy in &mut proxies {
            let entry = proxy.as_object_mut().ok_or_else(|| invalid("proxies"))?;
            let name = entry.get("name").and_then(Value::as_str).unwrap_or("Proxy");
            let name = clean_label(name).unwrap_or_else(|| "Proxy".into());
            let mut candidate = name.clone();
            let suffix = next_suffix.entry(name.clone()).or_insert(2);
            while !used.insert(candidate.clone()) {
                candidate = format!("{name} ({suffix})");
                *suffix += 1;
            }
            entry.insert("name".into(), Value::String(candidate));
        }
        Ok(json!({ "proxies": proxies }))
    }

    fn validated_proxy_list(&self, text: &str) -> Result<(Value, String), AppError> {
        let content = serialize_document(&self.proxy_document(text)?)?;
        let document = (self.parse_document)(&content).map_err(|_| invalid("content"))?;
        Ok((document, content))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileCounts {
    pub proxies: usize,
    pub groups: usize,
    pub rules: usize,
    pub proxy_providers: usize,
    pub rule_providers: usize,
}

impl ProfileCounts {
    pub(crate) fn from_document(document: &Value, allow_empty: bool) -> Result<Self, AppError> {
        let root = document.as_object().ok_or_else(|| invalid("content"))?;
        if root.is_empty() && !allow_empty {
            return Err(invalid("content"));
        }
        let array = |key| match root.get(key) {
            None | Some(Value::Null) => Ok(0),
            Some(Value::Array(entries)) => Ok(entries.len()),
            _ => Err(invalid(key)),
        };
        let mapping = |key| match root.get(key) {
            None | Some(Value::Null) => Ok(0),
            Some(Value::Object(entries)) => Ok(entries.len()),
            _ => Err(invalid(key)),
        };
        Ok(Self {
            proxies: array("proxies")?,
            groups: array("proxy-groups")?,
            rules: array("rules")?,
            proxy_providers: mapping("proxy-providers")?,
            rule_providers: mapping("rule-providers")?,
        })
    }
}

pub(crate) struct ValidatedSource {
    pub original: Vec<u8>,
    pub content: String,
    pub suggested_label: Option<String>,
    pub format: ConfigFormat,
    pub hash: String,
    pub counts: ProfileCounts,
    pub resources: Vec<ResourceRef>,
    pub credential: Option<CredentialRef>,
    pub proxy_password: Option<CredentialRef>,
}

impl ValidatedSource {
    pub(crate) fn age_requiring_identity(original: Vec<u8>) -> Self {
        Self {
            hash: hex::encode(Sha256::digest(&original)),
            original,
            content: String::new(),
            suggested_label: None,
            format: ConfigFormat::Yaml,
            counts: ProfileCounts::default(),
            resources: Vec::new(),
            credential: None,
            proxy_password: None,
        }
    }
}

pub(crate) struct FetchFailure {
    pub error: AppError,
    pub usage: Option<SubscriptionUserinfo>,
}

impl From<AppError> for FetchFailure {
    fn from(error: AppError) -> Self {
        Self { error, usage: None }
    }
}

impl ProfileStore {
    pub(crate) fn fetch_import(
        &self,
        remote: &RemoteSubscription,
        select: Option<IdentitySelector<'_>>,
    ) -> Result<(Candidate, Option<PendingCredential<'_>>), FetchFailure> {
        let mut url = remote_url(&remote.url)?;
        let authorization = self
            .remote_userinfo(remote, &mut url)?
            .as_deref()
            .map(|value| basic_authorization(value));
        let settings = self
            .io
            .download_settings(&url)
            .map_err(SourceAccessError::download_error)?;
        let download = self
            .io
            .download(DownloadRequest {
                url: &url,
                authorization: authorization.as_ref().map(|value| value.as_str()),
                settings: &settings,
                timeout: Duration::from_secs(20),
                max_bytes: MAX_PROFILE_BYTES,
            })
            .map_err(SourceAccessError::download_error)?;
        let usage = download
            .subscription_userinfo
            .as_deref()
            .filter(|value| value.len() <= MAX_HEADER_BYTES)
            .and_then(SubscriptionUserinfo::parse);
        if usage
            .is_some_and(|info| info.expire != 0 && info.expire <= crate::profiles::now() as u64)
        {
            return Err(FetchFailure {
                error: SourceAccessError::Expired.download_error(),
                usage,
            });
        }
        let bytes = bounded_read(download.body, SourceAccessError::Unavailable, "download")?;
        let bytes = decompress(bytes)?;
        let (cache, pending) = self.validate_with_identity(
            bytes,
            remote.age_credential.as_ref(),
            select,
            None,
            false,
            Vec::new(),
        )?;
        let mut remote = remote.clone();
        if let Some(reference) = &cache.credential {
            remote.age_credential = Some(reference.clone());
        }
        let label = cache.suggested_label.clone()
            .or_else(|| download.profile_title.as_deref().and_then(profile_title))
            .or_else(|| download.disposition.as_deref().and_then(disposition_name))
            .unwrap_or_else(|| remote.host_label());
        Ok((
            Candidate {
                label,
                kind: SourceKind::Remote,
                remote: Some(remote),
                cache,
                usage,
            },
            pending,
        ))
    }

    fn select_identity(
        &self,
        select: IdentitySelector<'_>,
    ) -> Result<(CredentialRef, Option<PendingCredential<'_>>), AppError> {
        match select().map_err(|error| error.app_error("ageCredential"))? {
            ImportIdentity::Existing(reference) => Ok((reference, None)),
            ImportIdentity::New(secret) => {
                let pending = PendingCredential::store(&*self.io, &secret, "ageCredential")?;
                Ok((pending.reference().clone(), Some(pending)))
            }
        }
    }

    pub(crate) fn validate_local_proxy(
        &self,
        template: String,
        password: Option<&mut Zeroizing<String>>,
    ) -> Result<ValidatedSource, AppError> {
        let active = password
            .map(|password| local_proxy_content(&template, password))
            .transpose()?;
        let mut document = (self.codec.parse_document)(active.as_deref().unwrap_or(&template))
            .map_err(|_| invalid("content"))?;
        if let Some(Value::String(password)) = document.pointer_mut(PROXY_PASSWORD_POINTER) {
            password.zeroize();
        }
        let counts = ProfileCounts::from_document(&document, false)?;
        let original = template.as_bytes().to_vec();
        let hash = hex::encode(Sha256::digest(&original));
        Ok(ValidatedSource {
            original,
            content: template,
            suggested_label: None,
            format: ConfigFormat::Yaml,
            hash,
            counts,
            resources: Vec::new(),
            credential: None,
            proxy_password: None,
        })
    }

    pub(crate) fn validate_source(
        &self,
        original: Vec<u8>,
        credential: Option<&CredentialRef>,
        format: Option<ConfigFormat>,
        allow_empty: bool,
        resources: Vec<ResourceRef>,
    ) -> Result<ValidatedSource, AppError> {
        self.validate_with_identity(original, credential, None, format, allow_empty, resources)
            .map(|(cache, _)| cache)
    }

    pub(crate) fn validate_with_identity(
        &self,
        original: Vec<u8>,
        credential: Option<&CredentialRef>,
        select: Option<IdentitySelector<'_>>,
        format: Option<ConfigFormat>,
        allow_empty: bool,
        resources: Vec<ResourceRef>,
    ) -> Result<(ValidatedSource, Option<PendingCredential<'_>>), AppError> {
        check_size(original.len())?;
        let mut credential = credential.cloned();
        let mut pending = None;
        let decrypted = if is_age(&original) {
            let decrypt = |reference: Option<&CredentialRef>| {
                let denied = || SourceAccessError::PermissionDenied.app_error("ageCredential");
                let key = self
                    .io
                    .age_identity(reference.ok_or_else(denied)?)
                    .map_err(|error| error.app_error("ageCredential"))?;
                self.codec.decrypt_age(&original, &key)
            };
            let plaintext = match decrypt(credential.as_ref()) {
                Ok(plaintext) => plaintext,
                Err(error) => {
                    let choose = select.ok_or(error)?;
                    let (reference, entry) = self.select_identity(choose)?;
                    credential = Some(reference);
                    pending = entry;
                    decrypt(credential.as_ref())?
                }
            };
            check_size(plaintext.len())?;
            Some(plaintext)
        } else {
            credential = None;
            None
        };
        let plain = decrypted.as_deref().unwrap_or(&original);
        let text = std::str::from_utf8(plain).map_err(|_| invalid("content"))?;
        let (document, content, format) = match format {
            Some(ConfigFormat::ProxyList) => (
                self.codec.validated_proxy_list(text)?.0,
                text.to_owned(),
                ConfigFormat::ProxyList,
            ),
            _ if allow_empty && text.trim_start_matches('\u{feff}').trim().is_empty() => {
                (json!({}), text.to_owned(), ConfigFormat::Yaml)
            }
            _ => match self.codec.parse_yaml(text) {
                Ok(document) if document.is_object() => {
                    (document, text.to_owned(), ConfigFormat::Yaml)
                }
                _ if format.is_none() => {
                    let (document, content) = self.codec.validated_proxy_list(text)?;
                    (document, content, ConfigFormat::Yaml)
                }
                _ => return Err(invalid("content")),
            },
        };
        let counts = ProfileCounts::from_document(&document, allow_empty)?;
        let suggested_label = [
            document.get("name"),
            document.get("profile-name"),
            document.get("profile-title"),
            document.get("title"),
            document.pointer("/profile/name"),
            document.pointer("/profile/title"),
        ]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find_map(profile_title)
        .or_else(|| document_title_comment(text));
        let hash = hex::encode(Sha256::digest(&original));
        Ok((
            ValidatedSource {
                original,
                content,
                suggested_label,
                format,
                hash,
                counts,
                resources,
                credential,
                proxy_password: None,
            },
            pending,
        ))
    }
}

pub(crate) fn serialize_document(document: &Value) -> Result<String, AppError> {
    let text = serde_json::to_string_pretty(document).map_err(|_| invalid("content"))?;
    check_size(text.len())?;
    Ok(text)
}

pub(crate) fn check_size(size: usize) -> Result<(), AppError> {
    if size > MAX_PROFILE_BYTES {
        return Err(invalid("size"));
    }
    Ok(())
}

pub(crate) fn bounded_read(
    reader: impl Read,
    failure: SourceAccessError,
    field: &'static str,
) -> Result<Vec<u8>, AppError> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_PROFILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| failure.app_error(field))?;
    check_size(bytes.len())?;
    Ok(bytes)
}

fn decompress(bytes: Vec<u8>) -> Result<Vec<u8>, AppError> {
    match bytes.as_slice() {
        [0x1f, 0x8b, ..] => bounded_read(
            MultiGzDecoder::new(bytes.as_slice()),
            SourceAccessError::Invalid,
            "content",
        ),
        [0x78, flags, ..] if u16::from_be_bytes([0x78, *flags]).is_multiple_of(31) => bounded_read(
            ZlibDecoder::new(bytes.as_slice()),
            SourceAccessError::Invalid,
            "content",
        ),
        _ => Ok(bytes),
    }
}

pub(crate) fn is_age(bytes: &[u8]) -> bool {
    bytes.starts_with(AGE_ARMOR_HEADER.as_bytes())
        || bytes.starts_with(AGE_BINARY_HEADER.as_bytes())
}

pub(crate) fn remote_url(text: &str) -> Result<Url, AppError> {
    let text = text.trim();
    if text.len() > MAX_URL_BYTES || text.chars().any(char::is_control) || !text.contains("://") {
        return Err(invalid("url"));
    }
    let mut url = Url::parse(text).map_err(|_| invalid("url"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(AppError {
            field: Some("url".into()),
            ..AppError::new(ErrorCode::UnsupportedConfig)
        });
    }
    if url.host_str().is_none() || url.port() == Some(0) {
        return Err(invalid("url"));
    }
    url.set_fragment(None);
    if url.as_str().len() > MAX_URL_BYTES {
        return Err(invalid("url"));
    }
    Ok(url)
}

fn basic_authorization(userinfo: &str) -> Zeroizing<String> {
    let credentials = Zeroizing::new(
        percent_decode_str(userinfo)
            .decode_utf8_lossy()
            .into_owned(),
    );
    let mut authorization = Zeroizing::new(String::from("Basic "));
    STANDARD.encode_string(credentials.as_bytes(), &mut authorization);
    authorization
}

fn disposition_name(header: &str) -> Option<String> {
    if header.len() > MAX_HEADER_BYTES {
        return None;
    }
    let parameters = header
        .split(';')
        .skip(1)
        .filter_map(|value| value.trim().split_once('='));
    let mut filename = None;
    for (key, value) in parameters {
        let value = value.trim().trim_matches('"');
        if key.eq_ignore_ascii_case("filename*")
            && let Some((encoding, remainder)) = value.split_once('\'')
            && encoding.eq_ignore_ascii_case("utf-8")
            && let Some((_, encoded)) = remainder.split_once('\'')
            && let Ok(decoded) = percent_decode_str(encoded).decode_utf8()
            && let Some(label) = file_label(&decoded)
        {
            return Some(label);
        }
        if key.eq_ignore_ascii_case("filename") {
            filename = file_label(value);
        }
    }
    filename
}

fn document_title_comment(text: &str) -> Option<String> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .take_while(|line| line.is_empty() || line.starts_with('#') || *line == "---")
        .find_map(|line| {
            let (key, value) = line.strip_prefix('#')?.split_once(':')?;
            if !key.trim().eq_ignore_ascii_case("profile-title") {
                return None;
            }
            profile_title(value)
        })
}

fn profile_title(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() > MAX_HEADER_BYTES {
        return None;
    }
    if let Some((encoding, encoded)) = value.split_once(':')
        && encoding.eq_ignore_ascii_case("base64")
    {
        let decoded = STANDARD.decode(encoded.trim()).ok()?;
        return clean_label(std::str::from_utf8(&decoded).ok()?);
    }
    clean_label(value)
}

pub(crate) fn file_label(text: &str) -> Option<String> {
    clean_label(text.rsplit(['/', '\\']).next()?)
}

pub(crate) fn clean_label(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(|c| c.is_control()) || text.contains("://") {
        return None;
    }
    Some(text.chars().take(MAX_LABEL_CHARS).collect())
}

pub(crate) fn local_proxy_names(label: &str) -> (String, String) {
    let label = if label.is_empty() { "Proxy" } else { label };
    let group = if RESERVED_NAMES.contains(&label) {
        format!("{label} (2)")
    } else {
        label.to_owned()
    };
    let node = format!("{group} (2)");
    (group, node)
}

pub(crate) fn invalid(field: &'static str) -> AppError {
    AppError {
        field: Some(field.into()),
        ..AppError::new(ErrorCode::ValidationFailed)
    }
}
