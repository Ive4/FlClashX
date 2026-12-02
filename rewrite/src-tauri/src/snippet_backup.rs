use std::{collections::HashSet, time::Duration};

use chrono::{DateTime, FixedOffset};
use flclash_contracts::{
    backup::{SnippetBackup, SnippetProvider},
    model::{AppError, ErrorCode},
};
use flclash_profile_codec::backup_envelope;
use reqwest::{
    Client, Method, Response, StatusCode,
    header::{ACCEPT, CONTENT_TYPE, ETAG, IF_MATCH},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;
use zeroize::Zeroizing;

#[cfg(test)]
mod tests;

const FILE: &str = "flclashx-backup.json";
const DESCRIPTION: &str = "FlClashX configuration backup";
const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 100;

#[derive(Deserialize)]
pub(crate) struct SnippetIdentity {
    pub id: u64,
    pub login: String,
}

pub(crate) struct SnippetClient {
    client: Client,
    provider: SnippetProvider,
    token: Zeroizing<String>,
    api: Url,
    raw: Url,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SnippetRevision {
    etag: Option<String>,
    metadata: [u8; 32],
}

impl SnippetRevision {
    fn observed(file: &Value, etag: Option<String>) -> Result<Self, AppError> {
        let serialized = serde_json::to_vec(file).map_err(|_| invalid_backup())?;
        Ok(Self {
            etag,
            metadata: Sha256::digest(serialized).into(),
        })
    }
}

impl SnippetClient {
    pub(crate) fn new(
        provider: SnippetProvider,
        token: Zeroizing<String>,
    ) -> Result<Self, AppError> {
        let (api, raw) = match provider {
            SnippetProvider::Github => (
                "https://api.github.com/",
                "https://gist.githubusercontent.com/",
            ),
            SnippetProvider::Gitee => ("https://gitee.com/api/v5/", "https://gitee.com/"),
        };
        Self::with_endpoints(
            provider,
            token,
            Url::parse(api).unwrap(),
            Url::parse(raw).unwrap(),
        )
    }

    fn with_endpoints(
        provider: SnippetProvider,
        token: Zeroizing<String>,
        api: Url,
        raw: Url,
    ) -> Result<Self, AppError> {
        if !(1..=4096).contains(&token.len()) || !token.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(error(ErrorCode::ValidationFailed, "snippetToken"));
        }
        let client = Client::builder()
            .user_agent("FlClashX")
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|_| network_error())?;
        Ok(Self {
            client,
            provider,
            token,
            api,
            raw,
        })
    }

    pub(crate) async fn identity(&self) -> Result<SnippetIdentity, AppError> {
        let response = self
            .api(Method::GET, self.endpoint("user"), None, None)
            .await?;
        let body = bounded_response(response).await?;
        let identity: SnippetIdentity = serde_json::from_slice(&body)
            .map_err(|_| error(ErrorCode::ValidationFailed, "snippetAccount"))?;
        if identity.id == 0
            || identity.login.is_empty()
            || identity.login.len() > 256
            || identity.login.chars().any(char::is_control)
        {
            return Err(error(ErrorCode::ValidationFailed, "snippetAccount"));
        }
        Ok(identity)
    }

    pub(crate) async fn list(&self, owner: u64) -> Result<Vec<SnippetBackup>, AppError> {
        let mut seen = HashSet::new();
        let mut backups = Vec::new();
        for page in 1..=MAX_PAGES {
            let mut url = self.endpoint("gists");
            url.query_pairs_mut()
                .append_pair("per_page", &PAGE_SIZE.to_string())
                .append_pair("page", &page.to_string());
            let response = self.api(Method::GET, url, None, None).await?;
            let rows = bounded_response(response).await?;
            let rows: Vec<Value> = serde_json::from_slice(&rows).map_err(|_| invalid_backup())?;
            let last_page = rows.len() < PAGE_SIZE;
            for row in rows {
                if let Some((backup, _)) = self.owned_backup(row, owner)? {
                    if seen.insert(backup.id.clone()) {
                        backups.push((timestamp(&backup)?, backup));
                    }
                }
            }
            if last_page {
                backups.sort_unstable_by(|(left, _), (right, _)| right.cmp(left));
                return Ok(backups.into_iter().map(|(_, backup)| backup).collect());
            }
        }
        Err(error(ErrorCode::ValidationFailed, "snippetListSize"))
    }

    pub(crate) async fn upload(
        &self,
        owner: u64,
        target: Option<&SnippetBackup>,
        archive: Vec<u8>,
        password: Zeroizing<String>,
        expected: Option<&SnippetRevision>,
    ) -> Result<SnippetBackup, AppError> {
        let content = tokio::task::spawn_blocking(move || {
            let archive = Zeroizing::new(archive);
            let envelope = backup_envelope::encrypt(&archive, &password).map_err(codec_error)?;
            String::from_utf8(envelope).map_err(|_| invalid_backup())
        })
        .await
        .map_err(|_| invalid_backup())??;
        let mut payload =
            json!({ "description": DESCRIPTION, "files": { FILE: { "content": content } } });
        let (method, url, etag) = if let Some(target) = target {
            let (file, etag) = self.current(owner, target).await?;
            if let Some(expected) = expected {
                if &SnippetRevision::observed(&file, etag.clone())? != expected {
                    return Err(error(ErrorCode::VersionConflict, "snippetBackupChanged"));
                }
            }
            (Method::PATCH, self.gist(&target.id)?, etag)
        } else {
            payload["public"] = json!(false);
            (Method::POST, self.endpoint("gists"), None)
        };
        let response = self
            .api(method, url, Some(payload), etag.as_deref())
            .await?;
        let body = bounded_response(response).await?;
        let (backup, _) = self
            .owned_backup(
                serde_json::from_slice(&body).map_err(|_| invalid_backup())?,
                owner,
            )?
            .ok_or_else(invalid_backup)?;
        if target.is_some_and(|target| target.id != backup.id) {
            return Err(invalid_backup());
        }
        Ok(backup)
    }

    pub(crate) async fn download(
        &self,
        owner: u64,
        backup: &SnippetBackup,
        password: Zeroizing<String>,
    ) -> Result<(Vec<u8>, SnippetRevision), AppError> {
        let (file, etag) = self.current(owner, backup).await?;
        let revision = SnippetRevision::observed(&file, etag)?;
        let content = if file["truncated"] == true {
            let url = file["raw_url"]
                .as_str()
                .and_then(|raw| Url::parse(raw).ok())
                .filter(|url| {
                    url.origin() == self.raw.origin()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url
                            .path_segments()
                            .is_some_and(|mut parts| parts.any(|part| part == backup.id))
                })
                .ok_or_else(invalid_backup)?;
            let response = self
                .client
                .get(url)
                .send()
                .await
                .map_err(|_| network_error())?;
            bounded_response(require(response)?).await?
        } else {
            match file
                .get("content")
                .filter(|content| !content.is_null())
                .ok_or_else(invalid_backup)?
            {
                Value::String(text) => text.as_bytes().to_vec(),
                value => serde_json::to_vec(value).map_err(|_| invalid_backup())?,
            }
        };
        let archive = tokio::task::spawn_blocking(move || {
            backup_envelope::decrypt(&content, &password).map_err(codec_error)
        })
        .await
        .map_err(|_| invalid_backup())??;
        Ok((archive, revision))
    }

    async fn current(
        &self,
        owner: u64,
        target: &SnippetBackup,
    ) -> Result<(Value, Option<String>), AppError> {
        let expected = timestamp(target)?;
        let response = self
            .api(Method::GET, self.gist(&target.id)?, None, None)
            .await?;
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|tag| tag.to_str().ok())
            .filter(|tag| crate::webdav::strong_tag(tag))
            .map(str::to_owned);
        let body = bounded_response(response).await?;
        let value = serde_json::from_slice(&body).map_err(|_| invalid_backup())?;
        let (backup, file) = self
            .owned_backup(value, owner)?
            .ok_or_else(invalid_backup)?;
        if backup.id != target.id || timestamp(&backup)? != expected {
            return Err(error(ErrorCode::VersionConflict, "snippetBackupChanged"));
        }
        Ok((file, etag))
    }

    fn owned_backup(
        &self,
        mut row: Value,
        owner: u64,
    ) -> Result<Option<(SnippetBackup, Value)>, AppError> {
        if row["public"] != false
            || row["owner"]["id"].as_u64() != Some(owner)
            || row["description"] != DESCRIPTION
        {
            return Ok(None);
        }
        let mut files = row["files"].take();
        if let (SnippetProvider::Gitee, Some(text)) = (self.provider, files.as_str()) {
            files = serde_json::from_str(text).map_err(|_| invalid_backup())?;
        }
        let Some(file) = files.as_object_mut().and_then(|files| files.remove(FILE)) else {
            return Ok(None);
        };
        let id = row["id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or_else(invalid_backup)?;
        let updated_at = row["updated_at"].as_str().ok_or_else(invalid_backup)?;
        let backup = SnippetBackup {
            id: id.to_owned(),
            updated_at: updated_at.to_owned(),
        };
        timestamp(&backup)?;
        Ok(Some((backup, file)))
    }

    fn endpoint(&self, path: &str) -> Url {
        self.api.join(path).expect("fixed provider endpoint")
    }

    fn gist(&self, id: &str) -> Result<Url, AppError> {
        if !valid_id(id) {
            return Err(invalid_backup());
        }
        let mut url = self.endpoint("gists");
        url.path_segments_mut().expect("provider path").push(id);
        Ok(url)
    }

    async fn api(
        &self,
        method: Method,
        mut url: Url,
        mut payload: Option<Value>,
        etag: Option<&str>,
    ) -> Result<Response, AppError> {
        if self.provider == SnippetProvider::Gitee {
            if let Some(body) = &mut payload {
                body["access_token"] = json!(self.token.as_str());
            } else {
                url.query_pairs_mut()
                    .append_pair("access_token", &self.token);
            }
        }
        let mut request = self
            .client
            .request(method, url)
            .header(ACCEPT, "application/json");
        if self.provider == SnippetProvider::Github {
            request = request.bearer_auth(self.token.as_str());
        }
        if let Some(body) = payload {
            request = request
                .header(CONTENT_TYPE, "application/json")
                .body(serde_json::to_vec(&body).map_err(|_| invalid_backup())?);
        }
        if let Some(tag) = etag {
            request = request.header(IF_MATCH, tag);
        }
        require(request.send().await.map_err(|_| network_error())?)
    }
}

async fn bounded_response(mut response: Response) -> Result<Vec<u8>, AppError> {
    let limit = backup_envelope::MAX_ENVELOPE_BYTES;
    let too_large = || error(ErrorCode::ValidationFailed, "snippetBackupSize");
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| network_error())? {
        if chunk.len() > limit - bytes.len() {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn require(response: Response) -> Result<Response, AppError> {
    match response.status() {
        StatusCode::OK | StatusCode::CREATED => Ok(response),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            Err(error(ErrorCode::PermissionDenied, "snippetAuthentication"))
        }
        StatusCode::NOT_FOUND => Err(error(ErrorCode::ValidationFailed, "snippetBackupMissing")),
        StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED => {
            Err(error(ErrorCode::VersionConflict, "snippetBackupChanged"))
        }
        StatusCode::TOO_MANY_REQUESTS => {
            Err(error(ErrorCode::NetworkUnavailable, "snippetRateLimit"))
        }
        status if status.is_redirection() => {
            Err(error(ErrorCode::UnsupportedConfig, "snippetRedirect"))
        }
        _ => Err(network_error()),
    }
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn timestamp(backup: &SnippetBackup) -> Result<DateTime<FixedOffset>, AppError> {
    DateTime::parse_from_rfc3339(&backup.updated_at).map_err(|_| invalid_backup())
}

fn codec_error(code: &str) -> AppError {
    match code {
        "tooLarge" => error(ErrorCode::ValidationFailed, "snippetBackupSize"),
        "password" => error(ErrorCode::ValidationFailed, "snippetPassword"),
        "decryption" => error(ErrorCode::ValidationFailed, "snippetDecryption"),
        _ => invalid_backup(),
    }
}

fn invalid_backup() -> AppError {
    error(ErrorCode::ValidationFailed, "snippetBackup")
}

fn network_error() -> AppError {
    error(ErrorCode::NetworkUnavailable, "snippetNetwork")
}

pub(crate) fn error(code: ErrorCode, field: &str) -> AppError {
    AppError {
        field: Some(field.into()),
        ..AppError::new(code)
    }
}
