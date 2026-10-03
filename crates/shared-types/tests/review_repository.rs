use std::collections::BTreeSet;

use serde_json::json;
use shared_types::ipc_refusal::IpcReviewRepositoryRefusal;
use shared_types::{ReviewAnalysisStage, ReviewRepositoryPhase, ReviewRepositoryProgress};

const MIN_PHASES: usize = 4;
const MIN_REFUSALS: usize = 16;
const MIN_BUDGETS: usize = 9;

fn source_enum(source: &str, name: &str) -> syn::ItemEnum {
    syn::parse_file(source)
        .expect("valid contract source")
        .items
        .into_iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == name => Some(item),
            _ => None,
        })
        .expect("contract enum exists")
}

#[test]
fn preparation_phases_round_trip_without_ready_failure() {
    let phases = source_enum(include_str!("../src/review_repository.rs"), "ReviewRepositoryPhase");
    assert!(phases.variants.len() >= MIN_PHASES);
    let cases = [
        (ReviewRepositoryPhase::Resolving, "resolving"),
        (ReviewRepositoryPhase::PreparingRepository, "preparingRepository"),
        (ReviewRepositoryPhase::Analyzing, "analyzing"),
        (ReviewRepositoryPhase::Complete, "complete"),
    ];
    assert_eq!(phases.variants.len(), cases.len());
    let mut observed = BTreeSet::new();
    for (phase, wire) in cases {
        let progress = ReviewRepositoryProgress {
            phase,
            stage: None,
            files_done: None,
            files_total: None,
            stacks_done: None,
            stacks_total: None,
            stacks_persisted: None,
        };
        let value = serde_json::to_value(progress).expect("serializable phase");
        assert_eq!(value, json!({ "phase": wire }));
        assert_eq!(
            serde_json::from_value::<ReviewRepositoryProgress>(value).expect("phase round trip"),
            progress
        );
        assert!(observed.insert(wire));
    }
    assert!(observed.len() >= MIN_PHASES);
    for wire in ["failed", "offline", "unknown", "ready", "interrupted"] {
        serde_json::from_value::<ReviewRepositoryProgress>(json!({ "phase": wire }))
            .expect_err("failures and unknown phases cannot be progress");
    }
    let measured = ReviewRepositoryProgress {
        phase: ReviewRepositoryPhase::Analyzing,
        stage: None,
        files_done: Some(1200),
        files_total: Some(3145),
        stacks_done: Some(2),
        stacks_total: Some(8),
        stacks_persisted: Some(1),
    };
    let measured_wire = serde_json::to_value(measured).expect("measured progress serializes");
    assert_eq!(measured_wire["filesDone"], 1200);
    assert_eq!(measured_wire["filesTotal"], 3145);
    assert_eq!(measured_wire["stacksPersisted"], 1);
    assert_eq!(
        serde_json::from_value::<ReviewRepositoryProgress>(measured_wire)
            .expect("measured progress round trip"),
        measured
    );
    for (stage, wire) in [
        (ReviewAnalysisStage::ProcessingFiles, "processingFiles"),
        (ReviewAnalysisStage::Grouping, "grouping"),
        (ReviewAnalysisStage::BuildingStacks, "buildingStacks"),
        (ReviewAnalysisStage::Saving, "saving"),
    ] {
        let update = ReviewRepositoryProgress { stage: Some(stage), ..measured };
        let value = serde_json::to_value(update).expect("stage serializes");
        assert_eq!(value["stage"], wire);
        assert_eq!(
            serde_json::from_value::<ReviewRepositoryProgress>(value).expect("stage round trip"),
            update
        );
    }
    serde_json::from_value::<ReviewRepositoryProgress>(json!({
        "phase": "complete", "error": "offline"
    }))
    .expect_err("a failure cannot be smuggled into complete progress");
    serde_json::from_value::<ReviewRepositoryProgress>(json!({}))
        .expect_err("a missing phase cannot default to complete");
}

#[test]
fn repository_refusal_contract_mirrors_only_fixed_discriminants() {
    let domain = include_str!("../../shared-errors/src/review_repository.rs");
    let ipc = include_str!("../src/ipc_refusal.rs");
    let refusals = source_enum(domain, "ReviewRepositoryRejection");
    let budgets = source_enum(domain, "ReviewRepositoryBudget");
    assert!(refusals.variants.len() >= MIN_REFUSALS);
    assert!(budgets.variants.len() >= MIN_BUDGETS);
    for (domain_enum, ipc_name) in
        [(refusals, "IpcReviewRepositoryRefusal"), (budgets, "IpcReviewRepositoryBudget")]
    {
        let mirror = source_enum(ipc, ipc_name);
        assert_eq!(domain_enum.variants.len(), mirror.variants.len());
        for (variant, mirror_variant) in domain_enum.variants.iter().zip(&mirror.variants) {
            assert_eq!(variant.ident, mirror_variant.ident);
            assert_ne!(variant.ident, "WorkerFailed");
            assert_ne!(variant.ident, "UnsupportedPlatform");
            if variant.ident == "OverBudget" {
                for (fields, expected_type) in [
                    (&variant.fields, "ReviewRepositoryBudget"),
                    (&mirror_variant.fields, "IpcReviewRepositoryBudget"),
                ] {
                    let syn::Fields::Named(fields) = fields else {
                        panic!("budget refusal must have a named resource");
                    };
                    assert_eq!(fields.named.len(), 1);
                    let field = fields.named.first().expect("budget resource exists");
                    assert_eq!(field.ident.as_ref().expect("named resource"), "resource");
                    let syn::Type::Path(ty) = &field.ty else {
                        panic!("budget resource must use a fixed enum");
                    };
                    assert!(ty.path.is_ident(expected_type));
                }
            } else {
                assert!(matches!(variant.fields, syn::Fields::Unit));
                assert!(matches!(mirror_variant.fields, syn::Fields::Unit));
            }
        }
    }
}

#[test]
fn preparation_panicked_maps_to_its_ipc_discriminant() {
    let refusal = IpcReviewRepositoryRefusal::from(
        &shared_errors::ReviewRepositoryRejection::PreparationPanicked,
    );
    let wire = serde_json::to_value(refusal).expect("refusal serializes");
    assert_eq!(wire, json!({ "kind": "preparationPanicked" }));
}
