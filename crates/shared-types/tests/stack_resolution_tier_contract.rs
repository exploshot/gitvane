use serde_json::{json, Value};
use shared_types::{
    StackOperationStep, StackResolutionDetail, StackResolutionProvenance, StackResolutionTier,
};

const RESOLUTION_TIER_WIRE_FORMS: [(StackResolutionTier, &str); 3] = [
    (StackResolutionTier::CherryPick, "cherryPick"),
    (StackResolutionTier::SyntheticAnchor, "syntheticAnchor"),
    (StackResolutionTier::Structural, "structural"),
];

fn tier_index(tier: StackResolutionTier) -> usize {
    match tier {
        StackResolutionTier::CherryPick => 0,
        StackResolutionTier::SyntheticAnchor => 1,
        StackResolutionTier::Structural => 2,
    }
}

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
fn every_resolution_tier_round_trips_through_its_wire_string() {
    let expected_population = tier_index(StackResolutionTier::Structural) + 1;
    let actual_population = RESOLUTION_TIER_WIRE_FORMS
        .iter()
        .map(|(tier, _)| tier_index(*tier))
        .collect::<std::collections::HashSet<_>>()
        .len();
    assert!(actual_population > 0);
    assert_eq!(actual_population, expected_population);
    for (tier, wire) in RESOLUTION_TIER_WIRE_FORMS {
        let encoded = serde_json::to_value(tier).expect("tier serializes");
        assert_eq!(encoded, json!(wire));
        let decoded: StackResolutionTier =
            serde_json::from_value(json!(wire)).expect("tier deserializes");
        assert_eq!(decoded, tier);
    }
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
fn step_with_no_resolution_at_all_still_decodes_as_before() {
    let legacy = step_json(None, None);
    let decoded: StackOperationStep =
        serde_json::from_value(legacy.clone()).expect("unresolved step decodes");
    assert_eq!(decoded.resolution, None);
    assert_eq!(decoded.resolution_detail, None);
    assert_eq!(serde_json::to_value(&decoded).expect("step re-serializes"), legacy);
}

#[test]
fn structural_resolution_detail_round_trips_with_automatic_provenance() {
    let detail = json!({ "engineVersion": 1, "provenance": "automatic" });
    let document = step_json(Some("structural"), Some(detail));
    let decoded: StackOperationStep =
        serde_json::from_value(document.clone()).expect("structural step decodes");
    assert_eq!(decoded.resolution, Some(StackResolutionTier::Structural));
    assert_eq!(
        decoded.resolution_detail,
        Some(StackResolutionDetail {
            engine_version: 1,
            provenance: StackResolutionProvenance::Automatic,
        })
    );
    assert_eq!(serde_json::to_value(&decoded).expect("step re-serializes"), document);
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

#[test]
fn step_rejects_unknown_fields() {
    let mut document = step_json(Some("cherryPick"), None);
    document
        .as_object_mut()
        .expect("step document is an object")
        .insert("unknownField".to_string(), json!(true));
    let result: Result<StackOperationStep, _> = serde_json::from_value(document);
    assert!(result.is_err());
}

#[test]
fn step_rejects_missing_or_unrelated_resolution_detail() {
    let detail = json!({ "engineVersion": 1, "provenance": "automatic" });
    let invalid = [
        step_json(Some("structural"), None),
        step_json(Some("cherryPick"), Some(detail.clone())),
        step_json(Some("syntheticAnchor"), Some(detail.clone())),
        step_json(None, Some(detail)),
    ];
    assert!(invalid.len() >= tier_index(StackResolutionTier::Structural) + 1);
    for document in invalid {
        let result: Result<StackOperationStep, _> = serde_json::from_value(document);
        assert!(result.is_err());
    }
}
