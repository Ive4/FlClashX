use crate::{
    credentials::{PROXY_PASSWORD_MARKER, PendingCredential},
    profiles::{
        Candidate, ProfileStore, RemoteSubscription, SourceKind, db, insert_profile, metadata, now,
        put_cache, remote_id, storage_error,
    },
    requests::RequestBatch,
    sources::{
        IdentitySelector, ImportIdentity, SourceAccessError, bounded_read, check_size, clean_label,
        file_label, invalid, remote_url, serialize_document,
    },
};
use flclash_contracts::{
    config::{ConfigFormat, ImportItem, ImportResult, ProfileSummary},
    model::{AppError, CredentialRef, ProfileId, RequestId},
};
use rusqlite::{Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{borrow::Cow, net::Ipv6Addr};
use url::{Host, Url};
use zeroize::Zeroizing;

const MAX_BATCH_ITEMS: usize = 256;

#[derive(Clone, Default, Serialize)]
pub struct ImportOptions {
    pub label: Option<String>,
    pub age_credential: Option<CredentialRef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportStatus {
    Imported,
    Duplicate,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOutcome {
    pub index: usize,
    pub profile_id: Option<ProfileId>,
    pub status: ImportStatus,
    pub profile: Option<ProfileSummary>,
    pub error: Option<AppError>,
}

impl ImportOutcome {
    fn success(index: usize, status: ImportStatus, profile: ProfileSummary) -> Self {
        Self {
            index,
            profile_id: Some(profile.id.clone()),
            status,
            profile: Some(profile),
            error: None,
        }
    }

    fn failed(index: usize, error: AppError) -> Self {
        Self {
            index,
            profile_id: None,
            status: ImportStatus::Failed,
            profile: None,
            error: Some(error),
        }
    }
}

impl From<ImportOutcome> for ImportResult {
    fn from(outcome: ImportOutcome) -> Self {
        match outcome.profile {
            Some(profile) => Self::Imported { profile },
            None => Self::Failed {
                error: outcome.error.unwrap_or_else(storage_error),
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
pub enum LocalProxyKind {
    Http,
    Https,
    Socks5,
}

#[derive(Serialize)]
pub struct LocalProxy {
    pub label: String,
    pub kind: LocalProxyKind,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl LocalProxy {
    pub fn from_address(
        label: String,
        address: &str,
        username: Option<String>,
    ) -> Result<Self, AppError> {
        let address = address.trim();
        let address = if address.contains("://") {
            Cow::Borrowed(address)
        } else {
            Cow::Owned(format!("http://{address}"))
        };
        let url = Url::parse(&address).map_err(|_| invalid("address"))?;
        let kind = match url.scheme() {
            "http" => LocalProxyKind::Http,
            "https" => LocalProxyKind::Https,
            "socks5" => LocalProxyKind::Socks5,
            _ => return Err(invalid("address")),
        };
        if !url.username().is_empty()
            || url.password().is_some()
            || !matches!(url.path(), "" | "/")
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid("address"));
        }
        Ok(Self {
            label,
            kind,
            host: url.host_str().ok_or_else(|| invalid("address"))?.into(),
            port: url
                .port_or_known_default()
                .filter(|port| *port != 0)
                .ok_or_else(|| invalid("address"))?,
            username,
            password: None,
        })
    }
}

enum ImportSource<'a> {
    Remote(RemoteSubscription),
    Share(Cow<'a, str>),
    Item(&'a ImportItem),
}

type PreparedImport<'a> = (Candidate, Vec<PendingCredential<'a>>);

impl ProfileStore {
    pub fn import(
        &self,
        id: RequestId,
        items: Vec<ImportItem>,
    ) -> Result<Vec<ImportOutcome>, AppError> {
        let options = vec![ImportOptions::default(); items.len().min(MAX_BATCH_ITEMS)];
        self.import_with_options(id, items, options)
    }

    pub fn import_with_options(
        &self,
        id: RequestId,
        items: Vec<ImportItem>,
        options: Vec<ImportOptions>,
    ) -> Result<Vec<ImportOutcome>, AppError> {
        self.import_batch(id, items, options, None)
    }

    pub fn import_selecting_identity(
        &self,
        id: RequestId,
        items: Vec<ImportItem>,
        label: Option<String>,
        select: &dyn Fn(usize) -> Result<ImportIdentity, SourceAccessError>,
    ) -> Result<Vec<ImportOutcome>, AppError> {
        if label.is_some() && items.len() != 1 {
            return Err(invalid("label"));
        }
        let option = ImportOptions { label, ..ImportOptions::default() };
        let options = vec![option; items.len().min(MAX_BATCH_ITEMS)];
        self.import_batch(id, items, options, Some(select))
    }

    fn import_batch(
        &self,
        id: RequestId,
        items: Vec<ImportItem>,
        options: Vec<ImportOptions>,
        select: Option<&dyn Fn(usize) -> Result<ImportIdentity, SourceAccessError>>,
    ) -> Result<Vec<ImportOutcome>, AppError> {
        if items.is_empty() || items.len() > MAX_BATCH_ITEMS || items.len() != options.len() {
            return Err(invalid("items"));
        }
        let request = RequestBatch::bind(self, id, &("import/v1", &items, &options))?;
        let mut outcomes = Vec::with_capacity(items.len());
        for (index, (item, options)) in items.iter().zip(&options).enumerate() {
            let for_slot = select.map(|select| move || select(index));
            let outcome = self.import_one(
                &request,
                index,
                item,
                options,
                for_slot.as_ref().map(|select| select as IdentitySelector),
            )?;
            outcomes.push(outcome);
        }
        Ok(outcomes)
    }

    pub fn import_local_proxy(
        &self,
        id: RequestId,
        proxy: LocalProxy,
    ) -> Result<ImportOutcome, AppError> {
        let request = RequestBatch::bind(self, id, &("local-proxy/v1", &proxy))?;
        if let Some(outcome) = self.read(|conn| request.result(conn, 0))? {
            return Ok(outcome);
        }
        let candidate = self.make_local_proxy(proxy);
        self.commit_import(&request, 0, candidate)
    }

    fn import_one(
        &self,
        request: &RequestBatch,
        index: usize,
        item: &ImportItem,
        options: &ImportOptions,
        select: Option<IdentitySelector<'_>>,
    ) -> Result<ImportOutcome, AppError> {
        if let Some(outcome) = self.read(|conn| request.result(conn, index))? {
            return Ok(outcome);
        }
        let source = import_source(item, options);
        if let Ok(ImportSource::Remote(remote)) = &source
            && let Ok(key) = remote.storage_key()
            && let Some(outcome) = self.write(|tx| existing_import(tx, request, index, &key))?
        {
            return Ok(outcome);
        }
        let candidate = source.and_then(|source| self.prepare_import(source, options, select));
        self.commit_import(request, index, candidate)
    }

    fn commit_import(
        &self,
        request: &RequestBatch,
        index: usize,
        candidate: Result<PreparedImport<'_>, AppError>,
    ) -> Result<ImportOutcome, AppError> {
        let (candidate, pending) = match candidate {
            Ok((candidate, pending)) => (Ok(candidate), pending),
            Err(error) => (Err(error), Vec::new()),
        };
        let (outcome, inserted) = self.write(|tx| finish_import(tx, request, index, candidate))?;
        if inserted {
            for entry in pending {
                entry.retain();
            }
        }
        Ok(outcome)
    }

    fn prepare_import(
        &self,
        source: ImportSource<'_>,
        options: &ImportOptions,
        select: Option<IdentitySelector<'_>>,
    ) -> Result<PreparedImport<'_>, AppError> {
        let explicit_label = options
            .label
            .as_deref()
            .map(|label| clean_label(label).ok_or_else(|| invalid("label")))
            .transpose()?;
        let mut credentials = Vec::new();
        let mut validate = |bytes: Vec<u8>, format, empty, resources| {
            let (cache, pending) = self.validate_with_identity(
                bytes,
                options.age_credential.as_ref(),
                select,
                format,
                empty,
                resources,
            )?;
            credentials.extend(pending);
            Ok::<_, AppError>(cache)
        };
        let (label, kind, cache) = match source {
            ImportSource::Remote(remote) => {
                let (remote, pending) = self.protect_remote(remote)?;
                let (mut candidate, identity) = self
                    .fetch_import(&remote, select)
                    .map_err(|failure| failure.error)?;
                credentials.extend(pending);
                credentials.extend(identity);
                if let Some(label) = explicit_label {
                    candidate.label = label;
                }
                return Ok((candidate, credentials));
            }
            ImportSource::Share(text) => {
                check_size(text.len())?;
                let document = self.codec.proxy_document(&text)?;
                let label = document["proxies"][0]["name"]
                    .as_str()
                    .and_then(clean_label)
                    .unwrap_or_else(|| "Proxies".into());
                let bytes = serialize_document(&document)?.into_bytes();
                (
                    label,
                    SourceKind::Local,
                    self.validate_source(bytes, None, Some(ConfigFormat::Yaml), false, vec![])?,
                )
            }
            ImportSource::Item(ImportItem::File { grant }) => {
                let file = self.io.open_grant(grant).map_err(|error| {
                    let error = match error {
                        SourceAccessError::Expired => SourceAccessError::PermissionDenied,
                        error => error,
                    };
                    error.app_error("fileGrant")
                })?;
                let bytes = bounded_read(file.body, SourceAccessError::Invalid, "fileGrant")?;
                let cache = validate(bytes, None, false, vec![])?;
                let label = cache.suggested_label.clone()
                    .or_else(|| file_label(&file.display_name))
                    .unwrap_or_else(|| "Local profile".into());
                (label, SourceKind::Local, cache)
            }
            ImportSource::Item(ImportItem::Text { content }) => {
                check_size(content.len())?;
                let cache = validate(content.as_bytes().to_vec(), None, false, vec![])?;
                let label = cache.suggested_label.clone().unwrap_or_else(|| "Clipboard".into());
                (label, SourceKind::Local, cache)
            }
            ImportSource::Item(ImportItem::Draft { draft }) => {
                check_size(draft.content.len())?;
                let label = clean_label(&draft.label).unwrap_or_else(|| "Custom profile".into());
                let cache = validate(
                    draft.content.as_bytes().to_vec(),
                    Some(draft.format),
                    true,
                    draft.resources.clone(),
                )?;
                (label, SourceKind::Custom, cache)
            }
            ImportSource::Item(ImportItem::Url { .. }) => return Err(invalid("url")),
        };
        Ok((
            Candidate {
                label: explicit_label.unwrap_or(label),
                kind,
                remote: None,
                cache,
                usage: None,
            },
            credentials,
        ))
    }

    fn make_local_proxy(&self, proxy: LocalProxy) -> Result<PreparedImport<'_>, AppError> {
        let mut password = proxy
            .password
            .map(Zeroizing::new)
            .filter(|value| !value.is_empty());
        let label = clean_label(&proxy.label).ok_or_else(|| invalid("label"))?;
        let host = proxy.host.trim();
        let ipv6 = host.trim_matches(['[', ']']).parse::<Ipv6Addr>();
        let host = match ipv6 {
            Ok(address) => address.to_string(),
            Err(_) if !host.is_empty() => {
                Host::parse(host).map_err(|_| invalid("host"))?.to_string()
            }
            Err(_) => return Err(invalid("host")),
        };
        if proxy.port == 0 {
            return Err(invalid("port"));
        }
        let group = label.replace(',', " ");
        let (group, node) = crate::sources::local_proxy_names(group.trim());
        let kind = if proxy.kind == LocalProxyKind::Socks5 {
            "socks5"
        } else {
            "http"
        };
        let mut definition =
            json!({ "name": node, "type": kind, "server": host, "port": proxy.port });
        if proxy.kind == LocalProxyKind::Https {
            definition["tls"] = json!(true);
        }
        if let Some(username) = proxy.username.filter(|username| !username.is_empty()) {
            definition["username"] = json!(username);
        }
        if password.is_some() {
            definition["password"] = json!(PROXY_PASSWORD_MARKER);
        }
        let document = json!({
            "proxies": [definition],
            "proxy-groups": [{ "name": group, "type": "select", "proxies": [node] }],
            "rules": [format!("MATCH,{group}")],
        });
        let template = serialize_document(&document)?;
        let mut cache = self.validate_local_proxy(template, password.as_mut())?;
        let pending = password
            .map(|password| PendingCredential::store(&*self.io, &password, "password"))
            .transpose()?;
        cache.proxy_password = pending.as_ref().map(|pending| pending.reference().clone());
        Ok((
            Candidate {
                label,
                kind: SourceKind::Local,
                remote: None,
                cache,
                usage: None,
            },
            pending.into_iter().collect(),
        ))
    }
}

/// Split pasted links into batch items. Keep YAML and base64 proxy lists intact
/// for the profile codec.
pub fn clipboard_items(content: &str) -> Vec<ImportItem> {
    let text = content.trim_start_matches('\u{feff}').trim();
    let lines = || {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
    };
    if !lines().any(|line| link_scheme(line).is_some()) {
        return vec![ImportItem::Text {
            content: content.into(),
        }];
    }
    lines()
        .flat_map(|line| {
            let split = matches!(
                link_scheme(line).map(str::to_ascii_lowercase).as_deref(),
                Some("http" | "https" | "ftp" | "clash" | "clashmeta" | "flclash")
            );
            line.split(move |character: char| split && character.is_whitespace())
                .filter(|item| !item.is_empty())
        })
        .take(MAX_BATCH_ITEMS + 1)
        .map(|line| ImportItem::Url { url: line.into() })
        .collect()
}

fn import_source<'a>(
    item: &'a ImportItem,
    options: &ImportOptions,
) -> Result<ImportSource<'a>, AppError> {
    let text = match item {
        ImportItem::Url { url } => url.trim(),
        ImportItem::Text { content }
            if !content.trim().contains('\n') && link_scheme(content.trim()).is_some() =>
        {
            content.trim()
        }
        _ => return Ok(ImportSource::Item(item)),
    };
    let text = unwrap_subscription_link(text)?;
    match link_scheme(&text).map(str::to_ascii_lowercase).as_deref() {
        Some("http" | "https" | "ftp") => {
            let mut remote = RemoteSubscription::new(remote_url(&text)?.into());
            remote.age_credential.clone_from(&options.age_credential);
            Ok(ImportSource::Remote(remote))
        }
        Some("clash" | "clashmeta" | "flclash") | None => Err(invalid("url")),
        Some(_) => Ok(ImportSource::Share(text)),
    }
}

pub(crate) fn unwrap_subscription_link(text: &str) -> Result<Cow<'_, str>, AppError> {
    check_size(text.len())?;
    if is_deep_link(text) {
        let deep_link = Url::parse(text).map_err(|_| invalid("url"))?;
        if deep_link.host_str() != Some("install-config") {
            return Err(invalid("url"));
        }
        let target = deep_link
            .query_pairs()
            .find_map(|(key, value)| (key == "url").then_some(value))
            .ok_or_else(|| invalid("url"))?;
        Ok(Cow::Owned(target.trim().to_owned()))
    } else {
        Ok(Cow::Borrowed(text))
    }
}

fn is_deep_link(text: &str) -> bool {
    matches!(
        link_scheme(text).map(str::to_ascii_lowercase).as_deref(),
        Some("clash" | "clashmeta" | "flclash")
    )
}

fn link_scheme(text: &str) -> Option<&str> {
    let (scheme, target) = text.split_once("://")?;
    if !target.is_empty()
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"+.-".contains(&c))
    {
        Some(scheme)
    } else {
        None
    }
}

fn existing_import(
    tx: &Transaction<'_>,
    request: &RequestBatch,
    index: usize,
    key: &str,
) -> Result<Option<ImportOutcome>, AppError> {
    if let Some(saved) = request.result(tx, index)? {
        return Ok(Some(saved));
    }
    let Some(id) = remote_id(tx, key)? else {
        return Ok(None);
    };
    let profile = metadata(tx, id)?.ok_or_else(storage_error)?.summary;
    let outcome = ImportOutcome::success(index, ImportStatus::Duplicate, profile);
    request.save(tx, index, &outcome)?;
    Ok(Some(outcome))
}

fn finish_import(
    tx: &Transaction<'_>,
    request: &RequestBatch,
    index: usize,
    candidate: Result<Candidate, AppError>,
) -> Result<(ImportOutcome, bool), AppError> {
    if let Some(saved) = request.result(tx, index)? {
        return Ok((saved, false));
    }
    let candidate = match candidate {
        Ok(candidate) => candidate,
        Err(error) => return Ok((ImportOutcome::failed(index, error), false)),
    };
    if let Some(remote) = &candidate.remote
        && let Some(outcome) = existing_import(tx, request, index, &remote.storage_key()?)?
    {
        return Ok((outcome, false));
    }
    let id = insert_profile(
        tx,
        &candidate.label,
        candidate.kind,
        candidate.remote.as_ref(),
    )?;
    put_cache(tx, id, 1, &candidate.cache)?;
    let usage = candidate.usage.map(|usage| usage.to_string());
    db(tx.execute(
        "UPDATE profiles SET last_success = ?1, usage = ?2,
            last_attempt = CASE WHEN url IS NOT NULL THEN ?1 END WHERE id = ?3",
        params![now(), usage, id],
    ))?;
    let profile = metadata(tx, id)?.ok_or_else(storage_error)?.summary;
    let outcome = ImportOutcome::success(index, ImportStatus::Imported, profile);
    request.save(tx, index, &outcome)?;
    Ok((outcome, true))
}
