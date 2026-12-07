use async_trait::async_trait;
use flclash_contracts::{
    config::{ApplyEffect, ProfileInputs},
    model::{AppError, ErrorCode, ProfileId, ProfileRevision},
    ports::CorePort,
    runtime::CoreSnapshot,
};
use flclash_core_adapter::{CoreRpc, FramedCoreRpc, RpcError, RustCoreClient};

#[tokio::test]
async fn a_pending_probe_does_not_block_a_later_reply() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let (client, mut core) = tokio::io::duplex(4096);
    let rpc = FramedCoreRpc::new(client, Path::new("unused"), Duration::from_millis(250));
    let (probe_seen, first_frame) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let mut bytes = vec![0; core.read_u32_le().await.unwrap() as usize];
        core.read_exact(&mut bytes).await.unwrap();
        let probe: Value = serde_json::from_slice(&bytes).unwrap();
        probe_seen.send(()).unwrap();
        let mut bytes = vec![0; core.read_u32_le().await.unwrap() as usize];
        core.read_exact(&mut bytes).await.unwrap();
        let request: Value = serde_json::from_slice(&bytes).unwrap();
        for (id, value) in [
            (request["id"].clone(), "stop"),
            (probe["id"].clone(), "probe"),
        ] {
            let reply = serde_json::to_vec(&json!({ "id": id, "result": value })).unwrap();
            core.write_u32_le(reply.len() as u32).await.unwrap();
            core.write_all(&reply).await.unwrap();
        }
    });
    let (probe, stop) = tokio::join!(rpc.call("testGroupMemberDelay", Value::Null), async {
        first_frame.await.unwrap();
        rpc.call("stopListener", Value::Null).await
    },);
    assert_eq!(stop.unwrap(), "stop");
    assert_eq!(probe.unwrap(), "probe");
    server.await.unwrap();
}
use serde_json::{Value, json};
use std::{path::Path, sync::Mutex, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const A: &str = "9007199254740993";
const B: &str = "9007199254740995";

#[test]
fn missing_tun_default_route_is_retryable_and_keeps_its_diagnostic_field() {
    let error = AppError::from(RpcError::Remote {
        code: "tun_default_route_missing".into(),
        details: json!({"path": "tunDefaultRoute"}),
    });

    assert_eq!(error.code, ErrorCode::NetworkUnavailable);
    assert_eq!(error.field.as_deref(), Some("tunDefaultRoute"));
    assert!(error.retryable);
}

#[tokio::test]
async fn core_bootstrap_lookup_failure_is_reported_as_a_retryable_dns_error() {
    let (client, mut core) = tokio::io::duplex(4096);
    let rpc = FramedCoreRpc::new(client, Path::new("unused"), Duration::from_millis(250));
    let server = tokio::spawn(async move {
        let mut bytes = vec![0; core.read_u32_le().await.unwrap() as usize];
        core.read_exact(&mut bytes).await.unwrap();
        let request: Value = serde_json::from_slice(&bytes).unwrap();
        let reply = serde_json::to_vec(&json!({
            "id": request["id"],
            "error": {
                "code": "core_error",
                "message": "cannot resolve 'resolver.example' via bootstrap nameserver: timed out",
                "details": null
            }
        })).unwrap();
        core.write_u32_le(reply.len() as u32).await.unwrap();
        core.write_all(&reply).await.unwrap();
    });
    let error = AppError::from(rpc.call("setupConfig", Value::Null).await.unwrap_err());
    assert_eq!(error.code, ErrorCode::NetworkUnavailable);
    assert_eq!(error.field.as_deref(), Some("dnsBootstrap"));
    assert!(error.retryable);
    server.await.unwrap();
}

fn inputs(revision: &str) -> ProfileInputs {
    serde_json::from_value(json!({
        "baseRevision":revision,
        "enabledIds":[B,A],
        "sources":[
            {"id":A,"revision":"1","format":"yaml","content":"rules: ['MATCH,REJECT']"},
            {"id":B,"revision":"1","format":"yaml","content":"rules: ['MATCH,DIRECT']"}
        ],
        "overrides":{},
        "applicationRules":{"defaultRoute":{"kind":"profile"},"rules":[]}
    }))
    .unwrap()
}

#[derive(Default)]
struct FakeCore(Mutex<Runtime>);

#[derive(Default)]
struct Runtime {
    revision: Option<ProfileRevision>,
    runtime_file_bytes: Vec<u8>,
    selected: Vec<Value>,
    fail_provider: bool,
    lose_reply: bool,
}

#[async_trait]
impl CoreRpc for &FakeCore {
    async fn call(&self, method: &'static str, arguments: Value) -> Result<Value, RpcError> {
        let mut runtime = self.0.lock().unwrap();
        match method {
            "buildProfile" => {
                let sources = arguments["rewrite"]["sources"].as_array().unwrap();
                Ok(json!({
                    "document":{"rules":[if sources[0]["id"] == A {
                        "MATCH,REJECT"
                    } else {
                        "MATCH,DIRECT"
                    }]},
                    "activeSourceIds":sources.iter().map(|s| &s["id"]).collect::<Vec<_>>(),
                    "matchFallbackSource":sources[0]["id"],
                    "issues":[]
                }))
            }
            "setupConfig" | "updateConfig" => {
                let arguments = &arguments["rewrite"];
                if arguments["expected"] != json!(runtime.revision) {
                    return Err(RpcError::Remote {
                        code: "version_conflict".into(),
                        details: Value::Null,
                    });
                }
                if runtime.fail_provider {
                    return Err(RpcError::Remote {
                        code: "provider_update_error".into(),
                        details: json!({"path":"proxy-providers.feed","profileId":B}),
                    });
                }
                runtime.revision = serde_json::from_value(arguments["revision"].clone()).unwrap();
                runtime.runtime_file_bytes = serde_json::to_vec(&arguments["document"]).unwrap();
                if runtime.lose_reply {
                    return Err(RpcError::Transport);
                }
                Ok(json!({"runningRevision":runtime.revision,"effect":"reload"}))
            }
            "getConfigSnapshot" => Ok(json!({
                "runningRevision":runtime.revision,
                "observation":{
                    "status":"ready","mode":"rule","selectedNodes":runtime.selected,"nodeCount":2,
                    "traffic":{
                        "uploadBytes":"0","downloadBytes":"0","uploadRate":"0","downloadRate":"0"
                    }
                }
            })),
            _ => panic!("Unexpected RPC {method}"),
        }
    }
}

#[tokio::test]
async fn enabled_order_differs_from_rule_order() {
    let core = FakeCore::default();
    let adapter = RustCoreClient::new(&core);
    let candidate = adapter.prepare(inputs("1")).await.unwrap();
    assert_eq!(candidate.primary_profile, ProfileId(B.into()));
    assert_eq!(
        candidate.active_source_ids,
        [ProfileId(A.into()), ProfileId(B.into())]
    );
    assert_eq!(candidate.match_fallback_source, Some(ProfileId(A.into())));
    assert_eq!(
        serde_json::from_str::<Value>(&candidate.compiled_content).unwrap(),
        json!({"rules":["MATCH,REJECT"]})
    );
}

#[tokio::test]
async fn provider_failure_keeps_active_revision() {
    let core = FakeCore::default();
    let adapter = RustCoreClient::new(&core);
    let mut first = inputs("1");
    first.enabled_ids.retain(|id| id.0 == A);
    let candidate = adapter.prepare(first).await.unwrap();
    let applied = adapter.activate(None, candidate).await.unwrap();
    assert_eq!(applied.effect, ApplyEffect::Reload);
    {
        let mut runtime = core.0.lock().unwrap();
        runtime.fail_provider = true;
        runtime
            .selected
            .push(json!({"group":{"sourceId":A,"name":"exit"},"name":"node"}));
    }
    let before = adapter.snapshot().await.unwrap();
    let before_bytes = core.0.lock().unwrap().runtime_file_bytes.clone();
    let mut draft = inputs("2");
    draft.sources[1].content =
        "rules: ['MATCH,DIRECT']\nproxy-providers: {feed: {type: file}}".into();
    let candidate = adapter.prepare(draft.clone()).await.unwrap();
    let err = adapter
        .activate(before.running_revision.clone(), candidate)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    assert_eq!(err.profile_id, Some(ProfileId(B.into())));
    let after: CoreSnapshot = adapter.snapshot().await.unwrap();
    assert_eq!(after.running_revision, before.running_revision);
    assert_eq!(
        after.observation.selected_nodes,
        before.observation.selected_nodes
    );
    assert_eq!(core.0.lock().unwrap().runtime_file_bytes, before_bytes);
    assert!(draft.sources[1].content.contains("proxy-providers"));
}

#[tokio::test]
async fn stale_expectation_cannot_replace_the_commit_even_if_the_reply_is_lost() {
    let core = FakeCore::default();
    let adapter = RustCoreClient::new(&core);
    core.0.lock().unwrap().lose_reply = true;
    let candidate = adapter.prepare(inputs("1")).await.unwrap();
    let error = adapter.activate(None, candidate).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NetworkUnavailable);
    let revision = adapter.snapshot().await.unwrap().running_revision;
    assert_eq!(revision, Some(ProfileRevision("1".into())));

    core.0.lock().unwrap().lose_reply = false;
    let candidate = adapter.prepare(inputs("2")).await.unwrap();
    assert_eq!(
        adapter.activate(None, candidate).await.unwrap_err().code,
        ErrorCode::VersionConflict
    );
    assert_eq!(adapter.snapshot().await.unwrap().running_revision, revision);
}

#[tokio::test]
async fn application_route_rejection_is_typed_and_inactive_sources_are_ignored() {
    let core = FakeCore::default();
    let adapter = RustCoreClient::new(&core);
    let mut inputs = inputs("1");
    inputs.enabled_ids = vec![ProfileId(A.into())];
    inputs.sources[1].content = "this is never compiled".into();
    let candidate = adapter.prepare(inputs.clone()).await.unwrap();
    assert_eq!(candidate.active_source_ids, [ProfileId(A.into())]);

    inputs.application_rules.default_route = flclash_contracts::config::ApplicationRoute::Direct {};
    let error = adapter.prepare(inputs).await.err().unwrap();
    assert_eq!(error.code, ErrorCode::UnsupportedConfig);
    assert_eq!(error.field.as_deref(), Some("applicationRules"));
}

#[tokio::test]
async fn framed_rpc_correlates_the_reply_after_an_unsolicited_event() {
    let (client, mut peer) = tokio::io::duplex(4096);
    let rpc = FramedCoreRpc::new(client, Path::new("unused"), Duration::from_secs(2));
    let server = tokio::spawn(async move {
        let length = peer.read_u32_le().await.unwrap() as usize;
        let mut bytes = vec![0; length];
        peer.read_exact(&mut bytes).await.unwrap();
        let call: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(call["method"], "getConfigSnapshot");
        for frame in [
            json!({"method":"message","arguments":[]}),
            json!({"id":call["id"],"result":{"runningRevision":"42"}}),
        ] {
            let bytes = serde_json::to_vec(&frame).unwrap();
            peer.write_u32_le(bytes.len() as u32).await.unwrap();
            peer.write_all(&bytes).await.unwrap();
        }
    });
    let result = rpc.call("getConfigSnapshot", Value::Null).await.unwrap();
    assert_eq!(result["runningRevision"], "42");
    server.await.unwrap();
}

#[tokio::test]
async fn activation_receipt_keeps_the_prepared_source_diagnostics() {
    let core = FakeCore::default();
    let adapter = RustCoreClient::new(&core);
    let mut draft = inputs("1");
    draft.sources.truncate(1);
    let candidate = adapter.prepare(draft).await.unwrap();
    assert_eq!(candidate.primary_profile, ProfileId(B.into()));
    assert_eq!(candidate.issues[0].profile_id, Some(ProfileId(B.into())));
    let receipt = adapter.activate(None, candidate).await.unwrap();
    assert_eq!(receipt.active_source_ids, [ProfileId(A.into())]);
    assert_eq!(receipt.issues[0].profile_id, Some(ProfileId(B.into())));
}
