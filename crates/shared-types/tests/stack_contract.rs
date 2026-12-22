use serde_json::{Value, json};
use shared_types::{ForeignStackTool, STACK_SCHEMA_VERSION, Stack, StackProvenance};

const IMPORTED_AT_UNIX_MS: i64 = 1_700_000_000_000;
const ILLEGAL_PROVENANCE_SHAPES: usize = 5;

fn snapshot() -> Value {
    json!({
        "tool": "graphite",
        "location": ".git/.graphite_cache_persist",
        "detectedFormat": "graphite-cache",
        "detectedVersion": "1",
        "digest": "sha256:0f"
    })
}

fn stack_with(provenance: Value, extra: Option<(&str, Value)>) -> Value {
    let mut document = json!({
        "id": "stack-one",
        "repositoryIdentity": "directory:1:1",
        "trunkBranch": "main",
        "displayName": null,
        "schemaVersion": STACK_SCHEMA_VERSION,
        "provenance": provenance,
        "nodes": [],
        "edges": [],
        "nativeChainOverrides": []
    });
    if let Some((key, value)) = extra {
        document.as_object_mut().unwrap().insert(key.to_string(), value);
    }
    document
}

fn imported_provenance() -> Value {
    json!({
        "kind": "imported",
        "record": { "snapshot": snapshot(), "importedAtUnixMs": IMPORTED_AT_UNIX_MS }
    })
}

#[test]
fn imported_provenance_carries_its_single_import_record() {
    let decoded: Stack = serde_json::from_value(stack_with(imported_provenance(), None)).unwrap();
    let StackProvenance::Imported { record } = &decoded.provenance else {
        panic!("expected imported provenance: {:?}", decoded.provenance);
    };
    assert_eq!(record.snapshot.tool, ForeignStackTool::Graphite);
    assert_eq!(record.imported_at_unix_ms, IMPORTED_AT_UNIX_MS);
    assert!(decoded.frozen_branches.is_empty());
    assert_eq!(
        serde_json::to_value(&decoded).unwrap(),
        stack_with(imported_provenance(), Some(("frozenBranches", json!([]))))
    );
}

#[test]
fn stack_display_name_defaults_for_existing_payloads_and_round_trips() {
    let mut existing = stack_with(json!({"kind": "native"}), None);
    existing.as_object_mut().expect("stack object").remove("displayName");
    let mut decoded: Stack = serde_json::from_value(existing).expect("legacy stack decoded");
    assert_eq!(decoded.display_name, None);
    decoded.display_name = Some("Phase 4 delivery".to_string());
    let encoded = serde_json::to_value(&decoded).expect("named stack encoded");
    assert_eq!(encoded["displayName"], "Phase 4 delivery");
}

#[test]
fn provenance_and_import_record_cannot_disagree() {
    let illegal_documents: [Value; ILLEGAL_PROVENANCE_SHAPES] = [
        stack_with(json!({"kind": "native"}), Some(("importRecord", imported_provenance()))),
        stack_with(json!({"kind": "imported"}), None),
        stack_with(json!({"kind": "imported", "tool": "graphite"}), None),
        stack_with(
            json!({
                "kind": "imported",
                "tool": "ghStack",
                "record": { "snapshot": snapshot(), "importedAtUnixMs": IMPORTED_AT_UNIX_MS }
            }),
            None,
        ),
        stack_with(
            json!({"kind": "native", "record": {"snapshot": snapshot(), "importedAtUnixMs": 0}}),
            None,
        ),
    ];
    let accepted: Vec<String> = illegal_documents
        .iter()
        .filter_map(|document| serde_json::from_value::<Stack>(document.clone()).ok())
        .map(|stack| format!("{:?}", stack.provenance))
        .collect();
    let rejected = illegal_documents
        .iter()
        .filter(|document| serde_json::from_value::<Stack>((*document).clone()).is_err())
        .count();
    assert!(accepted.is_empty(), "illegal provenance accepted: {accepted:?}");
    assert_eq!(rejected, ILLEGAL_PROVENANCE_SHAPES);
    assert!(serde_json::from_value::<Stack>(stack_with(imported_provenance(), None)).is_ok());
}
