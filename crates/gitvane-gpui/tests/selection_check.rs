use gitvane_gpui::model::{CheckEffect, SELECTION_RECHECK_LIMIT, SelectionChecks};
use shared_errors::{Error, HistoryIndexRetry};

const FIRST_LOAD: u64 = 1;
const LATER_LOAD: u64 = 2;

fn superseded() -> Error {
    Error::Validation { reason: "history snapshot expired".to_owned() }
}

fn unreachable_sha() -> Vec<String> {
    vec!["abc".to_owned()]
}

#[test]
fn a_superseded_check_is_dropped_without_a_false_history_error() {
    let mut checks = SelectionChecks::default();
    let first = checks.begin(FIRST_LOAD);
    let second = checks.begin(FIRST_LOAD);
    assert_eq!(checks.resolve(first, FIRST_LOAD, true, Err(superseded())), CheckEffect::Stale);
    assert_eq!(checks.resolve(first, FIRST_LOAD, true, Ok(unreachable_sha())), CheckEffect::Stale);
    assert_eq!(checks.resolve(second, FIRST_LOAD, true, Ok(unreachable_sha())), CheckEffect::Clear);
}

#[test]
fn a_check_for_replaced_members_is_rechecked_not_discarded() {
    let mut checks = SelectionChecks::default();
    let generation = checks.begin(FIRST_LOAD);
    assert_eq!(
        checks.resolve(generation, FIRST_LOAD, false, Ok(unreachable_sha())),
        CheckEffect::Recheck
    );
}

#[test]
fn a_current_check_that_loses_its_snapshot_is_retried_then_reported() {
    assert!(SELECTION_RECHECK_LIMIT > 0);
    let mut checks = SelectionChecks::default();
    for _ in 0..SELECTION_RECHECK_LIMIT {
        let generation = checks.begin(FIRST_LOAD);
        assert_eq!(
            checks.resolve(generation, FIRST_LOAD, true, Err(superseded())),
            CheckEffect::Recheck
        );
    }
    let generation = checks.begin(FIRST_LOAD);
    assert!(matches!(
        checks.resolve(generation, FIRST_LOAD, true, Err(superseded())),
        CheckEffect::Report(_)
    ));
}

#[test]
fn a_reachable_selection_is_kept_and_resets_the_retry_budget() {
    let mut checks = SelectionChecks::default();
    let lost = checks.begin(FIRST_LOAD);
    assert_eq!(checks.resolve(lost, FIRST_LOAD, true, Err(superseded())), CheckEffect::Recheck);
    assert!(SELECTION_RECHECK_LIMIT > 0);
    let kept = checks.begin(FIRST_LOAD);
    assert_eq!(checks.resolve(kept, FIRST_LOAD, true, Ok(Vec::new())), CheckEffect::Keep);
    for _ in 0..SELECTION_RECHECK_LIMIT {
        let generation = checks.begin(FIRST_LOAD);
        assert_eq!(
            checks.resolve(generation, FIRST_LOAD, true, Err(superseded())),
            CheckEffect::Recheck
        );
    }
}

#[test]
fn a_clear_after_a_newer_load_began_is_rechecked_not_applied() {
    let mut checks = SelectionChecks::default();
    let generation = checks.begin(FIRST_LOAD);
    assert_eq!(
        checks.resolve(generation, LATER_LOAD, true, Ok(unreachable_sha())),
        CheckEffect::Recheck
    );
    let rechecked = checks.begin(LATER_LOAD);
    assert_eq!(
        checks.resolve(rechecked, LATER_LOAD, true, Ok(unreachable_sha())),
        CheckEffect::Clear
    );
}

#[test]
fn a_busy_history_index_is_retried_then_reported() {
    assert!(SELECTION_RECHECK_LIMIT > 0);
    let busy = || Error::HistoryIndexRetry { reason: HistoryIndexRetry::ReferencesChanged };
    let mut checks = SelectionChecks::default();
    for _ in 0..SELECTION_RECHECK_LIMIT {
        let generation = checks.begin(FIRST_LOAD);
        assert_eq!(checks.resolve(generation, FIRST_LOAD, true, Err(busy())), CheckEffect::Recheck);
    }
    let generation = checks.begin(FIRST_LOAD);
    assert!(matches!(
        checks.resolve(generation, FIRST_LOAD, true, Err(busy())),
        CheckEffect::Report(_)
    ));
}

#[test]
fn only_admitted_results_count_as_resolved() {
    let mut checks = SelectionChecks::default();
    let first = checks.begin(FIRST_LOAD);
    let second = checks.begin(FIRST_LOAD);
    checks.resolve(first, FIRST_LOAD, true, Ok(Vec::new()));
    assert_eq!(checks.resolved(), 0);
    checks.resolve(second, FIRST_LOAD, true, Ok(Vec::new()));
    assert_eq!(checks.resolved(), 1);
}
