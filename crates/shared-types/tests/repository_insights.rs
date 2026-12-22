use shared_types::{MessageAvailability, MessageInsights, MessageUnavailableReason};

#[test]
fn unavailable_messages_insights_have_no_misleading_sample() {
    let report = MessageInsights::unavailable(MessageUnavailableReason::Repository);
    let wire = serde_json::to_value(&report).expect("serialize message insights");
    assert_eq!(wire["availability"], "unavailable");
    assert_eq!(wire["unavailableReason"], "repository");
    assert_eq!(wire["sampledCommits"], 0);
    assert_eq!(wire["conventionalPercent"], 0);
    assert_eq!(wire["suggestedType"], serde_json::Value::Null);
    let decoded: MessageInsights =
        serde_json::from_value(wire).expect("deserialize message insights");
    assert_eq!(decoded.availability, MessageAvailability::Unavailable);
}

#[test]
fn typed_ownership_reasons_preserve_the_existing_wire_strings() {
    use shared_types::repository_insights::OwnershipGapUnavailability;
    let unknown = OwnershipGapUnavailability::SyntaxUnknown;
    assert_eq!(serde_json::to_value(&unknown).unwrap(), "ownership syntax unknown");
    assert_eq!(
        serde_json::from_str::<OwnershipGapUnavailability>("\"ownership syntax unknown\"").unwrap(),
        unknown
    );
    let limited = OwnershipGapUnavailability::Limited("CODEOWNERS cannot be read".into());
    assert_eq!(serde_json::to_value(&limited).unwrap(), "CODEOWNERS cannot be read");
    assert_eq!(
        serde_json::from_str::<OwnershipGapUnavailability>("\"CODEOWNERS cannot be read\"")
            .unwrap(),
        limited
    );
}
