use gitvane_core::stack_convert::{
    stack_resolution_detail_to_stored, stack_resolution_tier_to_stored,
    stored_stack_resolution_detail_to_dto, stored_stack_resolution_tier_to_dto,
};
use shared_types::{StackResolutionDetail, StackResolutionProvenance, StackResolutionTier};
use store::{
    StoredStackResolutionDetail, StoredStackResolutionProvenance, StoredStackResolutionTier,
};

#[test]
fn every_resolution_tier_converts_to_its_stored_variant_and_back() {
    let tiers: [(StackResolutionTier, StoredStackResolutionTier); 3] = [
        (StackResolutionTier::CherryPick, StoredStackResolutionTier::CherryPick),
        (StackResolutionTier::SyntheticAnchor, StoredStackResolutionTier::SyntheticAnchor),
        (StackResolutionTier::Structural, StoredStackResolutionTier::Structural),
    ];
    assert_eq!(tiers.len(), 3);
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
    assert_eq!(details.len(), 2);
    for (detail, expected) in details {
        let stored = stack_resolution_detail_to_stored(detail);
        assert_eq!(stored, expected);
        assert_eq!(stored_stack_resolution_detail_to_dto(stored), detail);
    }
}
