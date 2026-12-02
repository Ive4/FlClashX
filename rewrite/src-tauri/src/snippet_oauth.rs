use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flclash_contracts::{
    backup::SnippetProvider,
    model::{AppError, ErrorCode},
};
use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, CONTENT_TYPE},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;
use url::{Url, form_urlencoded};
use zeroize::Zeroizing;

use crate::snippet_backup::error;

#[cfg(test)]
mod tests;

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const SESSION_PREFIX: &str = "flclashx-oauth-v1:";

#[derive(Clone)]
pub(crate) struct DeviceConfig {
    provider: SnippetProvider,
    base: Url,
    client_id: Option<String>,
    http: Client,
}

impl DeviceConfig {
    pub(crate) fn configured(provider: SnippetProvider) -> Option<Self> {
        match provider {
            SnippetProvider::Github => Self::github(option_env!("FLCLASHX_GITHUB_CLIENT_ID")?).ok(),
            SnippetProvider::Gitee => Self::gitee(option_env!("FLCLASHX_GITEE_OAUTH_URL")?).ok(),
        }
    }

    fn github(client: &str) -> Result<Self, AppError> {
        let client = client.trim();
        if !valid_secret(client, 256) {
            return Err(config_error());
        }
        let base = Url::parse("https://github.com/login/").expect("fixed GitHub URL");
        Self::new(SnippetProvider::Github, base, Some(client.to_owned()))
    }

    fn gitee(base: &str) -> Result<Self, AppError> {
        let mut base = Url::parse(base.trim()).map_err(|_| config_error())?;
        if base.scheme() != "https"
            || base.host().is_none()
            || !unadorned(&base)
            || base.query().is_some()
        {
            return Err(config_error());
        }
        let path = format!("{}/", base.path().trim_end_matches('/'));
        base.set_path(&path);
        Self::new(SnippetProvider::Gitee, base, None)
    }

    fn new(
        provider: SnippetProvider,
        base: Url,
        client_id: Option<String>,
    ) -> Result<Self, AppError> {
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| network())?;
        Ok(Self {
            provider,
            base,
            client_id,
            http,
        })
    }

    #[cfg(test)]
    fn provider(&self) -> SnippetProvider {
        self.provider
    }

    pub(crate) async fn begin(self) -> Result<DeviceGrant, AppError> {
        let mut fields = Vec::new();
        if let Some(client_id) = &self.client_id {
            fields.extend([("client_id", client_id.as_str()), ("scope", "gist")]);
        }
        let response = self.request("device/code", &fields).await?;
        DeviceGrant::parse(self, response, Instant::now())
    }

    pub(crate) async fn refresh(&self, session: &StoredSession) -> Result<StoredSession, AppError> {
        if self.provider != SnippetProvider::Gitee {
            return Err(expired());
        }
        let refresh = session.refresh_token().ok_or_else(expired)?;
        let response = self
            .request("refresh", &[("refresh_token", refresh)])
            .await?;
        if !response["error"].is_null() {
            return Err(expired());
        }
        StoredSession::from_response(self.provider, response, Some(refresh))
    }

    fn accepts_browser(&self, uri: &Url) -> bool {
        let path = if self.provider == SnippetProvider::Github {
            "device"
        } else {
            "authorize"
        };
        let expected = self.base.join(path).expect("known authorization path");
        uri.origin() == expected.origin()
            && uri.path() == expected.path()
            && unadorned(uri)
            && (self.provider != SnippetProvider::Github || uri.query().is_none())
    }

    async fn request(&self, path: &str, fields: &[(&str, &str)]) -> Result<Value, AppError> {
        let url = self.base.join(path).expect("fixed OAuth path");
        let (content_type, body) = if self.provider == SnippetProvider::Github {
            let encoded = form_urlencoded::Serializer::new(String::new())
                .extend_pairs(fields.iter().copied())
                .finish();
            ("application/x-www-form-urlencoded", encoded)
        } else {
            let fields = fields
                .iter()
                .copied()
                .collect::<std::collections::BTreeMap<_, _>>();
            (
                "application/json",
                serde_json::to_string(&fields).map_err(|_| network())?,
            )
        };
        let mut response = self
            .http
            .post(url)
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, content_type)
            .body(body)
            .send()
            .await
            .map_err(|_| network())?;
        match response.status() {
            StatusCode::OK | StatusCode::CREATED | StatusCode::BAD_REQUEST => {}
            StatusCode::TOO_MANY_REQUESTS => {
                return Err(error(ErrorCode::NetworkUnavailable, "snippetRateLimit"));
            }
            _ => return Err(network()),
        }
        const LIMIT: usize = 16 * 1024;
        let mut body = Zeroizing::new(Vec::new());
        while let Some(chunk) = response.chunk().await.map_err(|_| network())? {
            if chunk.len() > LIMIT - body.len() {
                return Err(network());
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map_err(|_| network())
    }
}

pub(crate) struct DeviceGrant {
    config: DeviceConfig,
    browser: Url,
    user_code: String,
    device_code: Zeroizing<String>,
    expires: Instant,
    next_poll: Instant,
    interval: Duration,
}

pub(crate) enum PollResult {
    Pending,
    Authorized(StoredSession),
}

impl DeviceGrant {
    fn parse(config: DeviceConfig, response: Value, now: Instant) -> Result<Self, AppError> {
        #[derive(Deserialize)]
        struct Challenge {
            verification_uri: String,
            user_code: String,
            device_code: String,
            expires_in: u64,
            interval: Option<u64>,
        }
        if !response["error"].is_null() {
            return Err(config_error());
        }
        let challenge: Challenge = serde_json::from_value(response).map_err(|_| network())?;
        let browser = Url::parse(&challenge.verification_uri).map_err(|_| network())?;
        if !config.accepts_browser(&browser)
            || !valid_secret(&challenge.device_code, 4096)
            || !(1..=3600).contains(&challenge.expires_in)
            || !(valid_secret(&challenge.user_code, 64)
                || config.provider == SnippetProvider::Gitee && challenge.user_code.is_empty())
        {
            return Err(network());
        }
        let interval = Duration::from_secs(challenge.interval.unwrap_or(5).clamp(1, 3600));
        Ok(Self {
            config,
            browser,
            user_code: challenge.user_code,
            device_code: Zeroizing::new(challenge.device_code),
            expires: now + Duration::from_secs(challenge.expires_in),
            next_poll: now + interval,
            interval,
        })
    }

    pub(crate) fn user_code(&self) -> &str {
        &self.user_code
    }

    pub(crate) fn browser_url(&self) -> &Url {
        &self.browser
    }

    pub(crate) fn wait(&self, now: Instant) -> Result<Duration, AppError> {
        if now >= self.expires {
            return Err(expired());
        }
        Ok(self
            .next_poll
            .min(self.expires)
            .saturating_duration_since(now))
    }

    pub(crate) async fn poll(&mut self) -> Result<PollResult, AppError> {
        if !self.wait(Instant::now())?.is_zero() {
            return Ok(PollResult::Pending);
        }
        let mut fields = vec![
            ("device_code", self.device_code.as_str()),
            ("grant_type", DEVICE_GRANT),
        ];
        let endpoint = if let Some(client_id) = &self.config.client_id {
            fields.push(("client_id", client_id));
            "oauth/access_token"
        } else {
            "token"
        };
        let response = self.config.request(endpoint, &fields).await?;
        self.receive(response, Instant::now())
    }

    fn receive(&mut self, response: Value, now: Instant) -> Result<PollResult, AppError> {
        self.wait(now)?;
        match response["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => {
                let extra = self.interval.as_secs().saturating_add(5);
                let reported = response["interval"].as_u64().unwrap_or(0);
                self.interval = Duration::from_secs(extra.max(reported).min(3600));
            }
            Some("access_denied") => {
                return Err(error(
                    ErrorCode::PermissionDenied,
                    "snippetAuthorizationDenied",
                ));
            }
            Some("expired_token" | "token_expired") => return Err(expired()),
            Some("exchange_failed") => return Err(network()),
            Some(_) => return Err(config_error()),
            None => {
                return Ok(PollResult::Authorized(StoredSession::from_response(
                    self.config.provider,
                    response,
                    None,
                )?));
            }
        }
        self.next_poll = now + self.interval;
        Ok(PollResult::Pending)
    }
}

pub(crate) struct StoredSession {
    access: Zeroizing<String>,
    refresh: Option<Zeroizing<String>>,
    expires_at: Option<u64>,
}

impl StoredSession {
    fn from_response(
        provider: SnippetProvider,
        response: Value,
        previous: Option<&str>,
    ) -> Result<Self, AppError> {
        #[derive(Deserialize)]
        struct Token {
            access_token: String,
            refresh_token: Option<String>,
            expires_in: Option<u64>,
            scope: String,
        }
        let token: Token = serde_json::from_value(response)
            .map_err(|_| error(ErrorCode::PermissionDenied, "snippetAuthorizationScope"))?;
        let required: &[&str] = match provider {
            SnippetProvider::Github => &["gist"],
            SnippetProvider::Gitee => &["gists", "user_info"],
        };
        let scopes = || {
            token
                .scope
                .split(|char: char| char == ',' || char.is_ascii_whitespace())
        };
        if !required
            .iter()
            .all(|scope| scopes().any(|granted| granted == *scope))
            || !valid_secret(&token.access_token, 4096)
        {
            return Err(error(
                ErrorCode::PermissionDenied,
                "snippetAuthorizationScope",
            ));
        }
        let refresh = token
            .refresh_token
            .or_else(|| previous.map(str::to_owned))
            .filter(|value| valid_secret(value, 2048))
            .map(Zeroizing::new);
        Ok(Self {
            access: Zeroizing::new(token.access_token),
            refresh,
            expires_at: token
                .expires_in
                .filter(|seconds| *seconds > 0)
                .map(|seconds| unix_now().saturating_add(seconds)),
        })
    }

    pub(crate) fn access_token(&self) -> &str {
        self.access.as_str()
    }

    pub(crate) fn refresh_token(&self) -> Option<&str> {
        self.refresh.as_ref().map(|token| token.as_str())
    }

    pub(crate) fn needs_refresh(&self) -> bool {
        self.expires_at
            .is_some_and(|at| at <= unix_now().saturating_add(60))
    }

    pub(crate) fn encode(&self) -> Result<Zeroizing<String>, AppError> {
        #[derive(Serialize)]
        struct Saved<'a> {
            access: &'a str,
            refresh: Option<&'a str>,
            expires_at: Option<u64>,
        }
        let mut encoded = Zeroizing::new(SESSION_PREFIX.as_bytes().to_vec());
        serde_json::to_writer(
            &mut *encoded,
            &Saved {
                access: self.access_token(),
                refresh: self.refresh_token(),
                expires_at: self.expires_at,
            },
        )
        .map_err(|_| config_error())?;
        String::from_utf8(std::mem::take(&mut *encoded))
            .map(Zeroizing::new)
            .map_err(|_| config_error())
    }

    pub(crate) fn decode(token: Zeroizing<String>) -> Result<Self, AppError> {
        #[derive(Deserialize)]
        struct Saved {
            access: String,
            refresh: Option<String>,
            expires_at: Option<u64>,
        }
        if let Some(saved) = token.strip_prefix(SESSION_PREFIX) {
            let saved: Saved = serde_json::from_str(saved).map_err(|_| config_error())?;
            return Ok(Self {
                access: Zeroizing::new(saved.access),
                refresh: saved.refresh.map(Zeroizing::new),
                expires_at: saved.expires_at,
            });
        }
        Ok(Self {
            access: token,
            refresh: None,
            expires_at: None,
        })
    }
}

fn valid_secret(value: &str, max: usize) -> bool {
    (1..=max).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_graphic())
}

fn unadorned(url: &Url) -> bool {
    url.username().is_empty() && url.password().is_none() && url.fragment().is_none()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn config_error() -> AppError {
    error(
        ErrorCode::UnsupportedConfig,
        "snippetAuthorizationConfiguration",
    )
}
fn network() -> AppError {
    error(ErrorCode::NetworkUnavailable, "snippetAuthorizationNetwork")
}
pub(crate) fn expired() -> AppError {
    error(ErrorCode::PermissionDenied, "snippetAuthorizationExpired")
}
