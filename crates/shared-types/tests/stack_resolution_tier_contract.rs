use serde_json::{Value, json};
use shared_types::{
    StackOperationStep, StackResolutionDetail, StackResolutionProvenance, StackResolutionTier,
};

fn step_action() -> Value {
    json!({
        "kind": "refUpdate",
        "refName": "refs/heads/feature",
        "expectedOid": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "newOid": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "backupRef": "refs/gitvane/backups/feature"
    })
}

fn step_json(resolution: Option<&str>, resolution_detail: Option<Value>) -> Value {
    let mut document = json!({
        "ordinal": 0,
        "branchName": "feature",
        "action": step_action(),
        "state": "pending",
        "resolution": resolution
    });
    if let Some(detail) = resolution_detail {
        document
            .as_object_mut()
            .expect("step document is an object")
            .insert("resolutionDetail".to_string(), detail);
    }
    document
}

#[test]
fn step_without_resolution_detail_decodes_as_before_and_omits_it_when_absent() {
    let legacy = step_json(Some("cherryPick"), None);
    let decoded: StackOperationStep =
        serde_json::from_value(legacy.clone()).expect("legacy step decodes");
    assert_eq!(decoded.resolution, Some(StackResolutionTier::CherryPick));
    assert_eq!(decoded.resolution_detail, None);
    assert_eq!(serde_json::to_value(&decoded).expect("step re-serializes"), legacy);
}

#[test]
fn structural_resolution_detail_round_trips_with_human_approved_provenance() {
    let detail = json!({ "engineVersion": 2, "provenance": "humanApproved" });
    let document = step_json(Some("structural"), Some(detail));
    let decoded: StackOperationStep =
        serde_json::from_value(document.clone()).expect("structural step decodes");
    assert_eq!(
        decoded.resolution_detail,
        Some(StackResolutionDetail {
            engine_version: 2,
            provenance: StackResolutionProvenance::HumanApproved,
        })
    );
    assert_eq!(serde_json::to_value(&decoded).expect("step re-serializes"), document);
}
