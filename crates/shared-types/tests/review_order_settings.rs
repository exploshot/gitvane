use shared_types::{
    AppSettings, REVIEW_ORDER_RULE_TABLE_VERSION, REVIEW_RELATION_KIND_COUNT, REVIEW_SIGNAL_COUNT,
    ReviewOrderRules, SurfaceDensity,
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

#[test]
fn a_future_review_order_field_does_not_fail_the_whole_settings_read() {
    let mut review_order =
        serde_json::to_value(ReviewOrderRules::default()).expect("serialize review order rules");
    review_order
        .as_object_mut()
        .expect("review order rules encode as an object")
        .insert("confidenceModelTier".to_owned(), serde_json::json!("beta"));
    let stored = serde_json::json!({
        "general": { "restoreSessionOnLaunch": true },
        "reviewOrder": review_order,
    });
    let decoded = serde_json::from_value::<AppSettings>(stored)
        .expect("a field from a newer build must not fail the whole settings read");
    assert!(decoded.general.restore_session_on_launch);
    assert_eq!(decoded.review_order, ReviewOrderRules::default());
}
