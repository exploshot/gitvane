use gitvane_core::stack_convert::{
    stack_resolution_tier_to_stored, stored_stack_resolution_tier_to_dto,
};
use shared_types::StackResolutionTier;
use store::StoredStackResolutionTier;

fn tier_index(tier: StackResolutionTier) -> usize {
    match tier {
        StackResolutionTier::CherryPick => 0,
        StackResolutionTier::SyntheticAnchor => 1,
        StackResolutionTier::Structural => 2,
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
