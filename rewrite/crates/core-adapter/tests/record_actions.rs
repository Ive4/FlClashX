use async_trait::async_trait;
use flclash_contracts::{
    model::{AppError, ErrorCode, ProfileId, ProfileRevision},
    records::{
        ConnectionNetwork, FeedCompleteness, RecordFeed, RecordRange, RecordRow, RecordsQuery,
        RecordsSort,
    },
    runtime::ActiveConfig,
    wire::{RecordAction, RecordWriteReply},
};
use flclash_core_adapter::{CoreRpc, RpcError, records::CoreRecords};
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Mutex};

const A: &str = "00000000-0000-4000-8000-000000000001";
const B: &str = "00000000-0000-4000-8000-000000000002";
const C: &str = "00000000-0000-4000-8000-000000000003";
const D: &str = "00000000-0000-4000-8000-000000000004";
const E: &str = "00000000-0000-4000-8000-000000000005";
const START: &str = "2026-11-30T12:00:00Z";
const APP: &str = "/opt/fixtures/browser";

type Call = (&'static str, Value, Value);

struct ScriptedRpc(Mutex<VecDeque<Call>>);

impl ScriptedRpc {
    fn new(calls: impl IntoIterator<Item = Call>) -> Self {
        Self(Mutex::new(calls.into_iter().collect()))
    }

    fn assert_finished(&self) {
        assert!(self.0.lock().unwrap().is_empty(), "remaining Core calls");
    }
}

#[async_trait]
impl CoreRpc for ScriptedRpc {
    async fn call(&self, method: &'static str, arguments: Value) -> Result<Value, RpcError> {
        let (expected_method, expected_args, reply) = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected Core call to {method}"));
        assert_eq!((method, arguments), (expected_method, expected_args));
        Ok(reply)
    }
}

fn config() -> ActiveConfig {
    ActiveConfig {
        primary_profile: None,
        active_source_ids: vec![],
        saved_revision: Some(ProfileRevision("8".into())),
        running_revision: Some(ProfileRevision("7".into())),
        latest_apply: None,
    }
}

fn revision(value: &str) -> Call {
    (
        "getConfigSnapshot",
        Value::Null,
        json!({
            "runningRevision": value,
            "observation": {
                "status": "ready",
                "mode": "rule",
                "selectedNodes": [],
                "nodeCount": 0,
                "traffic": {
                    "uploadBytes": "0", "downloadBytes": "0",
                    "uploadRate": "0", "downloadRate": "0"
                }
            }
        }),
    )
}

fn current(method: &'static str, arguments: Value, reply: Value) -> [Call; 3] {
    [revision("7"), (method, arguments, reply), revision("7")]
}

fn tracker(id: &str, start: &str) -> Value {
    json!({
        "id": id,
        "start": start,
        "upload": 9_007_199_254_740_993_u64,
        "download": 9_007_199_254_740_995_u64,
        "chains": ["flclash-31-node", "flclash-31-group"],
        "rule": "Domain",
        "rulePayload": "edge.example",
        "metadata": {
            "network": "tcp", "type": "Http", "sourceIP": "192.0.2.8",
            "sourcePort": "1090", "destinationIP": "192.0.2.15", "destinationPort": "443",
            "host": "edge.example", "dnsMode": "normal", "process": "browser",
            "processPath": APP, "uid": null, "dscp": 0, "sourceGeoIP": [],
            "destinationGeoIP": [], "sniffHost": "other.example",
            "inboundName": "", "inboundPort": 0, "specialProxy": ""
        }
    })
}

fn connections(rows: Vec<Value>) -> Value {
    json!({
        "uploadTotal": 9_223_372_036_854_775_807_u64,
        "downloadTotal": 9_223_372_036_854_775_805_u64,
        "memory": 1_024,
        "connections": rows
    })
}

fn active_query() -> RecordsQuery {
    RecordsQuery {
        feed: RecordFeed::Active,
        filters: Default::default(),
        sort: RecordsSort::Newest,
        cursor: None,
        limit: 10,
        include_rule_options: None,
    }
}

fn ids(rows: &[RecordRow]) -> Vec<&str> {
    rows.iter()
        .map(|row| match row {
            RecordRow::Connection { id, .. } => id.as_str(),
            _ => panic!("expected a connection"),
        })
        .collect()
}

fn invalid(field: &str) -> AppError {
    AppError {
        field: Some(field.into()),
        ..AppError::new(ErrorCode::ValidationFailed)
    }
}

#[tokio::test]
async fn captures_tracker_identity_destinations_and_exact_byte_counts() {
    let app = tracker(A, START);
    let mut unknown = tracker(B, "2026-11-30T12:00:01Z");
    unknown["metadata"]["host"] = json!("");
    unknown["metadata"]["destinationIP"] = json!("2001:db8::2");
    unknown["metadata"]["processPath"] = json!("");
    unknown.as_object_mut().unwrap().remove("chains");
    unknown.as_object_mut().unwrap().remove("rule");
    unknown.as_object_mut().unwrap().remove("rulePayload");
    let rpc = ScriptedRpc::new(current(
        "getConnections",
        Value::Null,
        connections(vec![app, unknown]),
    ));
    let config = ActiveConfig {
        active_source_ids: vec![ProfileId("31".into())],
        ..config()
    };
    let capture = CoreRecords::new(&rpc, &config)
        .capture_active()
        .await
        .unwrap();
    assert_eq!(capture.revision(), &ProfileRevision("7".into()));
    assert_eq!(capture.upload_total().0, "9223372036854775807");
    assert_eq!(capture.download_total().0, "9223372036854775805");
    let page = capture.page(&active_query()).unwrap();
    assert_eq!(page.completeness, FeedCompleteness::Complete);
    assert_eq!(page.cursor, None);
    assert_eq!(
        serde_json::to_value(page.rows).unwrap(),
        json!([
            {
                "kind": "connection", "active": true, "id": B,
                "observedAt": "2026-11-30T12:00:01Z", "destination": "[2001:db8::2]:443",
                "applicationId": null, "node": null,
                "uploaded": "9007199254740993", "downloaded": "9007199254740995"
            },
            {
                "kind": "connection", "active": true, "id": A, "observedAt": START,
                "destination": "edge.example:443", "applicationId": APP, "node": null,
                "chains": [{"name":"node","sourceId":"31"},{"name":"group","sourceId":"31"}],
                "rule": "Domain", "rulePayload": "edge.example",
                "uploaded": "9007199254740993", "downloaded": "9007199254740995"
            }
        ])
    );
    assert!(capture.detail(D).is_none());
    assert_eq!(ids(&[capture.detail(A).unwrap()]), [A]);
    rpc.assert_finished();
}

#[tokio::test]
async fn keeps_valid_rows_when_an_active_tracker_has_no_destination() {
    let mut unresolved = tracker(B, START);
    unresolved["metadata"]["destinationIP"] = Value::Null;
    unresolved["metadata"]["host"] = json!("");
    let rpc = ScriptedRpc::new(current(
        "getConnections",
        Value::Null,
        connections(vec![tracker(A, START), unresolved]),
    ));
    let config = config();
    let capture = CoreRecords::new(&rpc, &config)
        .capture_active()
        .await
        .unwrap();
    let page = capture.page(&active_query()).unwrap();
    assert_eq!(page.completeness, FeedCompleteness::Partial);
    assert_eq!(ids(&page.rows), [A]);
    assert!(capture.detail(B).is_none());
    assert_eq!(capture.upload_total().0, "9223372036854775807");
    rpc.assert_finished();
}

#[tokio::test]
async fn projects_known_networks_without_losing_older_recent_rows() {
    let mut udp = tracker(A, START);
    udp["metadata"]["network"] = json!("udp");
    let tcp = tracker(B, START);
    let mut unknown = tracker(C, START);
    unknown["metadata"]["network"] = json!("other");
    let mut missing = tracker(D, START);
    missing["metadata"]
        .as_object_mut()
        .unwrap()
        .remove("network");
    let mut malformed = tracker(E, START);
    malformed["metadata"]["network"] = json!(32);
    let rpc = ScriptedRpc::new(current(
        "getRecentConnections",
        Value::Null,
        connections(vec![udp, tcp, unknown, missing, malformed]),
    ));
    let config = config();
    let capture = CoreRecords::new(&rpc, &config)
        .capture_recent()
        .await
        .unwrap();
    for (id, expected) in [
        (A, Some(ConnectionNetwork::Udp)),
        (B, Some(ConnectionNetwork::Tcp)),
        (C, None),
        (D, None),
        (E, None),
    ] {
        let (row, network) = capture.detail_with_network(id, true).unwrap();
        assert_eq!(network, expected);
        assert_eq!(capture.detail_with_network(id, false), Some((row, None)));
    }
    rpc.assert_finished();
}

#[tokio::test]
async fn connection_details_preserve_diagnostics_for_only_the_reported_connection() {
    let mut traced = tracker(A, START);
    let untraced = tracker(B, START);
    let diagnostic = json!({
        "outcome": "connected",
        "policy": "Proxy",
        "outbound": "flclash-31-node",
        "dns": {"status": "resolved", "answers": ["192.0.2.73"]},
    });
    traced["diagnostic"] = diagnostic.clone();
    let rpc = ScriptedRpc::new(current(
        "getRecentConnections",
        Value::Null,
        connections(vec![traced, untraced]),
    ));
    let config = config();
    let snapshot = CoreRecords::new(&rpc, &config)
        .capture_recent()
        .await
        .unwrap();
    let (traced, _) = snapshot.detail_with_network(A, true).unwrap();
    let (untraced, _) = snapshot.detail_with_network(B, true).unwrap();
    assert_eq!(
        serde_json::to_value(traced).unwrap()["diagnostic"],
        diagnostic
    );
    assert!(
        serde_json::to_value(untraced)
            .unwrap()
            .get("diagnostic")
            .is_none()
    );
    rpc.assert_finished();
}

#[tokio::test]
async fn can_filter_by_the_destination_ip_even_when_displaying_the_host() {
    let mut other = tracker(B, START);
    other["metadata"]["destinationIP"] = json!("192.0.2.16");
    other["metadata"]["network"] = json!("udp");
    other["chains"] = json!(["DIRECT", "flclash-31-node"]);
    let rpc = ScriptedRpc::new(current(
        "getConnections",
        Value::Null,
        connections(vec![other, tracker(A, START)]),
    ));
    let config = ActiveConfig {
        active_source_ids: vec![ProfileId("31".into())],
        ..config()
    };
    let capture = CoreRecords::new(&rpc, &config)
        .capture_active()
        .await
        .unwrap();
    let mut query = active_query();
    query.filters.search = Some("192.0.2.15".into());
    let page = capture.page(&query).unwrap();
    assert_eq!(ids(&page.rows), [A]);
    assert!(matches!(
        &page.rows[0],
        RecordRow::Connection { destination, .. } if destination == "edge.example:443"
    ));
    query.filters.search = Some("192.0.2".into());
    query.filters.outbound = Some("node".into());
    query.filters.network = Some(ConnectionNetwork::Tcp);
    assert_eq!(ids(&capture.page(&query).unwrap().rows), [A]);
    query.filters.network = Some(ConnectionNetwork::Udp);
    assert!(capture.page(&query).unwrap().rows.is_empty());
    query.filters.outbound = Some("DIRECT".into());
    assert_eq!(ids(&capture.page(&query).unwrap().rows), [B]);
    rpc.assert_finished();
}

#[tokio::test]
async fn continues_one_capture_in_stable_order_and_rejects_a_foreign_cursor() {
    let first_snapshot = connections(vec![
        tracker(B, START),
        tracker(C, "2026-11-30T12:00:01Z"),
        tracker(A, START),
    ]);
    let second_snapshot = connections(vec![tracker(D, START), tracker(B, START)]);
    let rpc = ScriptedRpc::new(
        [
            current("getConnections", Value::Null, first_snapshot),
            current("getConnections", Value::Null, second_snapshot),
        ]
        .into_iter()
        .flatten(),
    );
    let config = config();
    let records = CoreRecords::new(&rpc, &config);
    let first = records.capture_active().await.unwrap();
    let second = records.capture_active().await.unwrap();

    let mut query = RecordsQuery {
        limit: 2,
        ..active_query()
    };
    let page = first.page(&query).unwrap();
    assert_eq!(ids(&page.rows), [C, B]);
    assert!(page.cursor.is_some());
    query.cursor = page.cursor;
    assert_eq!(second.page(&query).unwrap_err(), invalid("cursor"));

    query.filters.search = Some("edge".into());
    assert_eq!(first.page(&query).unwrap_err(), invalid("cursor"));
    query.filters.search = None;
    query.sort = RecordsSort::Oldest;
    assert_eq!(first.page(&query).unwrap_err(), invalid("cursor"));
    query.sort = RecordsSort::Newest;
    let page = first.page(&query).unwrap();
    assert_eq!(ids(&page.rows), [A]);
    assert_eq!(page.cursor, None);
    rpc.assert_finished();
}

#[tokio::test]
async fn filters_by_search_exact_application_and_a_half_open_time_range() {
    let mut other_app = tracker(C, "2026-11-30T12:00:01Z");
    other_app["metadata"]["processPath"] = json!("/opt/fixtures/other");
    let mut other_host = tracker(E, "2026-11-30T12:00:01Z");
    other_host["metadata"]["host"] = json!("other.example");
    other_host["rulePayload"] = json!("other.example");
    let rpc = ScriptedRpc::new(current(
        "getConnections",
        Value::Null,
        connections(vec![
            tracker(A, START),
            tracker(D, "2026-11-30T12:00:02Z"),
            other_app,
            other_host,
            tracker(B, "2026-11-30T12:00:01Z"),
        ]),
    ));
    let config = config();
    let capture = CoreRecords::new(&rpc, &config)
        .capture_active()
        .await
        .unwrap();
    let mut query = active_query();
    query.sort = RecordsSort::Oldest;
    query.filters.search = Some(" EDGE.EXAMPLE ".into());
    query.filters.application_id = Some(APP.into());
    query.filters.range = Some(RecordRange {
        from: "2026-11-30T07:00:00.000-05:00".into(),
        until: "2026-11-30T17:30:02.000000000+05:30".into(),
    });
    let page = capture.page(&query).unwrap();
    assert_eq!(ids(&page.rows), [A, B]);
    assert_eq!(page.cursor, None);

    query.filters.range.as_mut().unwrap().from = "2026-11-30T12:00:00.000000001Z".into();
    assert_eq!(ids(&capture.page(&query).unwrap().rows), [B]);
    query.filters.range.as_mut().unwrap().until = "2026-11-29T12:00:02Z".into();
    assert_eq!(capture.page(&query).unwrap_err(), invalid("range"));
    query.filters.range.as_mut().unwrap().until = "2026-11-30T12:00:02".into();
    assert_eq!(capture.page(&query).unwrap_err(), invalid("range"));
    rpc.assert_finished();
}

#[tokio::test]
async fn filters_route_choices_from_the_whole_capture_by_exact_rule() {
    let mut other_rule = tracker(B, "2026-11-30T12:00:01Z");
    other_rule["rulePayload"] = json!("other.example");
    let mut matched = tracker(C, "2026-11-30T12:00:02Z");
    matched["rule"] = json!("Match");
    matched.as_object_mut().unwrap().remove("rulePayload");
    let rpc = ScriptedRpc::new(current(
        "getConnections",
        Value::Null,
        connections(vec![tracker(A, START), other_rule, matched]),
    ));
    let config = config();
    let capture = CoreRecords::new(&rpc, &config)
        .capture_active()
        .await
        .unwrap();
    let mut query = active_query();
    query.limit = 1;
    assert!(capture.page(&query).unwrap().rule_options.is_none());

    query.include_rule_options = Some(true);
    query.filters.rules = vec!["Domain(edge.example)".into(), "MATCH".into()];
    let first = capture.page(&query).unwrap();
    assert_eq!(ids(&first.rows), [C]);
    assert_eq!(
        first.rule_options.unwrap(),
        ["Domain(edge.example)", "Domain(other.example)", "MATCH"],
    );
    query.cursor = first.cursor;
    assert_eq!(ids(&capture.page(&query).unwrap().rows), [A]);

    query.filters.rules = vec!["Domain(other.example)".into()];
    assert_eq!(capture.page(&query).unwrap_err(), invalid("cursor"));
    query.cursor = None;
    assert_eq!(ids(&capture.page(&query).unwrap().rows), [B]);
    rpc.assert_finished();
}

#[tokio::test]
async fn bounds_page_size_without_dropping_the_remainder() {
    let rows = (1..=101)
        .rev()
        .map(|id| tracker(&format!("00000000-0000-4000-8000-{id:012x}"), START))
        .collect();
    let rpc = ScriptedRpc::new(current("getConnections", Value::Null, connections(rows)));
    let config = config();
    let capture = CoreRecords::new(&rpc, &config)
        .capture_active()
        .await
        .unwrap();
    let mut query = RecordsQuery {
        sort: RecordsSort::Oldest,
        limit: u16::MAX,
        ..active_query()
    };
    let page = capture.page(&query).unwrap();
    assert_eq!(page.rows.len(), 100);
    assert_eq!(ids(&page.rows)[0], A);
    query.cursor = page.cursor;
    let page = capture.page(&query).unwrap();
    assert_eq!(ids(&page.rows), ["00000000-0000-4000-8000-000000000065"]);
    assert_eq!(page.cursor, None);
    query.limit = 0;
    assert_eq!(capture.page(&query).unwrap_err(), invalid("limit"));
    query.feed = RecordFeed::Dns;
    query.limit = 10;
    assert_eq!(
        capture.page(&query).unwrap_err(),
        AppError {
            field: Some("feed".into()),
            ..AppError::new(ErrorCode::UnsupportedConfig)
        }
    );
    rpc.assert_finished();
}

#[tokio::test]
async fn malformed_connection_frames_return_typed_errors() {
    let valid = connections(vec![tracker(A, START)]);
    let mut missing_total = valid.clone();
    missing_total
        .as_object_mut()
        .unwrap()
        .remove("downloadTotal");
    let mut negative_total = valid.clone();
    negative_total["uploadTotal"] = json!(-1);
    let mut fractional_bytes = valid.clone();
    fractional_bytes["connections"][0]["download"] = json!(123.5);
    let mut invalid_destination = valid.clone();
    invalid_destination["connections"][0]["metadata"]["destinationIP"] = json!("not-an-address");
    let mut invalid_unresolved = valid.clone();
    invalid_unresolved["connections"][0]["metadata"]["host"] = json!("");
    invalid_unresolved["connections"][0]["metadata"]["destinationIP"] = Value::Null;
    let mut invalid_unresolved_port = invalid_unresolved.clone();
    invalid_unresolved_port["connections"][0]["metadata"]["destinationPort"] = json!("invalid");
    invalid_unresolved["connections"][0]["upload"] = json!(-7);
    let mut invalid_port = valid.clone();
    invalid_port["connections"][0]["metadata"]["destinationPort"] = json!("65536");
    for reply in [
        json!({"uploadTotal": 1, "downloadTotal": 2}),
        missing_total,
        negative_total,
        fractional_bytes,
        invalid_destination,
        invalid_unresolved,
        invalid_unresolved_port,
        invalid_port,
        connections(vec![tracker(A, "2026-02-29T12:00:00Z")]),
        connections(vec![tracker(A, START), tracker(A, START)]),
    ] {
        let rpc = ScriptedRpc::new(current("getConnections", Value::Null, reply));
        let config = config();
        let error = CoreRecords::new(&rpc, &config)
            .capture_active()
            .await
            .unwrap_err();
        assert_eq!(error, AppError::from(RpcError::Protocol));
        rpc.assert_finished();
    }
}

#[tokio::test]
async fn publishes_action_receipts_on_positive_native_acknowledgements() {
    let rpc = ScriptedRpc::new(
        [
            current(
                "getConnections",
                Value::Null,
                connections(vec![tracker(A, START)]),
            ),
            current("closeConnection", json!(A), json!(true)),
            current("closeConnections", Value::Null, json!(true)),
            current("clearDnsCache", Value::Null, json!(true)),
            current("getConnections", Value::Null, connections(vec![])),
        ]
        .into_iter()
        .flatten(),
    );
    let config = config();
    let records = CoreRecords::new(&rpc, &config);
    let before = records.capture_active().await.unwrap();
    assert_eq!(
        records
            .apply_action(RecordAction::Close { id: A.into() })
            .await
            .unwrap(),
        RecordWriteReply::Closed { id: A.into() }
    );
    assert_eq!(
        records
            .apply_action(RecordAction::CloseAll {})
            .await
            .unwrap(),
        RecordWriteReply::ClosedAll {}
    );
    assert_eq!(
        records
            .apply_action(RecordAction::ClearDns {})
            .await
            .unwrap(),
        RecordWriteReply::DnsCleared {}
    );
    let after = records.capture_active().await.unwrap();
    assert!(before.detail(A).is_some());
    assert!(after.detail(A).is_none());
    let empty = after.page(&active_query()).unwrap();
    assert_eq!(empty.completeness, FeedCompleteness::Complete);
    assert!(empty.rows.is_empty());
    rpc.assert_finished();
}

#[tokio::test]
async fn distinguishes_native_rejection_from_a_reply_with_the_wrong_type() {
    for (action, method, arguments, rejection) in [
        (
            RecordAction::Close { id: A.into() },
            "closeConnection",
            json!(A),
            invalid("id"),
        ),
        (
            RecordAction::CloseAll {},
            "closeConnections",
            Value::Null,
            AppError::new(ErrorCode::ValidationFailed),
        ),
        (
            RecordAction::ClearDns {},
            "clearDnsCache",
            Value::Null,
            AppError::new(ErrorCode::ValidationFailed),
        ),
    ] {
        for (reply, expected) in [
            (json!(false), rejection),
            (json!("true"), AppError::from(RpcError::Protocol)),
        ] {
            let rpc = ScriptedRpc::new(current(method, arguments.clone(), reply));
            let config = config();
            let records = CoreRecords::new(&rpc, &config);
            assert_eq!(
                records.apply_action(action.clone()).await.unwrap_err(),
                expected
            );
            rpc.assert_finished();
        }
    }
}

#[tokio::test]
async fn refuses_to_send_a_mutation_for_a_superseded_revision() {
    let rpc = ScriptedRpc::new([revision("8")]);
    let config = config();
    let records = CoreRecords::new(&rpc, &config);
    let error = records
        .apply_action(RecordAction::CloseAll {})
        .await
        .unwrap_err();
    assert_eq!(error, AppError::new(ErrorCode::VersionConflict));
    rpc.assert_finished();
}

#[tokio::test]
async fn drops_late_snapshots_and_positive_acknowledgements_after_a_revision_change() {
    let rpc = ScriptedRpc::new([
        revision("7"),
        (
            "getConnections",
            Value::Null,
            connections(vec![tracker(A, START)]),
        ),
        revision("8"),
        revision("7"),
        ("closeConnection", json!(A), json!(true)),
        revision("8"),
    ]);
    let config = config();
    let records = CoreRecords::new(&rpc, &config);
    let stale = AppError::new(ErrorCode::VersionConflict);
    assert_eq!(records.capture_active().await.unwrap_err(), stale);
    assert_eq!(
        records
            .apply_action(RecordAction::Close { id: A.into() })
            .await
            .unwrap_err(),
        stale
    );
    rpc.assert_finished();
}

#[tokio::test]
async fn a_stop_before_or_after_the_native_ack_reports_stale_session() {
    let stopped = || {
        let (method, arguments, mut result) = revision("7");
        result["runningRevision"] = Value::Null;
        result["observation"]["status"] = json!("stopped");
        (method, arguments, result)
    };
    let rpc = ScriptedRpc::new([
        stopped(),
        revision("7"),
        ("closeConnection", json!(A), json!(true)),
        stopped(),
    ]);
    let config = config();
    let records = CoreRecords::new(&rpc, &config);
    assert_eq!(
        records
            .apply_action(RecordAction::ClearDns {})
            .await
            .unwrap_err(),
        AppError::new(ErrorCode::StaleSession),
    );
    assert_eq!(
        records
            .apply_action(RecordAction::Close { id: A.into() })
            .await
            .unwrap_err(),
        AppError::new(ErrorCode::StaleSession),
    );
    rpc.assert_finished();
}

#[tokio::test]
async fn requires_an_applied_revision_and_leaves_log_export_to_its_owner() {
    let rpc = ScriptedRpc::new([]);
    let mut config = config();
    let records = CoreRecords::new(&rpc, &config);
    let error = records
        .apply_action(RecordAction::ExportLogs {
            range: RecordRange {
                from: START.into(),
                until: START.into(),
            },
        })
        .await
        .unwrap_err();
    assert_eq!(error, AppError::new(ErrorCode::UnsupportedConfig));

    config.running_revision = None;
    let records = CoreRecords::new(&rpc, &config);
    let stopped = AppError::new(ErrorCode::StaleSession);
    assert_eq!(records.capture_active().await.unwrap_err(), stopped);
    assert_eq!(
        records
            .apply_action(RecordAction::ClearDns {})
            .await
            .unwrap_err(),
        stopped
    );
    rpc.assert_finished();
}

#[tokio::test]
async fn dns_observations_keep_a_bounded_partial_page_and_do_not_guess_an_initiator() {
    let rpc = ScriptedRpc::new(current(
        "getDnsCacheObservations",
        json!({"includeCacheMetadata":true}),
        json!({
            "observedAt": START,
            "entries": [
                {"domain":"fixture-a.test","answers":["192.0.2.10","192.0.2.10"]},
                {"domain":"Fixture-A.TEST.","answers":["192.0.2.10"]},
                {"domain":"fixture-b.test","answers":["2001:db8::1"]},
                {"domain":"missing-fixture.test","answers":[],"upstream":"udp://192.0.2.53:53","ttlSeconds":8},
            ],
        }),
    ));
    let snapshot = CoreRecords::new(&rpc, &config())
        .capture_dns()
        .await
        .unwrap();
    let mut query = RecordsQuery {
        feed: RecordFeed::Dns,
        limit: 1,
        ..active_query()
    };
    let first = snapshot.page(&query).unwrap();
    assert_eq!(first.completeness, FeedCompleteness::Partial);
    assert_eq!(first.rows.len(), 1);
    query.cursor = first.cursor;
    let second = snapshot.page(&query).unwrap();
    assert_eq!(second.rows.len(), 1);
    query.cursor = second.cursor;
    let third = snapshot.page(&query).unwrap();
    assert_eq!(third.rows.len(), 1);
    assert!(third.cursor.is_none());
    query.cursor = None;
    query.filters.search = Some("192.0.2.10".into());
    let selected = snapshot.page(&query).unwrap();
    let [
        RecordRow::Dns {
            id,
            domain,
            initiator,
            answers,
            upstream,
            ttl_seconds,
            ..
        },
    ] = selected.rows.as_slice()
    else {
        panic!("expected the matching DNS observation");
    };
    assert_eq!(domain, "fixture-a.test");
    assert_eq!(answers, &["192.0.2.10"]);
    assert!(initiator.is_none());
    assert!(upstream.is_none());
    assert!(ttl_seconds.is_none());
    assert_eq!(snapshot.detail(id).as_ref(), selected.rows.first());
    query.filters.application_id = Some(APP.into());
    assert!(snapshot.page(&query).unwrap().rows.is_empty());
    query.filters.application_id = None;
    query.filters.search = Some("192.0.2.53".into());
    let negative = snapshot.page(&query).unwrap();
    assert_eq!(negative.rows.len(), 1);
    let row = serde_json::to_value(&negative.rows[0]).unwrap();
    assert_eq!(row["domain"], "missing-fixture.test");
    assert_eq!(row["answers"], json!([]));
    assert_eq!(row["upstream"], "udp://192.0.2.53:53");
    assert_eq!(row["ttlSeconds"], 8);
    rpc.assert_finished();
}
