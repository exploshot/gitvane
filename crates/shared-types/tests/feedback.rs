use shared_types::{FeedbackAttachmentKind, FeedbackDraft};

#[test]
fn feedback_wire_contract_accepts_legacy_empty_and_named_attachments() {
    let legacy = serde_json::json!({
        "reporter": {"kind": "anonymous"},
        "summary": "Issue",
        "description": "Details",
        "kindId": "157-44"
    });
    let draft: FeedbackDraft = serde_json::from_value(legacy).unwrap();
    assert!(!draft.summary.is_empty());
    assert!(draft.attachments.is_empty());
    let wire = serde_json::json!({
        "reporter": {"kind": "anonymous"},
        "summary": "Issue",
        "description": "Details",
        "kindId": "157-44",
        "attachments": [{
            "kind": "userImage",
            "fileName": "capture.png",
            "contentType": "image/png",
            "dataBase64": "iVBORw0KGgo="
        }]
    });
    let draft: FeedbackDraft = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(draft.attachments.len(), 1);
    assert_eq!(draft.attachments[0].kind, FeedbackAttachmentKind::UserImage);
    assert_eq!(serde_json::to_value(draft).unwrap(), wire);
}
