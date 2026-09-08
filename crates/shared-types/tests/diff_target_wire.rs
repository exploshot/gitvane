use serde_json::json;
use shared_types::DiffTarget;

#[test]
fn diff_target_variants_round_trip_with_camel_case_fields() {
    let targets = [
        DiffTarget::WorkdirToIndex,
        DiffTarget::IndexToHead,
        DiffTarget::TreeToTree { old_sha: "before".into(), new_sha: "after".into() },
        DiffTarget::EmptyTreeToTree { new_sha: "first".into() },
    ];
    let values: Vec<_> =
        targets.iter().map(|target| serde_json::to_value(target).unwrap()).collect();
    assert_eq!(values.len(), targets.len());
    assert!(values.len() > 1);
    assert_eq!(values[2], json!({"kind": "treeToTree", "oldSha": "before", "newSha": "after"}));
    assert_eq!(values[3], json!({"kind": "emptyTreeToTree", "newSha": "first"}));
    for value in values {
        let restored: DiffTarget = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(restored).unwrap(), value);
    }
}
