use flclash::{core::Core, profile::MAX_PROFILE_BYTES};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::JoinHandle;

async fn call(core: &Core, method: &str, arguments: Value) -> Value {
    let call =
        serde_json::to_vec(&json!({"id":"review","method":method,"arguments":arguments})).unwrap();
    serde_json::from_slice(&Box::pin(core.invoke(&call, core.next_sequence())).await).unwrap()
}

async fn initialized(home: &Path) -> Arc<Core> {
    let core = Core::new();
    assert_eq!(
        call(&core, "initClash", json!({"home-dir":home})).await["result"],
        true
    );
    core
}

async fn compile(core: &Core, sources: Value) -> Value {
    let reply = call(core, "buildProfile", json!({"rewrite":{"sources":sources}})).await;
    if let Some(path) = reply["file"].as_str() {
        let path = Path::new(path);
        assert_eq!(
            path.parent(),
            Some(core.home.read().join("responses").as_path())
        );
        return serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    }
    reply
}

async fn activate(core: &Core, before: Option<&str>, next: &str, reply: &Value) -> Value {
    assert!(
        reply.get("error").is_none(),
        "compile error: {:?}",
        reply["error"]
    );
    call(
        core,
        "setupConfig",
        json!({"rewrite":{
            "expected":before,"revision":next,"document":reply["result"]["document"]
        }}),
    )
    .await
}

async fn original(core: &Core) {
    let reply = compile(core, json!([{"id":"1","yaml":"rules: [\"MATCH,DIRECT\"]"}])).await;
    assert_eq!(
        activate(core, None, "1", &reply).await["result"]["runningRevision"],
        "1"
    );
}

async fn peer(
    body: &'static str,
    required_user_agent: Option<&'static str>,
) -> (std::net::SocketAddr, JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") && request.len() < 8192 {
                match socket.read_u8().await {
                    Ok(byte) => request.push(byte),
                    Err(_) => break,
                }
            }
            let status = if required_user_agent.is_none_or(|ua| {
                String::from_utf8_lossy(&request).lines().any(|line| {
                    line.split_once(':').is_some_and(|(name, val)| {
                        name.eq_ignore_ascii_case("user-agent") && val.trim() == ua
                    })
                })
            }) {
                "200 OK"
            } else {
                "403 Forbidden"
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    (address, handle)
}

#[cfg(windows)]
#[tokio::test]
async fn failed_replacement_restores_implicit_rule_mode() {
    use std::os::windows::fs::OpenOptionsExt;

    let home = tempfile::tempdir().unwrap();
    let core = initialized(home.path()).await;
    original(&core).await;
    let before = call(&core, "getConfigSnapshot", Value::Null).await;
    let path = home.path().join("config.yaml");
    let bytes = std::fs::read(&path).unwrap();
    let guard = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&path)
        .unwrap();
    let compiled = compile(
        &core,
        json!([{"id":"1","yaml":"mode: direct\nrules: ['MATCH,REJECT']"}]),
    )
    .await;
    let reply = activate(&core, Some("1"), "2", &compiled).await;
    let after = call(&core, "getConfigSnapshot", Value::Null).await;
    let unchanged = std::fs::read(&path).unwrap() == bytes;
    drop(guard);
    core.shutdown().await;
    assert!(
        reply.get("error").is_some() && unchanged && before == after,
        "before={before} rejected={reply} after={after} file_unchanged={unchanged}"
    );
}

#[tokio::test]
async fn updated_file_provider_payload_is_part_of_the_accepted_revision() {
    let home = tempfile::tempdir().unwrap();
    let core = initialized(home.path()).await;
    let path = home.path().join("nodes.yaml");
    let payload = |name| {
        format!("proxies: [{{name: {name}, type: socks5, server: 127.0.0.1, port: 1080}}]\n")
    };
    let group_name = "flclash-1-exit";
    let yaml = "proxy-providers: {nodes: {type: file, path: nodes.yaml}}\nproxy-groups: [{name: exit, type: select, use: [nodes]}]\nrules: ['MATCH,exit']";
    std::fs::write(&path, payload("old")).unwrap();
    let compiled = compile(&core, json!([{"id":"1","yaml":yaml}])).await;
    assert_eq!(
        activate(&core, None, "1", &compiled).await["result"]["runningRevision"],
        "1"
    );
    let before = call(&core, "getProxies", Value::Null).await;
    std::fs::write(&path, payload("new")).unwrap();
    let reply = activate(&core, Some("1"), "2", &compiled).await;
    let after = call(&core, "getProxies", Value::Null).await;
    core.shutdown().await;
    assert_eq!(
        before["result"]["proxies"][group_name]["all"],
        json!(["flclash-1-old"])
    );
    assert_eq!(
        after["result"]["proxies"][group_name]["all"],
        json!(["flclash-1-new"]),
        "apply={reply}"
    );
}

#[tokio::test]
async fn first_activation_can_fetch_via_a_candidate_group() {
    let payload = "proxies: [{name: external, type: socks5, server: 127.0.0.1, port: 1080}]\n";
    let (address, peer) = peer(payload, None).await;
    let home = tempfile::tempdir().unwrap();
    let core = initialized(home.path()).await;
    let yaml = format!("proxy-providers: {{feed: {{type: http, proxy: fetch, url: 'http://{address}/feed'}}}}\nproxy-groups: [{{name: fetch, type: select, proxies: [DIRECT]}}]\nrules: ['MATCH,DIRECT']");
    let compiled = compile(&core, json!([{"id":"1","yaml":yaml}])).await;
    let reply = activate(&core, None, "1", &compiled).await;
    core.shutdown().await;
    peer.abort();
    assert_eq!(reply["result"]["runningRevision"], "1", "{reply}");
}

#[tokio::test]
async fn failed_candidate_discards_new_provider_cache() {
    let payload = "proxies: [{name: external, type: socks5, server: 127.0.0.1, port: 1080}]\n";
    let (address, peer) = peer(payload, None).await;
    let home = tempfile::tempdir().unwrap();
    let core = initialized(home.path()).await;
    original(&core).await;
    let good = format!("proxy-providers: {{feed: {{type: http, url: 'http://{address}/feed'}}}}\nrules: ['MATCH,DIRECT']");
    let missing = "proxy-providers: {missing: {type: file, path: missing.yaml}}";
    let compiled = compile(
        &core,
        json!([{"id":"2","yaml":good},{"id":"3","yaml":missing}]),
    )
    .await;
    let cache = compiled["result"]["document"]["proxy-providers"]["flclash-2-feed"]["path"]
        .as_str()
        .unwrap();
    let reply = activate(&core, Some("1"), "2", &compiled).await;
    let leftover = home.path().join(cache).exists();
    core.shutdown().await;
    peer.abort();
    assert!(
        reply.get("error").is_some() && !leftover,
        "reply={reply} candidate_cache_exists={leftover}"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn failed_file_provider_apply_recovers_the_original_payload() {
    use std::os::windows::fs::OpenOptionsExt;

    let home = tempfile::tempdir().unwrap();
    let core = initialized(home.path()).await;
    let input = home.path().join("nodes.yaml");
    let config = home.path().join("config.yaml");
    let payload = |name| {
        format!("proxies: [{{name: {name}, type: socks5, server: 127.0.0.1, port: 1080}}]\n")
    };
    let yaml = "proxy-providers: {nodes: {type: file, path: nodes.yaml}}\nproxy-groups: [{name: exit, type: select, use: [nodes]}]\nrules: ['MATCH,exit']";
    let compiled = compile(&core, json!([{"id":"1","yaml":yaml}])).await;
    std::fs::write(&input, payload("original")).unwrap();
    assert_eq!(
        activate(&core, None, "1", &compiled).await["result"]["runningRevision"],
        "1"
    );
    let before = std::fs::read(&config).unwrap();
    std::fs::write(&input, payload("draft")).unwrap();
    let guard = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&config)
        .unwrap();
    let rejected = activate(&core, Some("1"), "2", &compiled).await;
    assert!(rejected.get("error").is_some(), "{rejected}");
    assert_eq!(std::fs::read(&config).unwrap(), before);
    let running = call(&core, "getProxies", Value::Null).await;
    assert_eq!(
        running["result"]["proxies"]["flclash-1-exit"]["all"],
        json!(["flclash-1-original"])
    );
    let cache_files = std::fs::read_dir(home.path().join("providers/rewrite"))
        .unwrap()
        .count();
    assert_eq!(cache_files, 1);
    drop(guard);
    core.shutdown().await;

    let restarted = initialized(home.path()).await;
    let recovered = call(
        &restarted,
        "setupConfig",
        json!({"rewrite":{"recover":true}}),
    )
    .await;
    assert_eq!(recovered["result"], true, "{recovered}");
    let running = call(&restarted, "getProxies", Value::Null).await;
    assert_eq!(
        running["result"]["proxies"]["flclash-1-exit"]["all"],
        json!(["flclash-1-original"])
    );
    assert_eq!(*std::fs::read_to_string(&input).unwrap(), payload("draft"));
    restarted.shutdown().await;
}

#[tokio::test]
async fn remote_provider_payload_is_loaded_when_reload_returns() {
    let (address, server) = peer(
        "proxies: [{name: installed, type: socks5, server: 127.0.0.1, port: 1080}]\n",
        None,
    )
    .await;
    let home = tempfile::tempdir().unwrap();
    let core = initialized(home.path()).await;
    original(&core).await;
    let yaml = format!("proxy-providers: {{feed: {{type: http, url: 'http://{address}/feed'}}}}\nproxy-groups: [{{name: exit, type: select, use: [feed]}}]\nrules: ['MATCH,exit']");
    let compiled = compile(&core, json!([{"id":"1","yaml":yaml}])).await;
    let reply = activate(&core, Some("1"), "2", &compiled).await;
    assert_eq!(reply["result"]["runningRevision"], "2", "{reply}");
    let running = call(&core, "getProxies", Value::Null).await;
    assert_eq!(
        running["result"]["proxies"]["flclash-1-exit"]["all"],
        json!(["flclash-1-installed"])
    );
    core.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn recovery_accepts_http_rule_cache_above_the_profile_limit() {
    let (address, server) = peer("example.test\n#", None).await;
    let home = tempfile::tempdir().unwrap();
    let core = initialized(home.path()).await;
    let yaml = format!(
        "rule-providers: {{feed: {{type: http, behavior: domain, format: text, url: 'http://{address}/feed', interval: 3600}}}}\nrules: ['RULE-SET,feed,REJECT', 'MATCH,DIRECT']"
    );
    let compiled = compile(&core, json!([{"id":"1","yaml":yaml}])).await;
    let cache_path = home.path().join(
        compiled["result"]["document"]["rule-providers"]["flclash-1-feed"]["path"]
            .as_str()
            .unwrap(),
    );
    let applied = activate(&core, None, "1", &compiled).await;
    core.shutdown().await;
    server.abort();
    assert_eq!(applied["result"]["runningRevision"], "1", "{applied}");
    let _ = server.await;

    let runtime_path = home.path().join("config.yaml");
    let runtime = std::fs::read(&runtime_path).unwrap();
    let cache = std::fs::OpenOptions::new()
        .write(true)
        .open(cache_path)
        .unwrap();
    // The zero-filled tail extends the final text comment.
    cache.set_len(MAX_PROFILE_BYTES + 1).unwrap();
    let reopened = initialized(home.path()).await;
    let recover = json!({"rewrite":{"recover":true}});
    let recovered = call(&reopened, "setupConfig", recover.clone()).await;
    let snapshot = call(&reopened, "getConfigSnapshot", Value::Null).await;
    reopened.shutdown().await;
    assert_eq!(recovered["result"], true, "{recovered}");
    assert_eq!(snapshot["result"]["runningRevision"], "1", "{snapshot}");

    let oversized = 256 * 1024 * 1024 + 1;
    cache.set_len(oversized).unwrap();
    let reopened = initialized(home.path()).await;
    let rejected = call(&reopened, "setupConfig", recover).await;
    reopened.shutdown().await;
    assert_eq!(
        rejected["error"]["code"], "provider_update_error",
        "{rejected}"
    );
    assert_eq!(
        rejected["error"]["details"]["providerName"],
        "flclash-1-feed"
    );
    assert_eq!(
        rejected["error"]["message"],
        "HTTP provider cache exceeds 256 MiB"
    );
    assert_eq!(cache.metadata().unwrap().len(), oversized);
    assert_eq!(std::fs::read(&runtime_path).unwrap(), runtime);
}

#[cfg(windows)]
#[tokio::test]
async fn rejected_http_provider_revision_leaves_no_candidate_cache() {
    use std::os::windows::fs::OpenOptionsExt;

    let (address, server) = peer(
        "proxies: [{name: candidate, type: socks5, server: 127.0.0.1, port: 1080}]\n",
        None,
    )
    .await;
    let home = tempfile::tempdir().unwrap();
    let core = initialized(home.path()).await;
    original(&core).await;
    let config = home.path().join("config.yaml");
    let old = std::fs::read(&config).unwrap();
    let guard = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&config)
        .unwrap();
    let yaml = format!("proxy-providers: {{feed: {{type: http, url: 'http://{address}/feed', interval: 3600}}}}\nrules: ['MATCH,REJECT']");
    let compiled = compile(&core, json!([{"id":"1","yaml":yaml}])).await;
    let rejected = activate(&core, Some("1"), "2", &compiled).await;
    assert!(
        rejected["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("Commit")),
        "{rejected}"
    );
    assert_eq!(std::fs::read(&config).unwrap(), old);
    assert_eq!(
        std::fs::read_dir(home.path().join("providers/rewrite"))
            .unwrap()
            .count(),
        0
    );
    drop(guard);
    core.shutdown().await;
    server.abort();
}
