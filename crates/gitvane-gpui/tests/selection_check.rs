use gitvane_gpui::model::{
    CheckEffect, LoadEffect, LoadGate, SELECTION_RECHECK_LIMIT, SelectionChecks,
};
use shared_errors::{Error, HistoryIndexRetry};

fn superseded() -> Error {
    Error::HistorySnapshotExpired
}

fn unreachable_sha() -> Vec<String> {
    vec!["abc".to_owned()]
}

fn recheck_count(checks: &mut SelectionChecks, failure: impl Fn() -> Error) -> usize {
    let mut rechecks = 0;
    loop {
        let generation = checks.begin();
        match checks.resolve(generation, false, true, Err(failure())) {
            CheckEffect::Recheck => rechecks += 1,
            _ => return rechecks,
        }
    }
}

#[test]
fn a_superseded_check_is_dropped_without_a_false_history_error() {
    let mut checks = SelectionChecks::default();
    let first = checks.begin();
    let second = checks.begin();
    assert_eq!(checks.resolve(first, false, true, Err(superseded())), CheckEffect::Stale);
    assert_eq!(checks.resolve(first, false, true, Ok(unreachable_sha())), CheckEffect::Stale);
    assert_eq!(checks.resolve(second, false, true, Ok(unreachable_sha())), CheckEffect::Clear);
}

#[test]
fn a_check_for_replaced_members_is_rechecked_not_discarded() {
    let mut checks = SelectionChecks::default();
    let generation = checks.begin();
    assert_eq!(
        checks.resolve(generation, false, false, Ok(unreachable_sha())),
        CheckEffect::Recheck
    );
}

#[test]
fn a_current_check_that_loses_its_snapshot_is_retried_then_reported() {
    let mut checks = SelectionChecks::default();
    let rechecks = recheck_count(&mut checks, superseded);
    assert!(rechecks > 0);
    assert_eq!(rechecks, SELECTION_RECHECK_LIMIT as usize);
    let generation = checks.begin();
    assert!(matches!(
        checks.resolve(generation, false, true, Err(superseded())),
        CheckEffect::Report(_)
    ));
}

#[test]
fn a_check_superseded_while_history_settles_is_deferred_never_reported() {
    let mut checks = SelectionChecks::default();
    for _ in 0..=SELECTION_RECHECK_LIMIT {
        let generation = checks.begin();
        assert_eq!(checks.resolve(generation, true, true, Err(superseded())), CheckEffect::Defer);
        assert!(checks.take_deferred());
    }
    let generation = checks.begin();
    assert_eq!(checks.resolve(generation, false, true, Ok(unreachable_sha())), CheckEffect::Clear);
}

#[test]
fn a_reachable_selection_is_kept_and_resets_the_retry_budget() {
    let mut checks = SelectionChecks::default();
    let lost = checks.begin();
    assert_eq!(checks.resolve(lost, false, true, Err(superseded())), CheckEffect::Recheck);
    let kept = checks.begin();
    assert_eq!(checks.resolve(kept, false, true, Ok(Vec::new())), CheckEffect::Keep);
    let rechecks = recheck_count(&mut checks, superseded);
    assert!(rechecks > 0);
    assert_eq!(rechecks, SELECTION_RECHECK_LIMIT as usize);
}

#[test]
fn a_clear_while_a_newer_load_is_in_flight_is_deferred_and_taken_once() {
    let mut checks = SelectionChecks::default();
    let generation = checks.begin();
    assert_eq!(checks.resolve(generation, true, true, Ok(unreachable_sha())), CheckEffect::Defer);
    assert!(checks.take_deferred());
    assert!(!checks.take_deferred());
}

#[test]
fn a_new_check_drops_the_deferred_clear() {
    let mut checks = SelectionChecks::default();
    let generation = checks.begin();
    checks.resolve(generation, true, true, Ok(unreachable_sha()));
    checks.begin();
    assert!(!checks.take_deferred());
}

#[test]
fn a_clear_is_not_deferred_once_the_newer_load_has_applied() {
    let mut gate = LoadGate::default();
    let mut checks = SelectionChecks::default();
    let first_load = gate.begin();
    let failed = |gate: &mut LoadGate, load| {
        let error = Error::Git { operation: "branches", detail: "boom".to_owned() };
        matches!(gate.resolve(load, Err(error)), LoadEffect::Failed(_))
    };
    assert!(failed(&mut gate, first_load));
    let generation = checks.begin();
    let newer_load = gate.begin();
    assert!(gate.in_flight());
    assert!(failed(&mut gate, newer_load));
    assert!(!gate.in_flight());
    assert_eq!(
        checks.resolve(generation, gate.in_flight(), true, Ok(unreachable_sha())),
        CheckEffect::Clear
    );
    assert!(!checks.take_deferred());
}

#[test]
fn a_superseded_load_never_settles_the_gate() {
    let mut gate = LoadGate::default();
    let first = gate.begin();
    let second = gate.begin();
    let error = || Error::Git { operation: "branches", detail: "boom".to_owned() };
    assert!(matches!(gate.resolve(first, Err(error())), LoadEffect::Stale));
    assert!(gate.in_flight());
    assert!(matches!(gate.resolve(second, Err(error())), LoadEffect::Failed(_)));
    assert!(!gate.in_flight());
}

#[test]
fn a_cancelled_check_resolves_as_stale_and_never_retries() {
    let mut checks = SelectionChecks::default();
    let in_flight = checks.begin();
    checks.resolve(in_flight, true, true, Ok(unreachable_sha()));
    checks.cancel();
    assert_eq!(checks.resolve(in_flight, false, true, Err(superseded())), CheckEffect::Stale);
    assert_eq!(checks.resolve(in_flight, false, true, Ok(unreachable_sha())), CheckEffect::Stale);
    assert!(!checks.take_deferred());
}

#[test]
fn a_busy_history_index_is_retried_then_reported() {
    let busy = || Error::HistoryIndexRetry { reason: HistoryIndexRetry::ReferencesChanged };
    let mut checks = SelectionChecks::default();
    let rechecks = recheck_count(&mut checks, busy);
    assert!(rechecks > 0);
    assert_eq!(rechecks, SELECTION_RECHECK_LIMIT as usize);
    let generation = checks.begin();
    assert!(matches!(checks.resolve(generation, false, true, Err(busy())), CheckEffect::Report(_)));
}

#[test]
fn every_begin_and_cancel_advances_the_started_count() {
    let mut checks = SelectionChecks::default();
    assert_eq!(checks.started(), 0);
    checks.begin();
    checks.begin();
    checks.cancel();
    assert_eq!(checks.started(), 3);
}
