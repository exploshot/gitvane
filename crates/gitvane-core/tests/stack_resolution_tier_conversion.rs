use gitvane_core::stack_convert::stack_resolution_tier_to_stored;
use shared_errors::{Error, StackRejection};
use shared_types::StackResolutionTier;
use store::StoredStackResolutionTier;

#[test]
fn cherry_pick_and_synthetic_anchor_convert_to_their_stored_variant() {
    let convertible: [(StackResolutionTier, StoredStackResolutionTier); 2] = [
        (StackResolutionTier::CherryPick, StoredStackResolutionTier::CherryPick),
        (StackResolutionTier::SyntheticAnchor, StoredStackResolutionTier::SyntheticAnchor),
    ];
    assert_eq!(convertible.len(), 2);
    for (tier, expected) in convertible {
        let stored = stack_resolution_tier_to_stored(tier).unwrap();
        assert_eq!(stored, expected);
    }
}

#[test]
fn structural_tier_is_rejected_until_ngg_549_migrates_the_check_constraint() {
    let rejection = stack_resolution_tier_to_stored(StackResolutionTier::Structural).unwrap_err();
    assert!(matches!(
        rejection,
        Error::Stack { reason: StackRejection::StructuralResolutionPersistenceUnsupported }
    ));
}
