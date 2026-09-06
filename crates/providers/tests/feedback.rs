use providers::feedback::{
    form_field, submission_payload, validate_draft, FEEDBACK_FORM_UUID,
    FEEDBACK_MAX_DESCRIPTION_BYTES,
};
use serde_json::{json, Value};
use shared_errors::Error;
use shared_types::{FeedbackDraft, FeedbackKind};

fn form() -> Value {
    json!({"form":{"uuid":FEEDBACK_FORM_UUID,"useCaptcha":false,"disabled":false,"allowedOrigins":null,
        "blocks":[{"$type":"EmailFeedbackBlock"},{"$type":"SummaryFeedbackBlock"},{"$type":"DescriptionFeedbackBlock"},
        {"$type":"CustomFieldFeedbackBlock","id":"302-3","projectField":{"id":"180-27","$type":"EnumProjectCustomField",
        "field":{"name":"Type","fieldType":{"isMultiValue":false,"valueType":"enum"}}}}]}})
}

fn draft() -> FeedbackDraft {
    FeedbackDraft {
        email: "qa@example.test".into(),
        summary: "A reproducible problem".into(),
        description: "Steps entered by the user".into(),
        kind_id: "157-44".into(),
    }
}

#[test]
fn discovers_form_ids_and_sends_only_explicit_user_fields() {
    let (block, field) = form_field(&form()).unwrap();
    assert_eq!(block, "302-3");
    let kinds = vec![FeedbackKind { id: "157-44".into(), name: "Question".into() }];
    assert!(!kinds.is_empty());
    let payload = submission_payload(&draft(), &field, &kinds).unwrap();
    assert_eq!(
        payload,
        json!({"email":"qa@example.test","summary":"A reproducible problem","description":"Steps entered by the user",
        "articleViews":[],"fields":[{"$type":"SingleEnumIssueCustomField","id":"180-27","value":{"id":"157-44"}}]})
    );
}

#[test]
fn changed_form_contract_fails_visibly_before_submission() {
    let mut cases = vec![];
    for key in ["useCaptcha", "disabled"] {
        let mut changed = form();
        changed["form"][key] = json!(true);
        cases.push(changed);
    }
    let mut changed = form();
    changed["form"]["blocks"].as_array_mut().unwrap().push(json!({"$type":"UnknownRequiredBlock"}));
    cases.push(changed);
    let mut changed = form();
    changed["form"]["blocks"][3]["id"] = json!("../other-form");
    cases.push(changed);
    let mut changed = form();
    changed["form"]["allowedOrigins"] = json!(["https://other.test"]);
    cases.push(changed);
    assert!(cases.len() > 1);
    for case in cases {
        assert!(matches!(form_field(&case), Err(Error::Provider { .. })));
    }
}

#[test]
fn rejects_invalid_or_oversized_feedback_and_unknown_kind() {
    let mut invalid = draft();
    invalid.email = "invalid".into();
    assert!(matches!(validate_draft(&invalid), Err(Error::Validation { .. })));
    invalid = draft();
    invalid.description = "x".repeat(FEEDBACK_MAX_DESCRIPTION_BYTES + 1);
    assert!(matches!(validate_draft(&invalid), Err(Error::Validation { .. })));
    assert!(matches!(submission_payload(&draft(), "180-27", &[]), Err(Error::Provider { .. })));
}
