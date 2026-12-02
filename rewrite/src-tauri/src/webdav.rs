use std::time::Duration;

use flclash_config_data::LegacyArchive;
use flclash_contracts::{
    backup::{WebDavAccount, WebDavFile},
    model::{AppError, ErrorCode},
};
use reqwest::{
    Client, Method, RequestBuilder, Response, StatusCode,
    header::{CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_MATCH, IF_NONE_MATCH},
};
use url::Url;
use zeroize::Zeroizing;

pub(crate) struct WebDav {
    client: Client,
    base: Url,
    account: WebDavAccount,
    password: Option<Zeroizing<String>>,
}

impl WebDav {
    pub(crate) fn new(
        account: WebDavAccount,
        password: Option<Zeroizing<String>>,
    ) -> Result<Self, AppError> {
        let base = Url::parse(&account.base_url)
            .map_err(|_| error(ErrorCode::ValidationFailed, "webDavUrl"))?;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|_| error(ErrorCode::NetworkUnavailable, "webDavNetwork"))?;
        Ok(Self {
            client,
            base,
            account,
            password,
        })
    }

    pub(crate) async fn inspect(&self) -> Result<Option<WebDavFile>, AppError> {
        let options = send(self.request(Method::OPTIONS, self.base.clone())).await?;
        require(&options, &[StatusCode::OK, StatusCode::NO_CONTENT])?;
        let url = self.file("FlClashX")?;
        let mut response = send(self.request(Method::HEAD, url.clone())).await?;
        if matches!(
            response.status(),
            StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
        ) {
            response = send(self.request(Method::GET, url)).await?;
        }
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        require(&response, &[StatusCode::OK, StatusCode::PARTIAL_CONTENT])?;
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .filter(|tag| strong_tag(tag))
            .map(str::to_owned);
        Ok(Some(WebDavFile { etag }))
    }

    pub(crate) async fn upload(
        &self,
        bytes: Vec<u8>,
        expected: Option<&str>,
    ) -> Result<(), AppError> {
        if let Some(tag) = expected {
            if !strong_tag(tag) {
                return Err(error(ErrorCode::ValidationFailed, "webDavEtag"));
            }
        } else {
            let method = Method::from_bytes(b"MKCOL").expect("valid WebDAV method");
            let response = send(self.request(method, self.collection("FlClashX")?)).await?;
            require(
                &response,
                &[
                    StatusCode::OK,
                    StatusCode::CREATED,
                    StatusCode::NO_CONTENT,
                    StatusCode::METHOD_NOT_ALLOWED,
                ],
            )?;
        }
        let put = self
            .request(Method::PUT, self.file("FlClashX")?)
            .header(CONTENT_TYPE, "application/zip")
            .body(bytes);
        let put = match expected {
            Some(tag) => put.header(IF_MATCH, tag),
            None => put.header(IF_NONE_MATCH, "*"),
        };
        let response = send(put).await?;
        require(
            &response,
            &[StatusCode::OK, StatusCode::CREATED, StatusCode::NO_CONTENT],
        )
    }

    pub(crate) async fn download(&self) -> Result<Vec<u8>, AppError> {
        let mut response = send(self.request(Method::GET, self.file("FlClashX")?)).await?;
        if response.status() == StatusCode::NOT_FOUND {
            response = send(self.request(Method::GET, self.file("FlClash")?)).await?;
        }
        require(&response, &[StatusCode::OK, StatusCode::PARTIAL_CONTENT])?;
        let oversized = || error(ErrorCode::ValidationFailed, "legacyArchiveSize");
        if response
            .content_length()
            .is_some_and(|length| length > LegacyArchive::MAX_INPUT_BYTES)
        {
            return Err(oversized());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| error(ErrorCode::NetworkUnavailable, "webDavNetwork"))?
        {
            if chunk.len() as u64 > LegacyArchive::MAX_INPUT_BYTES - bytes.len() as u64 {
                return Err(oversized());
            }
            bytes.extend_from_slice(&chunk);
        }
        if response.status() == StatusCode::PARTIAL_CONTENT {
            let complete = !bytes.is_empty()
                && response
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|range| range.to_str().ok())
                    .is_some_and(|range| {
                        range.eq_ignore_ascii_case(&format!(
                            "bytes 0-{}/{}",
                            bytes.len() - 1,
                            bytes.len()
                        ))
                    });
            if !complete {
                return Err(error(ErrorCode::ValidationFailed, "legacyArchive"));
            }
        }
        Ok(bytes)
    }

    fn collection(&self, folder: &str) -> Result<Url, AppError> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| error(ErrorCode::ValidationFailed, "webDavUrl"))?
            .pop_if_empty()
            .push(folder)
            .push("");
        Ok(url)
    }

    fn file(&self, folder: &str) -> Result<Url, AppError> {
        let mut url = self.collection(folder)?;
        url.path_segments_mut()
            .map_err(|_| error(ErrorCode::ValidationFailed, "webDavUrl"))?
            .pop_if_empty()
            .push(&self.account.file_name);
        Ok(url)
    }

    fn request(&self, method: Method, url: Url) -> RequestBuilder {
        let request = self.client.request(method, url);
        if self.account.username.is_empty() {
            request
        } else {
            let password = self
                .password
                .as_ref()
                .map(|secret| secret.as_str())
                .unwrap_or_default();
            request.basic_auth(&self.account.username, Some(password))
        }
    }
}

pub(crate) fn strong_tag(tag: &str) -> bool {
    let bytes = tag.as_bytes();
    (2..=512).contains(&bytes.len())
        && bytes.first() == Some(&b'"')
        && bytes.last() == Some(&b'"')
        && bytes[1..bytes.len() - 1]
            .iter()
            .all(|byte| *byte == 0x21 || (0x23..=0x7e).contains(byte))
}

async fn send(request: RequestBuilder) -> Result<Response, AppError> {
    request
        .send()
        .await
        .map_err(|_| error(ErrorCode::NetworkUnavailable, "webDavNetwork"))
}

fn require(response: &Response, allowed: &[StatusCode]) -> Result<(), AppError> {
    let status = response.status();
    if allowed.contains(&status) {
        return Ok(());
    }
    Err(match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            error(ErrorCode::PermissionDenied, "webDavAuthentication")
        }
        StatusCode::PRECONDITION_FAILED => error(ErrorCode::VersionConflict, "webDavBackupChanged"),
        StatusCode::NOT_FOUND => error(ErrorCode::ValidationFailed, "webDavBackupMissing"),
        _ if status.is_redirection() => error(ErrorCode::UnsupportedConfig, "webDavRedirect"),
        _ => error(ErrorCode::NetworkUnavailable, "webDavNetwork"),
    })
}

fn error(code: ErrorCode, field: &str) -> AppError {
    AppError {
        field: Some(field.into()),
        ..AppError::new(code)
    }
}
