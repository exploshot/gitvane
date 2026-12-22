use gitvane_gpui::model::{
    CheckEffect, LoadEffect, LoadGate, SELECTION_RECHECK_LIMIT, SelectionChecks,
};
use shared_errors::Error;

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
fn a_clear_while_a_newer_load_is_in_flight_is_deferred_and_taken_once() {
    let mut checks = SelectionChecks::default();
    let generation = checks.begin();
    assert_eq!(checks.resolve(generation, true, true, Ok(unreachable_sha())), CheckEffect::Defer);
    assert!(checks.take_deferred());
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
