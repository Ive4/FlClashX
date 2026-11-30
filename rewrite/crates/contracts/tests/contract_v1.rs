use flclash_contracts::{
    config::{ApplyEffect, ProfileInputs},
    model::{AppError, ErrorCode, ProfileId, ProfileRevision, RequestId, Sequence},
    runtime::{AppEvent, CursorDecision, EventCursor},
    wire::{ReadReply, ReadRequest, WriteReply, WriteRequest, decode_event, decode_snapshot},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

fn round_trip<T: DeserializeOwned + Serialize>(value: Value) {
    let decoded: T = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), value);
}

#[test]
fn profile_id_is_lossless() {
    let inputs: ProfileInputs =
        serde_json::from_str(include_str!("../../../fixtures/v1/profiles.json")).unwrap();
    assert_eq!(inputs.sources[0].id.0, "9007199254740993");
    assert_eq!(inputs.enabled_ids[0].0, "9007199254740995");
    assert_eq!(inputs.enabled_ids[1], inputs.sources[0].id);
    assert_eq!(inputs.enabled_ids[0], inputs.sources[1].id);
    assert!(
        inputs
            .sources
            .iter()
            .all(|source| source.content.contains("自动选择"))
    );
    assert_eq!(
        serde_json::from_value::<ProfileId>(json!("0001"))
            .unwrap()
            .0,
        "0001"
    );
    assert!(serde_json::from_value::<ProfileId>(json!(9007199254740993_i64)).is_err());
    assert!(serde_json::from_value::<ProfileId>(json!("42x")).is_err());
    assert!(
        serde_json::from_value::<RequestId>(json!("AAAAAAAA-0000-4000-8000-000000000000")).is_err()
    );
    assert!(!format!("{:?}", inputs.sources[0]).contains("proxy-groups"));
}

#[test]
fn cursor_rejects_old_session() {
    let frames: Vec<AppEvent> =
        serde_json::from_str(include_str!("../../../fixtures/v1/session-events.json")).unwrap();
    let mut cursor: EventCursor = frames[1].cursor.clone();
    assert_eq!(cursor.apply(&frames[0]), CursorDecision::Ignore);
    assert_eq!(cursor.apply(&frames[1]), CursorDecision::Ignore);
    assert_eq!(cursor.apply(&frames[3]), CursorDecision::Resnapshot);
    let mut jumped = frames[3].clone();
    jumped.previous_sequence = cursor.sequence.clone();
    assert_eq!(cursor.apply(&jumped), CursorDecision::Resnapshot);
    assert_eq!(cursor, frames[1].cursor);
    assert_eq!(cursor.apply(&frames[2]), CursorDecision::Apply);
    assert_eq!(cursor, frames[2].cursor);
}

#[test]
fn revisions_and_sequences_compare_without_numeric_rounding() {
    assert!(ProfileRevision("9".into()) < ProfileRevision("10".into()));
    assert!(
        ProfileRevision("9007199254740995".into()) > ProfileRevision("9007199254740993".into())
    );
    assert!(serde_json::from_value::<Sequence>(json!("01")).is_err());

    let frames: Vec<AppEvent> =
        serde_json::from_str(include_str!("../../../fixtures/v1/session-events.json")).unwrap();
    let mut cursor = frames[1].cursor.clone();
    cursor.sequence = Sequence("99999999999999999999999999".into());
    let mut frame = frames[2].clone();
    frame.previous_sequence = cursor.sequence.clone();
    frame.cursor.sequence = Sequence("100000000000000000000000000".into());
    assert_eq!(cursor.apply(&frame), CursorDecision::Apply);
}

#[test]
fn bridge_rejects_unknown_versions_and_fields() {
    assert_eq!(
        decode_snapshot(json!({"version": 2})).unwrap_err().code,
        ErrorCode::VersionConflict
    );
    assert_eq!(
        decode_event(json!({"version": 2})).unwrap_err().code,
        ErrorCode::VersionConflict
    );
    assert_eq!(
        decode_event(json!({"version": "1"})).unwrap_err().code,
        ErrorCode::ValidationFailed
    );
    assert!(
        serde_json::from_value::<ReadRequest>(json!({
            "kind": "settings", "query": {"kind": "get", "url": "file:///private"}
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<AppError>(json!({
            "code": "validation_failed", "retryable": false, "message": "/private/user"
        }))
        .is_err()
    );
}

#[test]
fn platform_capabilities_keep_ordinary_ios_unmanaged() {
    let platforms: Value =
        serde_json::from_str(include_str!("../../../fixtures/v1/platforms.json")).unwrap();
    let windows = decode_snapshot(platforms["windows"].clone()).unwrap();
    let android = decode_snapshot(platforms["android"].clone()).unwrap();
    let ios = decode_snapshot(platforms["ios"].clone()).unwrap();

    assert!(windows.capabilities.tun);
    assert_eq!(platforms["windows"]["state"]["takeover"]["tun"], "on");
    assert!(android.capabilities.android_package_lists);
    assert_eq!(
        platforms["android"]["state"]["takeover"]["vpnHttpProxy"],
        "on"
    );
    assert!(!ios.capabilities.desktop_app_routes);
    assert!(!ios.capabilities.managed_per_app_vpn);
}

#[test]
fn failed_replacement_preserves_the_running_revision() {
    let scenarios: Value =
        serde_json::from_str(include_str!("../../../fixtures/v1/scenarios.json")).unwrap();
    let empty = decode_snapshot(scenarios["noConfiguration"].clone()).unwrap();
    let denied = decode_snapshot(scenarios["permissionDenied"].clone()).unwrap();
    let success = decode_snapshot(scenarios["twoSourceSuccess"].clone()).unwrap();
    let failed = decode_snapshot(scenarios["replacementFailed"].clone()).unwrap();
    let mut restarted = decode_snapshot(scenarios["restarted"].clone()).unwrap();
    let frames: Vec<AppEvent> =
        serde_json::from_str(include_str!("../../../fixtures/v1/session-events.json")).unwrap();

    assert!(empty.state.config.primary_profile.is_none());
    assert_eq!(
        denied.state.phase,
        flclash_contracts::runtime::RuntimePhase::Failed {
            error: serde_json::from_value(
                scenarios["permissionDenied"]["state"]["phase"]["error"].clone()
            )
            .unwrap(),
        }
    );
    assert_eq!(success.state.core.selected_nodes[0].group.name, "自动选择");
    assert_ne!(
        success.state.core.selected_nodes[0].group,
        success.state.core.selected_nodes[1].group
    );
    assert_eq!(
        failed.state.config.running_revision,
        success.state.config.running_revision
    );
    assert_ne!(
        failed.state.config.saved_revision,
        failed.state.config.running_revision
    );
    assert_eq!(
        failed.state.config.latest_apply.unwrap().effect,
        ApplyEffect::DraftOnly
    );
    assert_eq!(restarted.cursor.apply(&frames[2]), CursorDecision::Ignore);
}

#[test]
fn wire_fixtures_round_trip() {
    let wire: Value =
        serde_json::from_str(include_str!("../../../fixtures/v1/wire-messages.json")).unwrap();
    for value in wire["reads"].as_array().unwrap() {
        round_trip::<ReadRequest>(value.clone());
    }
    for value in wire["readReplies"].as_array().unwrap() {
        round_trip::<ReadReply>(value.clone());
    }
    for value in wire["writes"].as_array().unwrap() {
        round_trip::<WriteRequest>(value.clone());
    }
    for value in wire["writeReplies"].as_array().unwrap() {
        round_trip::<WriteReply>(value.clone());
    }
    for value in wire["errors"].as_array().unwrap() {
        round_trip::<AppError>(value.clone());
    }
}

#[test]
fn application_routes_keep_ordered_filtered_candidates_by_source() {
    use flclash_contracts::config::ApplicationRules;
    let rules: Value = serde_json::from_str(include_str!(
        "../../../fixtures/v1/application-routing.json"
    ))
    .unwrap();
    round_trip::<ApplicationRules>(rules.clone());
    let route = &rules["rules"][1]["route"];
    assert_eq!(
        route["target"]["candidates"][0]["group"]["name"],
        route["target"]["candidates"][1]["group"]["name"]
    );
    assert_ne!(
        route["target"]["candidates"][0]["group"]["sourceId"],
        route["target"]["candidates"][1]["group"]["sourceId"]
    );
    let mut invalid = rules;
    invalid["rules"][1]["route"]["target"]["candidates"] = json!([]);
    assert!(serde_json::from_value::<ApplicationRules>(invalid).is_err());
}

#[test]
fn bridge_classifies_integral_versions_within_u16() {
    assert_eq!(
        decode_event(serde_json::from_str(r#"{"version":2.0}"#).unwrap())
            .unwrap_err()
            .code,
        ErrorCode::VersionConflict
    );
    assert_eq!(
        decode_event(json!({"version": 65536})).unwrap_err().code,
        ErrorCode::ValidationFailed
    );
    let snapshot = decode_snapshot(
        serde_json::from_str::<Value>(include_str!("../../../fixtures/v1/scenarios.json")).unwrap()
            ["noConfiguration"]
            .clone(),
    )
    .unwrap();
    let mut raw = serde_json::to_value(snapshot).unwrap();
    raw["version"] = json!(1.0);
    assert_eq!(decode_snapshot(raw).unwrap().version, 1);
}

#[test]
fn runtime_events_pair_applied_state_and_recover_update_progress() {
    use flclash_contracts::runtime::RuntimeDelta;
    let events: Value =
        serde_json::from_str(include_str!("../../../fixtures/v1/applied-events.json")).unwrap();
    let recovered = decode_snapshot(events["recovered"].clone()).unwrap();
    let applied = decode_event(events["applied"].clone()).unwrap();
    let RuntimeDelta::Applied { core, config } = applied.delta else {
        panic!("expected applied runtime delta");
    };
    assert_eq!(*core, recovered.state.core);
    assert_eq!(*config, recovered.state.config);
    assert_eq!(
        core.selected_nodes[0].group.source_id,
        config.active_source_ids[0]
    );
    let download = decode_event(events["download"].clone()).unwrap();
    assert_eq!(
        download.delta,
        RuntimeDelta::Update {
            update: recovered.state.update
        }
    );
    assert!(decode_event(events["verify"].clone()).is_ok());
    assert_eq!(
        decode_event(events["cleared"].clone()).unwrap().delta,
        RuntimeDelta::Update { update: None }
    );
    let mut partial = events["applied"].clone();
    partial["delta"] = json!({"kind": "config", "config": config});
    assert_eq!(
        decode_event(partial).unwrap_err().code,
        ErrorCode::ValidationFailed
    );
}
