use serde_json::{Value, json};
use shared_errors::StackRejection;
use shared_types::ipc_refusal::IpcStackRefusal;
use shared_types::{
    ForeignStackTool, STACK_SCHEMA_VERSION, Stack, StackBranchUnavailable, StackImportPreview,
    StackImportRecord, StackProvenance,
};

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

#[test]
fn stack_branch_unavailable_reasons_have_stable_wire_names() {
    assert_eq!(
        serde_json::to_value(StackBranchUnavailable::MissingBranch).unwrap(),
        json!("missingBranch")
    );
    assert_eq!(
        serde_json::to_value(StackBranchUnavailable::MissingParent).unwrap(),
        json!("missingParent")
    );
    assert_eq!(
        serde_json::to_value(StackBranchUnavailable::NoCommonAncestor).unwrap(),
        json!("noCommonAncestor")
    );
}

#[test]
fn recovery_stale_refusal_has_stable_wire_name() {
    let reason = StackRejection::StackRecoveryPreviewStale { stack_id: "stack-one".to_owned() };
    let refusal = IpcStackRefusal::from(&reason);
    assert_eq!(refusal, IpcStackRefusal::StackRecoveryPreviewStale);
    assert_eq!(serde_json::to_value(refusal).unwrap(), json!("stackRecoveryPreviewStale"));
}

#[test]
fn stack_land_refusals_have_stable_wire_names() {
    let cases = [
        (IpcStackRefusal::LandEmpty, "landEmpty"),
        (IpcStackRefusal::LandTrunkUnavailable, "landTrunkUnavailable"),
        (IpcStackRefusal::LandHeadsOutsideTrunk, "landHeadsOutsideTrunk"),
        (IpcStackRefusal::LandBindingMissing, "landBindingMissing"),
        (IpcStackRefusal::LandProviderUnsupported, "landProviderUnsupported"),
        (IpcStackRefusal::LandPreviewStale, "landPreviewStale"),
        (IpcStackRefusal::LandSourceRepositoryMismatch, "landSourceRepositoryMismatch"),
    ];
    assert!(!cases.is_empty());
    for (reason, wire_name) in cases {
        assert_eq!(serde_json::to_value(reason).unwrap(), json!(wire_name));
    }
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
fn stack_frozen_branches_default_for_existing_payloads_and_serialize_when_present() {
    let mut decoded: Stack =
        serde_json::from_value(stack_with(imported_provenance(), None)).unwrap();
    assert!(decoded.frozen_branches.is_empty());
    decoded.frozen_branches.push("stack/a".to_string());
    let encoded = serde_json::to_value(&decoded).unwrap();
    assert_eq!(encoded["frozenBranches"], json!(["stack/a"]));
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

#[test]
fn import_preview_and_record_share_one_snapshot_shape() {
    let preview: StackImportPreview = serde_json::from_value(json!({
        "snapshot": snapshot(),
        "stacks": [],
        "unimportable": [],
        "membershipChoices": [],
        "bindingHints": [{ "branchName": "stack/a", "changeRequestNumber": 7 }],
        "frozenBranches": ["stack/a"]
    }))
    .unwrap();
    let record: StackImportRecord = serde_json::from_value(
        json!({ "snapshot": snapshot(), "importedAtUnixMs": IMPORTED_AT_UNIX_MS }),
    )
    .unwrap();
    assert_eq!(preview.snapshot, record.snapshot);
    assert_eq!(preview.binding_hints.len(), 1);
    assert_eq!(preview.binding_hints[0].change_request_number, 7);
    assert_eq!(preview.frozen_branches, ["stack/a"]);
    let without_hints = json!({
        "snapshot": snapshot(),
        "stacks": [],
        "unimportable": [],
        "membershipChoices": []
    });
    assert!(serde_json::from_value::<StackImportPreview>(without_hints).is_err());
    let duplicated_fields = json!({
        "snapshot": snapshot(),
        "tool": "graphite",
        "snapshotDigest": "sha256:0f",
        "stacks": [],
        "unimportable": [],
        "membershipChoices": [],
        "bindingHints": [],
        "frozenBranches": []
    });
    assert!(serde_json::from_value::<StackImportPreview>(duplicated_fields).is_err());
}
