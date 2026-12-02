use std::time::Duration;

use flclash_contracts::backup::SnippetProvider;
use serde_json::json;
use tokio::time::Instant;
use url::Url;

use super::{DeviceConfig, DeviceGrant, PollResult};

#[test]
fn gitee_broker_posts_device_and_refresh_secrets_in_json() {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
    };

    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = Url::parse(&format!("http://{}/oauth/", server.local_addr().unwrap())).unwrap();
    let verification = base.join("authorize?state=test-state").unwrap();
    let fixture = thread::spawn(move || {
        for (route, request_body, response) in [
            (
                "device/code",
                json!({}),
                json!({
                    "verification_uri": verification.as_str(), "user_code": "",
                    "device_code":"test-device", "expires_in":100, "interval":5
                }),
            ),
            (
                "token",
                json!({"device_code":"test-device","grant_type":super::DEVICE_GRANT}),
                json!({
                    "scope":"gists user_info", "access_token":"test-one","refresh_token":"refresh-one","expires_in":60
                }),
            ),
            (
                "refresh",
                json!({"refresh_token":"refresh-one"}),
                json!({
                    "scope":"gists,user_info", "access_token":"test-two","refresh_token":"refresh-two","expires_in":3600
                }),
            ),
        ] {
            let (mut stream, _) = server.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut read = BufReader::new(&mut stream);
            let mut line = String::new();
            read.read_line(&mut line).unwrap();
            assert!(line.starts_with(&format!("POST /oauth/{route} ")));
            let mut length = 0;
            loop {
                line.clear();
                read.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            read.read_exact(&mut body).unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                request_body
            );
            let response = response.to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",
                response.len()
            )
            .unwrap();
        }
    });

    tauri::async_runtime::block_on(async {
        let configuration = DeviceConfig::new(SnippetProvider::Gitee, base, None).unwrap();
        let mut grant = configuration.clone().begin().await.unwrap();
        assert!(matches!(grant.poll().await.unwrap(), PollResult::Pending));
        grant.next_poll = Instant::now();
        let PollResult::Authorized(first) = grant.poll().await.unwrap() else {
            panic!("missing grant")
        };
        assert_eq!(first.access_token(), "test-one");
        assert!(first.needs_refresh());
        let refreshed = configuration.refresh(&first).await.unwrap();
        assert_eq!(refreshed.access_token(), "test-two");
        assert_eq!(refreshed.refresh_token(), Some("refresh-two"));
        assert!(!refreshed.needs_refresh());
    });
    fixture.join().unwrap();
}

#[test]
fn github_challenge_honors_poll_intervals_and_rejects_untrusted_urls() {
    let config = DeviceConfig::github("test-client").unwrap();
    let mut response = json!({
        "verification_uri": "https://github.com/login/device",
        "user_code": "9234-TEST",
        "device_code": "secret-device-code",
        "expires_in": 45,
        "interval": 5,
    });
    let now = Instant::now();
    let mut grant = DeviceGrant::parse(config.clone(), response.clone(), now).unwrap();
    assert_eq!(grant.user_code(), "9234-TEST");
    assert_eq!(grant.wait(now).unwrap(), Duration::from_secs(5));
    let polled = now + Duration::from_secs(5);
    assert!(matches!(
        grant
            .receive(json!({"error":"slow_down","interval":12}), polled)
            .unwrap(),
        PollResult::Pending,
    ));
    assert_eq!(grant.wait(polled).unwrap(), Duration::from_secs(12));
    assert_eq!(
        grant
            .wait(now + Duration::from_secs(45))
            .unwrap_err()
            .field
            .as_deref(),
        Some("snippetAuthorizationExpired"),
    );
    response["verification_uri"] = json!("https://github.com.example.invalid/login/device");
    assert!(DeviceGrant::parse(config, response, now).is_err());
}

#[test]
fn gitee_requires_both_scopes_and_keeps_refresh_credentials_out_of_the_browser_grant() {
    let config = DeviceConfig::gitee("https://example.invalid/gitee/").unwrap();
    assert_eq!(config.provider(), SnippetProvider::Gitee);
    let now = Instant::now();
    let response = json!({
        "verification_uri": "https://example.invalid/gitee/authorize?state=one-time-state",
        "user_code": "",
        "device_code": "secret-broker-device-code",
        "expires_in": 90,
    });
    let mut grant = DeviceGrant::parse(config, response, now).unwrap();
    assert_eq!(
        grant.browser_url(),
        &Url::parse("https://example.invalid/gitee/authorize?state=one-time-state").unwrap()
    );
    let granted = json!({
        "access_token": "test-access",
        "refresh_token": "test-refresh",
        "expires_in": 60,
        "scope": "gists",
    });
    assert_eq!(
        grant
            .receive(granted.clone(), now)
            .err()
            .unwrap()
            .field
            .as_deref(),
        Some("snippetAuthorizationScope")
    );
    let mut granted = granted;
    granted["scope"] = json!("gists,user_info");
    let PollResult::Authorized(token) = grant.receive(granted, now).unwrap() else {
        panic!("missing authorization")
    };
    assert_eq!(token.access_token(), "test-access");
    let remembered = token.encode().unwrap();
    let reopened = super::StoredSession::decode(remembered).unwrap();
    assert_eq!(reopened.access_token(), "test-access");
    assert_eq!(reopened.refresh_token(), Some("test-refresh"));
}
