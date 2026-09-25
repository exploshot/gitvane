use gitvane_core::stack_convert::{
    stack_operation_step_to_stored, stack_resolution_detail_to_stored,
    stack_resolution_tier_to_stored, stored_stack_resolution_detail_to_dto,
    stored_stack_resolution_tier_to_dto,
};
use serde_json::json;
use shared_errors::Error;
use shared_types::{StackResolutionDetail, StackResolutionProvenance, StackResolutionTier};
use store::{
    StoredStackResolutionDetail, StoredStackResolutionProvenance, StoredStackResolutionTier,
};

fn tier_index(tier: StackResolutionTier) -> usize {
    match tier {
        StackResolutionTier::CherryPick => 0,
        StackResolutionTier::SyntheticAnchor => 1,
        StackResolutionTier::Structural => 2,
    }
}

fn provenance_index(provenance: StackResolutionProvenance) -> usize {
    match provenance {
        StackResolutionProvenance::Automatic => 0,
        StackResolutionProvenance::HumanApproved => 1,
    }
}

#[test]
fn every_resolution_tier_converts_to_its_stored_variant_and_back() {
    let tiers: [(StackResolutionTier, StoredStackResolutionTier); 3] = [
        (StackResolutionTier::CherryPick, StoredStackResolutionTier::CherryPick),
        (StackResolutionTier::SyntheticAnchor, StoredStackResolutionTier::SyntheticAnchor),
        (StackResolutionTier::Structural, StoredStackResolutionTier::Structural),
    ];
    let actual_population = tiers
        .iter()
        .map(|(tier, _)| tier_index(*tier))
        .collect::<std::collections::HashSet<_>>()
        .len();
    assert!(actual_population > 0);
    assert_eq!(actual_population, tier_index(StackResolutionTier::Structural) + 1);
    for (tier, expected) in tiers {
        let stored = stack_resolution_tier_to_stored(tier);
        assert_eq!(stored, expected);
        assert_eq!(stored_stack_resolution_tier_to_dto(stored), tier);
    }
}

#[test]
fn every_resolution_provenance_round_trips_with_its_engine_version() {
    let details: [(StackResolutionDetail, StoredStackResolutionDetail); 2] = [
        (
            StackResolutionDetail {
                engine_version: 0,
                provenance: StackResolutionProvenance::Automatic,
            },
            StoredStackResolutionDetail {
                engine_version: 0,
                provenance: StoredStackResolutionProvenance::Automatic,
            },
        ),
        (
            StackResolutionDetail {
                engine_version: u32::MAX,
                provenance: StackResolutionProvenance::HumanApproved,
            },
            StoredStackResolutionDetail {
                engine_version: u32::MAX,
                provenance: StoredStackResolutionProvenance::HumanApproved,
            },
        ),
    ];
    let actual_population = details
        .iter()
        .map(|(detail, _)| provenance_index(detail.provenance))
        .collect::<std::collections::HashSet<_>>()
        .len();
    assert!(actual_population > 0);
    assert_eq!(actual_population, provenance_index(StackResolutionProvenance::HumanApproved) + 1);
    for (detail, expected) in details {
        let stored = stack_resolution_detail_to_stored(detail);
        assert_eq!(stored, expected);
        assert_eq!(stored_stack_resolution_detail_to_dto(stored), detail);
    }
}

#[test]
fn conversion_refuses_a_detail_on_a_non_structural_tier() {
    let mut step = serde_json::from_value::<shared_types::StackOperationStep>(json!({
        "ordinal": 0,
        "branchName": "feature",
        "action": {
            "kind": "refUpdate",
            "refName": "refs/heads/feature",
            "expectedOid": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "newOid": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "backupRef": "refs/gitvane/backups/feature"
        },
        "state": "applied",
        "resolution": "structural",
        "resolutionDetail": { "engineVersion": 1, "provenance": "automatic" }
    }))
    .expect("valid structural step");
    step.resolution = Some(StackResolutionTier::CherryPick);
    let result = stack_operation_step_to_stored(&step);
    assert!(matches!(result, Err(Error::Validation { .. })));
}
