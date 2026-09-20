use shared_types::{
    AppSettings, ReviewOrderRules, SurfaceDensity, REVIEW_ORDER_RULE_TABLE_VERSION,
    REVIEW_RELATION_KIND_COUNT, REVIEW_SIGNAL_COUNT,
};

#[test]
fn stored_settings_without_review_order_decode_to_the_default_rule_table() {
    let stored = serde_json::json!({
        "general": { "restoreSessionOnLaunch": true },
        "appearance": { "density": "compact" },
    });
    let decoded =
        serde_json::from_value::<AppSettings>(stored).expect("decode pre-NGG-323 app settings");
    assert!(decoded.general.restore_session_on_launch);
    assert_eq!(decoded.appearance.density, SurfaceDensity::Compact);
    assert_eq!(decoded.review_order, ReviewOrderRules::default());
    assert_eq!(decoded.review_order.version, REVIEW_ORDER_RULE_TABLE_VERSION);
    assert_eq!(decoded.review_order.global.relation_weights.len(), REVIEW_RELATION_KIND_COUNT);
    assert_eq!(decoded.review_order.global.signal_weights.len(), REVIEW_SIGNAL_COUNT);
    decoded.review_order.validated().expect("restored rules are valid");
}

#[test]
fn settings_carry_the_review_order_rules_over_the_wire() {
    let settings = AppSettings::default();
    let encoded = serde_json::to_value(&settings).expect("serialize app settings");
    assert_eq!(encoded["reviewOrder"]["version"], REVIEW_ORDER_RULE_TABLE_VERSION);
    assert_eq!(encoded["reviewOrder"]["overrides"], serde_json::json!([]));
    assert!(encoded["reviewOrder"]["global"]["relationWeights"].is_array());
    let decoded = serde_json::from_value::<AppSettings>(encoded).expect("decode app settings");
    assert_eq!(decoded, settings);
}
