use gitvane_gpui::model::{CheckEffect, SELECTION_RECHECK_LIMIT, SelectionChecks};
use shared_errors::Error;

fn superseded() -> Error {
    Error::Validation { reason: "history snapshot expired".to_owned() }
}

fn unreachable_sha() -> Vec<String> {
    vec!["abc".to_owned()]
}

#[test]
fn a_superseded_check_is_dropped_without_a_false_history_error() {
    let mut checks = SelectionChecks::default();
    let first = checks.begin();
    let second = checks.begin();
    assert_eq!(checks.resolve(first, true, Err(superseded())), CheckEffect::Stale);
    assert_eq!(checks.resolve(first, true, Ok(unreachable_sha())), CheckEffect::Stale);
    assert_eq!(checks.resolve(second, true, Ok(unreachable_sha())), CheckEffect::Clear);
}

#[test]
fn a_check_for_replaced_members_is_rechecked_not_discarded() {
    let mut checks = SelectionChecks::default();
    let generation = checks.begin();
    assert_eq!(checks.resolve(generation, false, Ok(unreachable_sha())), CheckEffect::Recheck);
}

#[test]
fn a_current_check_that_loses_its_snapshot_is_retried_then_reported() {
    let mut checks = SelectionChecks::default();
    for _ in 0..SELECTION_RECHECK_LIMIT {
        let generation = checks.begin();
        assert_eq!(checks.resolve(generation, true, Err(superseded())), CheckEffect::Recheck);
    }
    let generation = checks.begin();
    assert!(matches!(checks.resolve(generation, true, Err(superseded())), CheckEffect::Report(_)));
}

#[test]
fn a_reachable_selection_is_kept_and_resets_the_retry_budget() {
    let mut checks = SelectionChecks::default();
    let lost = checks.begin();
    assert_eq!(checks.resolve(lost, true, Err(superseded())), CheckEffect::Recheck);
    let kept = checks.begin();
    assert_eq!(checks.resolve(kept, true, Ok(Vec::new())), CheckEffect::Keep);
    for _ in 0..SELECTION_RECHECK_LIMIT {
        let generation = checks.begin();
        assert_eq!(checks.resolve(generation, true, Err(superseded())), CheckEffect::Recheck);
    }
}
