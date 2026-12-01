use flclash_contracts::config::NetworkSettings;
use serde_json::json;

#[test]
fn missing_and_explicit_subscription_tls_preferences_round_trip() {
    for value in [
        json!({}),
        json!({ "subscriptionCheckCertificate": true }),
        json!({ "subscriptionCheckCertificate": false }),
    ] {
        let settings: NetworkSettings = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(settings).unwrap(), value);
    }
}
