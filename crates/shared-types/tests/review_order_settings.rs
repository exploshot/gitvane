use shared_types::{AppSettings, ReviewOrderRules};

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
