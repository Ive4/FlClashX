use async_trait::async_trait;
use flclash_contracts::{
    model::{AppError, ErrorCode, GroupOrNode, GroupRef, NodeRef, ProfileId, ProfileRevision},
    runtime::{ActiveConfig, CoreReply, NodeSummary},
};
use flclash_core_adapter::{CoreRpc, FramedCoreRpc, RpcError, nodes::CoreNodes};
use serde_json::{Value, json};
use std::{collections::VecDeque, path::Path, sync::Mutex, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SOURCE: &str = "9007199254740993";
const EXIT: &str = "flclash-9007199254740993-exit";
const NODE_NAME: &str = " 🇭🇰 /?#%\\\" ";
const NODE: &str = "flclash-9007199254740993- 🇭🇰 /?#%\\\" ";
const URL: &str = "http://127.0.0.1:9876/generate_204";

struct Call {
    method: &'static str,
    arguments: Value,
    result: Result<Value, RpcError>,
}

fn call(method: &'static str, arguments: Value, result: Value) -> Call {
    Call {
        method,
        arguments,
        result: Ok(result),
    }
}

struct ScriptedCore(Mutex<VecDeque<Call>>);

impl ScriptedCore {
    fn new(calls: impl IntoIterator<Item = Call>) -> Self {
        Self(Mutex::new(calls.into_iter().collect()))
    }

    fn assert_finished(&self) {
        assert!(self.0.lock().unwrap().is_empty(), "missing Core calls");
    }
}

#[async_trait]
impl CoreRpc for ScriptedCore {
    async fn call(&self, method: &'static str, arguments: Value) -> Result<Value, RpcError> {
        let mut calls = self.0.lock().unwrap();
        let call = calls
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected {method}"));
        assert_eq!(method, call.method);
        assert_eq!(arguments, call.arguments, "{method}");
        call.result
    }
}

fn config(revision: Option<&str>) -> ActiveConfig {
    ActiveConfig {
        primary_profile: Some(ProfileId("42".into())),
        active_source_ids: vec![ProfileId(SOURCE.into()), ProfileId("42".into())],
        saved_revision: Some(ProfileRevision("9".into())),
        running_revision: revision.map(|value| ProfileRevision(value.into())),
        latest_apply: None,
    }
}

fn group_ref(source: &str, name: &str) -> GroupRef {
    GroupRef {
        source_id: ProfileId(source.into()),
        name: name.into(),
    }
}

fn node_ref(group: &GroupRef, name: &str) -> NodeRef {
    NodeRef {
        group: group.clone(),
        name: name.into(),
    }
}

fn snapshot(revision: Option<&str>) -> Call {
    call(
        "getConfigSnapshot",
        Value::Null,
        json!({
            "runningRevision": revision,
            "observation": {
                "status": if revision.is_some() { "ready" } else { "stopped" },
                "mode":"rule","selectedNodes":[],"nodeCount":2,
                "traffic":{"uploadBytes":"0","downloadBytes":"0","uploadRate":"0","downloadRate":"0"}
            }
        }),
    )
}

fn proxy(name: &str, kind: &str) -> Value {
    json!({"name":name,"type":kind,"alive":true,"history":[],"udp":true,"provider-name":""})
}

fn group(name: &str, kind: &str, members: &[&str], current: Option<&str>) -> Value {
    let mut proxy = proxy(name, kind);
    proxy["all"] = json!(members);
    proxy["hidden"] = json!(false);
    proxy["icon"] = json!("");
    if let Some(current) = current {
        proxy["now"] = json!(current);
    }
    proxy
}

fn proxies(groups: &[Value], nodes: &[Value]) -> Value {
    let all: Vec<_> = groups.iter().map(|entry| &entry["name"]).collect();
    let entries: serde_json::Map<_, _> = groups
        .iter()
        .chain(nodes)
        .map(|entry| (entry["name"].as_str().unwrap().into(), entry.clone()))
        .collect();
    json!({"all":all,"proxies":entries})
}

fn exit_group(kind: &str, current: &str) -> Value {
    group(EXIT, kind, &["DIRECT", NODE], Some(current))
}

fn exit_listing(entry: Value) -> Value {
    proxies(
        &[entry],
        &[proxy("DIRECT", "Direct"), proxy(NODE, "Socks5")],
    )
}

fn get_proxies(result: Value) -> Call {
    call("getProxies", Value::Null, result)
}

fn change_verified(result: Value) -> Call {
    call(
        "changeProxyVerified",
        json!({"group-name":EXIT,"proxy-name":NODE}),
        result,
    )
}

fn delay(name: &str, url: &str, result: Value) -> Call {
    delay_in_group(EXIT, name, url, result)
}

fn delay_in_group(group_name: &str, name: &str, url: &str, result: Value) -> Call {
    call(
        "testGroupMemberDelay",
        json!({"group-name":group_name,"proxy-name":name,"test-url":url,"timeout":0}),
        result,
    )
}

#[tokio::test]
async fn reads_ordered_source_groups_and_only_observed_delays() {
    let mut measured = proxy("flclash-42-flclash-9007199254740993-node", "Vless");
    measured["delay"] = json!(99);
    let mut automatic = group(
        "flclash-42-exit",
        "URLTest",
        &["flclash-42-flclash-9007199254740993-node"],
        Some("flclash-42-flclash-9007199254740993-node"),
    );
    automatic["fixed"] = json!("");
    automatic["memberDelays"] = json!([37]);
    automatic["testUrl"] = json!(URL);
    let mut global = group("GLOBAL", "Selector", &[EXIT], Some(EXIT));
    global["hidden"] = json!(true);
    let mut hidden = group("flclash-42-hidden", "Selector", &["DIRECT"], Some("DIRECT"));
    hidden["hidden"] = json!(true);
    let entries = proxies(
        &[
            global,
            group(EXIT, "Selector", &[NODE, "DIRECT"], Some(NODE)),
            hidden,
            automatic,
            group(
                "flclash-42-balanced",
                "LoadBalance",
                &["DIRECT"],
                Some("DIRECT"),
            ),
            group("flclash-42-empty", "Selector", &[], None),
        ],
        &[
            proxy("DIRECT", "Direct"),
            json!({"name":NODE,"type":"Socks5","provider-name":"flclash-9007199254740993-feed"}),
            measured,
            group(
                "flclash-42-unlisted",
                "Selector",
                &["DIRECT"],
                Some("DIRECT"),
            ),
        ],
    );
    let rpc = ScriptedCore::new([
        snapshot(Some("5")),
        get_proxies(entries),
        snapshot(Some("5")),
    ]);
    let groups = CoreNodes::new(&rpc, &config(Some("5")))
        .read_groups()
        .await
        .unwrap();
    let exit_a = group_ref(SOURCE, "exit");
    let exit_b = group_ref("42", "exit");
    assert_eq!(
        groups.iter().map(|entry| &entry.group).collect::<Vec<_>>(),
        [
            &exit_a,
            &exit_b,
            &group_ref("42", "balanced"),
            &group_ref("42", "empty")
        ]
    );
    assert_eq!(
        groups[0].nodes,
        [
            NodeSummary {
                node: node_ref(&exit_a, NODE_NAME),
                delay_ms: None
            },
            NodeSummary {
                node: node_ref(&exit_a, "DIRECT"),
                delay_ms: None
            },
        ]
    );
    assert_eq!(groups[0].selected, Some(node_ref(&exit_a, NODE_NAME)));
    let automatic_node = node_ref(&exit_b, "flclash-9007199254740993-node");
    assert_eq!(
        groups[1].nodes,
        [NodeSummary {
            node: automatic_node.clone(),
            delay_ms: Some(37)
        }]
    );
    assert_eq!(groups[1].selected, Some(automatic_node));
    assert_eq!(groups[2].selected, None);
    assert!(groups[3].nodes.is_empty());
    assert_eq!(groups[3].selected, None);
    rpc.assert_finished();
}

#[tokio::test]
async fn no_running_revision_reads_empty_groups() {
    let rpc = ScriptedCore::new([snapshot(None)]);
    assert!(
        CoreNodes::new(&rpc, &config(None))
            .read_groups()
            .await
            .unwrap()
            .is_empty()
    );
    rpc.assert_finished();
}

#[tokio::test]
async fn missing_snapshot_revision_is_not_an_empty_configuration() {
    let mut reply = snapshot(None).result.unwrap();
    reply.as_object_mut().unwrap().remove("runningRevision");
    let rpc = ScriptedCore::new([call("getConfigSnapshot", Value::Null, reply)]);
    let result = CoreNodes::new(&rpc, &config(None)).read_groups().await;
    assert_eq!(result.unwrap_err(), AppError::from(RpcError::Protocol));
    rpc.assert_finished();
}

#[tokio::test]
async fn group_read_drops_data_from_a_superseded_revision() {
    let rpc = ScriptedCore::new([
        snapshot(Some("5")),
        get_proxies(exit_listing(exit_group("Selector", "DIRECT"))),
        snapshot(Some("6")),
    ]);
    let result = CoreNodes::new(&rpc, &config(Some("5"))).read_groups().await;
    assert_eq!(result.unwrap_err().code, ErrorCode::VersionConflict);
    rpc.assert_finished();
}

#[tokio::test]
async fn provider_refresh_can_leave_the_current_member_temporarily_unknown() {
    let entries = exit_listing(exit_group("Selector", "removed by refresh"));
    let rpc = ScriptedCore::new([
        snapshot(Some("5")),
        get_proxies(entries),
        snapshot(Some("5")),
    ]);
    let groups = CoreNodes::new(&rpc, &config(Some("5")))
        .read_groups()
        .await
        .unwrap();
    rpc.assert_finished();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].nodes.len(), 2);
    assert!(groups[0].selected.is_none());
}

#[tokio::test]
async fn malformed_proxy_data_cannot_become_a_group_read() {
    let mut invalid_current = exit_group("Selector", "DIRECT");
    invalid_current["now"] = json!(42);
    for entries in [
        Value::Null,
        json!({"proxies":{}}),
        json!({"all":[EXIT],"proxies":{}}),
        proxies(&[proxy(EXIT, "Selector")], &[]),
        proxies(
            &[exit_group("Selector", "DIRECT")],
            &[proxy("DIRECT", "Direct")],
        ),
        exit_listing(invalid_current),
        proxies(
            &[group(EXIT, "Selector", &["flclash-42-node"], None)],
            &[proxy("flclash-42-node", "Socks5")],
        ),
    ] {
        let rpc = ScriptedCore::new([
            snapshot(Some("5")),
            get_proxies(entries),
            snapshot(Some("5")),
        ]);
        let result = CoreNodes::new(&rpc, &config(Some("5"))).read_groups().await;
        assert_eq!(result.unwrap_err(), AppError::from(RpcError::Protocol));
    }
}

#[tokio::test]
async fn built_in_and_source_member_collision_cannot_share_a_node_ref() {
    let scoped_direct = "flclash-9007199254740993-DIRECT";
    let entries = proxies(
        &[group(
            EXIT,
            "Selector",
            &["DIRECT", scoped_direct],
            Some("DIRECT"),
        )],
        &[proxy("DIRECT", "Direct"), proxy(scoped_direct, "Socks5")],
    );
    let rpc = ScriptedCore::new([
        snapshot(Some("5")),
        get_proxies(entries),
        snapshot(Some("5")),
    ]);
    let result = CoreNodes::new(&rpc, &config(Some("5"))).read_groups().await;
    assert_eq!(result.unwrap_err().code, ErrorCode::UnsupportedConfig);
}

#[tokio::test]
async fn selector_accepts_an_authoritative_ack_without_second_membership_read() {
    for changed in [true, false] {
        let before = if changed { "DIRECT" } else { NODE };
        let rpc = ScriptedCore::new([
            snapshot(Some("5")),
            get_proxies(exit_listing(exit_group("Selector", before))),
            snapshot(Some("5")),
            change_verified(json!({"message":"","changed":changed})),
            snapshot(Some("5")),
        ]);
        let node = node_ref(&group_ref(SOURCE, "exit"), NODE_NAME);
        let reply = CoreNodes::new(&rpc, &config(Some("5")))
            .select_node(node.clone())
            .await;
        assert_eq!(reply.unwrap(), CoreReply::NodeSelected { node });
        rpc.assert_finished();
    }
}

#[tokio::test]
async fn both_automatic_groups_accept_the_core_confirmed_pin() {
    let node = node_ref(&group_ref(SOURCE, "exit"), NODE_NAME);
    for kind in ["URLTest", "Fallback"] {
        let mut before = exit_group(kind, "DIRECT");
        before["fixed"] = json!("");
        let rpc = ScriptedCore::new([
            snapshot(Some("5")),
            get_proxies(exit_listing(before)),
            snapshot(Some("5")),
            change_verified(json!({"message":"","changed":true})),
            snapshot(Some("5")),
        ]);
        let result = CoreNodes::new(&rpc, &config(Some("5")))
            .select_node(node.clone())
            .await;
        assert_eq!(
            result.unwrap(),
            CoreReply::NodeSelected { node: node.clone() }
        );
        rpc.assert_finished();
    }
}

#[tokio::test]
async fn unlisted_members_and_nonselectable_groups_never_send_a_change() {
    for (kind, reference) in [
        (
            "LoadBalance",
            node_ref(&group_ref(SOURCE, "exit"), NODE_NAME),
        ),
        ("Selector", node_ref(&group_ref(SOURCE, "exit"), "")),
        ("Selector", node_ref(&group_ref(SOURCE, "exit"), NODE)),
        ("Selector", node_ref(&group_ref("42", "exit"), NODE_NAME)),
    ] {
        let rpc = ScriptedCore::new([
            snapshot(Some("5")),
            get_proxies(exit_listing(exit_group(kind, "DIRECT"))),
            snapshot(Some("5")),
        ]);
        let result = CoreNodes::new(&rpc, &config(Some("5")))
            .select_node(reference)
            .await;
        assert_eq!(result.unwrap_err().code, ErrorCode::ValidationFailed);
        rpc.assert_finished();
    }
}

#[tokio::test]
async fn rejected_or_malformed_change_never_acknowledges_selection() {
    for (response, code) in [
        (
            json!({"message":"proxy not exist","changed":false}),
            ErrorCode::ValidationFailed,
        ),
        (
            json!({"message":"","changed":"true"}),
            ErrorCode::NetworkUnavailable,
        ),
        (json!({"message":""}), ErrorCode::NetworkUnavailable),
        (Value::Null, ErrorCode::NetworkUnavailable),
    ] {
        let rpc = ScriptedCore::new([
            snapshot(Some("5")),
            get_proxies(exit_listing(exit_group("Selector", "DIRECT"))),
            snapshot(Some("5")),
            change_verified(response),
            snapshot(Some("5")),
        ]);
        let node = node_ref(&group_ref(SOURCE, "exit"), NODE_NAME);
        let result = CoreNodes::new(&rpc, &config(Some("5")))
            .select_node(node)
            .await;
        assert_eq!(result.unwrap_err().code, code);
        rpc.assert_finished();
    }
}

#[tokio::test]
async fn a_provider_insertion_rejected_by_core_does_not_reach_legacy_selection() {
    let mut rejected = change_verified(Value::Null);
    rejected.result = Err(RpcError::Remote {
        code: "unsupported_config".into(),
        details: Value::Null,
    });
    let rpc = ScriptedCore::new([
        snapshot(Some("5")),
        get_proxies(exit_listing(exit_group("Selector", "DIRECT"))),
        snapshot(Some("5")),
        rejected,
        snapshot(Some("5")),
    ]);
    let node = node_ref(&group_ref(SOURCE, "exit"), NODE_NAME);
    let result = CoreNodes::new(&rpc, &config(Some("5")))
        .select_node(node)
        .await;
    assert_eq!(result.unwrap_err().code, ErrorCode::UnsupportedConfig);
    rpc.assert_finished();
}

#[tokio::test]
async fn old_revision_never_reaches_selection_even_after_fetching_members() {
    let node = node_ref(&group_ref(SOURCE, "exit"), NODE_NAME);
    for rpc in [
        ScriptedCore::new([snapshot(Some("6"))]),
        ScriptedCore::new([
            snapshot(Some("5")),
            get_proxies(exit_listing(exit_group("Selector", "DIRECT"))),
            snapshot(Some("6")),
        ]),
    ] {
        let result = CoreNodes::new(&rpc, &config(Some("5")))
            .select_node(node.clone())
            .await;
        assert_eq!(result.unwrap_err().code, ErrorCode::VersionConflict);
        rpc.assert_finished();
    }
}

#[tokio::test]
async fn selection_result_cannot_escape_the_old_revision() {
    let mut rejected = change_verified(Value::Null);
    rejected.result = Err(RpcError::Remote {
        code: "unsupported_config".into(),
        details: Value::Null,
    });
    for response in [
        change_verified(json!({"message":"","changed":true})),
        rejected,
    ] {
        let rpc = ScriptedCore::new([
            snapshot(Some("5")),
            get_proxies(exit_listing(exit_group("Selector", "DIRECT"))),
            snapshot(Some("5")),
            response,
            snapshot(Some("6")),
        ]);
        let node = node_ref(&group_ref(SOURCE, "exit"), NODE_NAME);
        let result = CoreNodes::new(&rpc, &config(Some("5")))
            .select_node(node)
            .await;
        assert_eq!(result.unwrap_err().code, ErrorCode::VersionConflict);
        rpc.assert_finished();
    }
}

#[tokio::test]
async fn group_delay_probes_members_with_core_url_and_returns_only_measured_samples() {
    let mut entry = exit_group("URLTest", "DIRECT");
    entry["testUrl"] = json!(URL);
    let rpc = ScriptedCore::new([
        snapshot(Some("5")),
        get_proxies(exit_listing(entry)),
        snapshot(Some("5")),
        delay("DIRECT", URL, json!({"url":URL,"name":"DIRECT","value":-1})),
        snapshot(Some("5")),
        delay(NODE, URL, json!({"url":URL,"name":NODE,"value":65535})),
        snapshot(Some("5")),
    ]);
    let group = group_ref(SOURCE, "exit");
    let target = GroupOrNode::Group {
        group: group.clone(),
    };
    let receipt = CoreNodes::new(&rpc, &config(Some("5")))
        .test_delay(target.clone())
        .await
        .unwrap();
    assert_eq!(
        receipt,
        CoreReply::Delay {
            target,
            samples: vec![NodeSummary {
                node: node_ref(&group, NODE_NAME),
                delay_ms: Some(65535)
            }],
        }
    );
    rpc.assert_finished();
}

#[tokio::test]
async fn node_delay_uses_core_defaults_when_no_group_url_is_set() {
    let rpc = ScriptedCore::new([
        snapshot(Some("5")),
        get_proxies(exit_listing(exit_group("Selector", "DIRECT"))),
        snapshot(Some("5")),
        delay(NODE, "", json!({"url":URL,"name":NODE,"value":1})),
        snapshot(Some("5")),
    ]);
    let node = node_ref(&group_ref(SOURCE, "exit"), NODE_NAME);
    let target = GroupOrNode::Node { node: node.clone() };
    let receipt = CoreNodes::new(&rpc, &config(Some("5")))
        .test_delay(target.clone())
        .await
        .unwrap();
    assert_eq!(
        receipt,
        CoreReply::Delay {
            target,
            samples: vec![NodeSummary {
                node,
                delay_ms: Some(1)
            }]
        }
    );
    rpc.assert_finished();
}

#[tokio::test]
async fn failed_or_uncorrelated_node_probes_cannot_acknowledge_a_measurement() {
    for response in [
        Value::Null,
        json!({"url":URL,"name":NODE,"value":-1}),
        json!({"url":URL,"name":NODE,"value":-2}),
        json!({"url":URL,"name":NODE,"value":0}),
        json!({"url":URL,"name":NODE,"value":65536}),
        json!({"url":URL,"name":NODE,"value":"5"}),
        json!({"url":URL,"name":NODE}),
        json!({"url":URL,"name":"DIRECT","value":5}),
        json!({"url":"http://127.0.0.1:9876/other","name":NODE,"value":5}),
    ] {
        let mut entry = exit_group("Selector", "DIRECT");
        entry["testUrl"] = json!(URL);
        let rpc = ScriptedCore::new([
            snapshot(Some("5")),
            get_proxies(exit_listing(entry)),
            snapshot(Some("5")),
            delay(NODE, URL, response),
            snapshot(Some("5")),
        ]);
        let target = GroupOrNode::Node {
            node: node_ref(&group_ref(SOURCE, "exit"), NODE_NAME),
        };
        let result = CoreNodes::new(&rpc, &config(Some("5")))
            .test_delay(target)
            .await;
        assert_eq!(result.unwrap_err().code, ErrorCode::NetworkUnavailable);
        rpc.assert_finished();
    }
}

#[tokio::test]
async fn remote_error_keeps_the_existing_wire_error_mapping() {
    let rpc = ScriptedCore::new([
        snapshot(Some("5")),
        Call {
            method: "getProxies",
            arguments: Value::Null,
            result: Err(RpcError::Remote {
                code: "not_initialized".into(),
                details: json!({"path":"proxies","profileId":SOURCE}),
            }),
        },
    ]);
    let result = CoreNodes::new(&rpc, &config(Some("5"))).read_groups().await;
    assert_eq!(
        result.unwrap_err(),
        AppError {
            code: ErrorCode::StaleSession,
            field: Some("proxies".into()),
            profile_id: Some(ProfileId(SOURCE.into())),
            retryable: false,
        }
    );
    rpc.assert_finished();
}

#[tokio::test]
async fn framed_late_group_probe_stops_before_probing_another_member() {
    let (stream, mut peer) = tokio::io::duplex(8192);
    let rpc = FramedCoreRpc::new(stream, Path::new("."), Duration::from_secs(2));
    let fixture = tokio::spawn(async move {
        for call in [
            snapshot(Some("5")),
            get_proxies(exit_listing(exit_group("Selector", "DIRECT"))),
            snapshot(Some("5")),
            delay("DIRECT", "", json!({"url":URL,"name":"DIRECT","value":16})),
            snapshot(Some("6")),
        ] {
            let length = peer.read_u32_le().await.unwrap();
            let mut payload = vec![0; length as usize];
            peer.read_exact(&mut payload).await.unwrap();
            let request: Value = serde_json::from_slice(&payload).unwrap();
            assert_eq!(request["method"], call.method);
            assert_eq!(request["arguments"], call.arguments);
            let response = serde_json::to_vec(&json!({
                "id":request["id"],"result":call.result.unwrap()
            }))
            .unwrap();
            peer.write_u32_le(response.len() as u32).await.unwrap();
            peer.write_all(&response).await.unwrap();
        }
    });
    let target = GroupOrNode::Group {
        group: group_ref(SOURCE, "exit"),
    };
    let result = CoreNodes::new(&rpc, &config(Some("5")))
        .test_delay(target)
        .await;
    assert_eq!(result.unwrap_err().code, ErrorCode::VersionConflict);
    fixture.await.unwrap();
}

#[tokio::test]
async fn a_disappearing_target_reports_version_conflict_before_resolution() {
    let target = node_ref(&group_ref(SOURCE, "exit"), NODE_NAME);
    for selecting in [true, false] {
        let rpc = ScriptedCore::new([
            snapshot(Some("5")),
            get_proxies(proxies(&[], &[])),
            snapshot(Some("6")),
        ]);
        let config = config(Some("5"));
        let nodes = CoreNodes::new(&rpc, &config);
        let result = if selecting {
            nodes.select_node(target.clone()).await
        } else {
            nodes
                .test_delay(GroupOrNode::Node {
                    node: target.clone(),
                })
                .await
        };
        assert_eq!(result.unwrap_err().code, ErrorCode::VersionConflict);
        rpc.assert_finished();
    }
}

#[tokio::test]
async fn shared_member_names_use_the_requested_group_in_every_probe() {
    let backup = "flclash-9007199254740993-backup";
    let entries = proxies(
        &[
            group(EXIT, "Selector", &[NODE], Some(NODE)),
            group(backup, "Selector", &[NODE], Some(NODE)),
        ],
        &[proxy(NODE, "Socks5")],
    );
    for (name, scoped, millis) in [("exit", EXIT, 17), ("backup", backup, 83)] {
        let rpc = ScriptedCore::new([
            snapshot(Some("5")),
            get_proxies(entries.clone()),
            snapshot(Some("5")),
            delay_in_group(
                scoped,
                NODE,
                "",
                json!({"url":URL,"name":NODE,"value":millis}),
            ),
            snapshot(Some("5")),
        ]);
        let node = node_ref(&group_ref(SOURCE, name), NODE_NAME);
        let target = GroupOrNode::Node { node: node.clone() };
        let reply = CoreNodes::new(&rpc, &config(Some("5")))
            .test_delay(target.clone())
            .await
            .unwrap();
        assert_eq!(
            reply,
            CoreReply::Delay {
                target,
                samples: vec![NodeSummary {
                    node,
                    delay_ms: Some(millis),
                }]
            }
        );
        rpc.assert_finished();
    }
}

#[tokio::test]
async fn ambiguous_members_do_not_get_selection_or_latency_attributed_to_one_instance() {
    let mut entry = group(EXIT, "Selector", &[NODE, NODE, "DIRECT"], Some(NODE));
    entry["memberDelays"] = json!([30, 70, null]);
    entry["ambiguousMembers"] = json!([NODE]);
    let entries = exit_listing(entry);
    let cfg = config(Some("5"));
    let listing = || {
        [
            snapshot(Some("5")),
            get_proxies(entries.clone()),
            snapshot(Some("5")),
        ]
    };
    let rpc = ScriptedCore::new(listing());
    let group = group_ref(SOURCE, "exit");
    let node = node_ref(&group, NODE_NAME);
    let summaries = CoreNodes::new(&rpc, &cfg).read_groups().await.unwrap();
    assert_eq!(summaries[0].selected, None);
    assert_eq!(
        summaries[0].nodes[0],
        NodeSummary {
            node: node.clone(),
            delay_ms: None
        }
    );
    assert_eq!(summaries[0].nodes.len(), 2);
    rpc.assert_finished();

    for selecting in [true, false] {
        let rpc = ScriptedCore::new(listing());
        let nodes = CoreNodes::new(&rpc, &cfg);
        let result = if selecting {
            nodes.select_node(node.clone()).await
        } else {
            nodes
                .test_delay(GroupOrNode::Node { node: node.clone() })
                .await
        };
        assert_eq!(result.unwrap_err().code, ErrorCode::UnsupportedConfig);
        rpc.assert_finished();
    }

    let rpc = ScriptedCore::new(listing().into_iter().chain([
        delay("DIRECT", "", json!({"url":URL,"name":"DIRECT","value":16})),
        snapshot(Some("5")),
    ]));
    let target = GroupOrNode::Group {
        group: group.clone(),
    };
    let reply = CoreNodes::new(&rpc, &cfg)
        .test_delay(target.clone())
        .await
        .unwrap();
    assert_eq!(
        reply,
        CoreReply::Delay {
            target,
            samples: vec![NodeSummary {
                node: node_ref(&group, "DIRECT"),
                delay_ms: Some(16),
            }]
        }
    );
    rpc.assert_finished();
}

#[tokio::test]
async fn repeated_references_to_one_instance_stay_selectable_and_measurable() {
    let mut entry = group(EXIT, "Selector", &[NODE, NODE, "DIRECT"], Some(NODE));
    entry["memberDelays"] = json!([37, 37, null]);
    entry["ambiguousMembers"] = json!([]);
    let entries = exit_listing(entry);
    let cfg = config(Some("5"));
    let listing = || {
        [
            snapshot(Some("5")),
            get_proxies(entries.clone()),
            snapshot(Some("5")),
        ]
    };
    let group = group_ref(SOURCE, "exit");
    let node = node_ref(&group, NODE_NAME);
    let rpc = ScriptedCore::new(listing());
    let groups = CoreNodes::new(&rpc, &cfg).read_groups().await.unwrap();
    assert_eq!(groups[0].selected, Some(node.clone()));
    assert_eq!(groups[0].nodes.len(), 2);
    assert_eq!(
        groups[0].nodes[0],
        NodeSummary {
            node: node.clone(),
            delay_ms: Some(37)
        }
    );
    rpc.assert_finished();

    let rpc = ScriptedCore::new(listing().into_iter().chain([
        change_verified(json!({"message":"","changed":false})),
        snapshot(Some("5")),
    ]));
    assert_eq!(
        CoreNodes::new(&rpc, &cfg)
            .select_node(node.clone())
            .await
            .unwrap(),
        CoreReply::NodeSelected { node: node.clone() }
    );
    rpc.assert_finished();

    let target = GroupOrNode::Node { node: node.clone() };
    let rpc = ScriptedCore::new(listing().into_iter().chain([
        delay(NODE, "", json!({"url":URL,"name":NODE,"value":34})),
        snapshot(Some("5")),
    ]));
    assert_eq!(
        CoreNodes::new(&rpc, &cfg)
            .test_delay(target.clone())
            .await
            .unwrap(),
        CoreReply::Delay {
            target,
            samples: vec![NodeSummary {
                node,
                delay_ms: Some(34)
            }]
        }
    );
    rpc.assert_finished();
}

#[tokio::test]
async fn rejected_verified_pin_does_not_fall_back_to_legacy_selection() {
    let mut entry = exit_group("URLTest", "DIRECT");
    entry["fixed"] = json!("");
    let rpc = ScriptedCore::new([
        snapshot(Some("5")),
        get_proxies(exit_listing(entry)),
        snapshot(Some("5")),
        change_verified(json!({"message":"selection is not effective","changed":false})),
        snapshot(Some("5")),
    ]);
    let node = node_ref(&group_ref(SOURCE, "exit"), NODE_NAME);
    let result = CoreNodes::new(&rpc, &config(Some("5")))
        .select_node(node)
        .await;
    assert_eq!(result.unwrap_err().code, ErrorCode::ValidationFailed);
    rpc.assert_finished();
}
