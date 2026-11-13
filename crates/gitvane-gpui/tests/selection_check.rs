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

fn recheck_count(checks: &mut SelectionChecks, failure: impl Fn() -> Error) -> usize {
    let mut rechecks = 0;
    loop {
        let generation = checks.begin(FIRST_LOAD);
        match checks.resolve(generation, FIRST_LOAD, true, Err(failure())) {
            CheckEffect::Recheck => rechecks += 1,
            _ => return rechecks,
        }
    }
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
    let mut checks = SelectionChecks::default();
    let rechecks = recheck_count(&mut checks, superseded);
    assert!(rechecks > 0);
    assert_eq!(rechecks, SELECTION_RECHECK_LIMIT as usize);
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
    let kept = checks.begin(FIRST_LOAD);
    assert_eq!(checks.resolve(kept, FIRST_LOAD, true, Ok(Vec::new())), CheckEffect::Keep);
    let rechecks = recheck_count(&mut checks, superseded);
    assert!(rechecks > 0);
    assert_eq!(rechecks, SELECTION_RECHECK_LIMIT as usize);
}

#[test]
fn a_clear_after_a_newer_load_began_is_deferred_until_that_load_applies() {
    let mut checks = SelectionChecks::default();
    let generation = checks.begin(FIRST_LOAD);
    assert_eq!(
        checks.resolve(generation, LATER_LOAD, true, Ok(unreachable_sha())),
        CheckEffect::Defer
    );
    checks.hold(unreachable_sha());
    assert!(checks.release(&unreachable_sha()));
    assert!(!checks.release(&unreachable_sha()));
}

#[test]
fn a_held_clear_is_not_released_for_a_different_selection() {
    let mut checks = SelectionChecks::default();
    checks.hold(unreachable_sha());
    assert!(!checks.release(&["def".to_owned()]));
}

#[test]
fn a_new_check_drops_the_held_clear() {
    let mut checks = SelectionChecks::default();
    checks.hold(unreachable_sha());
    checks.begin(LATER_LOAD);
    assert!(!checks.release(&unreachable_sha()));
}

#[test]
fn a_cancelled_check_resolves_as_stale_and_never_retries() {
    let mut checks = SelectionChecks::default();
    let in_flight = checks.begin(FIRST_LOAD);
    checks.hold(unreachable_sha());
    checks.cancel();
    assert_eq!(checks.resolve(in_flight, FIRST_LOAD, true, Err(superseded())), CheckEffect::Stale);
    assert_eq!(
        checks.resolve(in_flight, FIRST_LOAD, true, Ok(unreachable_sha())),
        CheckEffect::Stale
    );
    assert!(!checks.release(&unreachable_sha()));
}

#[test]
fn a_busy_history_index_is_retried_then_reported() {
    let busy = || Error::HistoryIndexRetry { reason: HistoryIndexRetry::ReferencesChanged };
    let mut checks = SelectionChecks::default();
    let rechecks = recheck_count(&mut checks, busy);
    assert!(rechecks > 0);
    assert_eq!(rechecks, SELECTION_RECHECK_LIMIT as usize);
    let generation = checks.begin(FIRST_LOAD);
    assert!(matches!(
        checks.resolve(generation, FIRST_LOAD, true, Err(busy())),
        CheckEffect::Report(_)
    ));
}

#[test]
fn every_begin_and_cancel_advances_the_started_count() {
    let mut checks = SelectionChecks::default();
    assert_eq!(checks.started(), 0);
    checks.begin(FIRST_LOAD);
    checks.begin(FIRST_LOAD);
    checks.cancel();
    assert_eq!(checks.started(), 3);
}
