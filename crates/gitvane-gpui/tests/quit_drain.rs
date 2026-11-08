use std::future::pending;
use std::time::Duration;

use gitvane_gpui::copy;
use gitvane_gpui::quit::{QUIT_DRAIN_BUDGET, QuitGate, bounded};
use shared_errors::Error;

const SHORT_BUDGET: Duration = Duration::from_millis(20);
const GENEROUS_BUDGET: Duration = Duration::from_secs(5);

fn block_on<T>(work: impl std::future::Future<Output = T>) -> T {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build();
    assert!(runtime.is_ok(), "runtime should build");
    runtime.expect("built above").block_on(work)
}

#[test]
fn work_that_finishes_inside_the_budget_passes_through() {
    let outcome = block_on(bounded(GENEROUS_BUDGET, async { Ok(7) }));
    assert_eq!(outcome.expect("finished work"), 7);
}

#[test]
fn work_that_outlives_the_budget_is_a_timeout_error() {
    let outcome = block_on(bounded(SHORT_BUDGET, pending::<shared_errors::Result<()>>()));
    match outcome {
        Err(Error::Ipc { detail }) => assert_eq!(detail, copy::QUIT_DRAIN_TIMED_OUT),
        other => panic!("expected timeout, got {other:?}"),
    }
}

#[test]
fn work_failure_is_preserved_not_replaced_by_the_timeout() {
    let failure = Error::Validation { reason: "drain refused".to_owned() };
    let outcome = block_on(bounded(GENEROUS_BUDGET, async { Err::<(), _>(failure) }));
    match outcome {
        Err(Error::Validation { reason }) => assert_eq!(reason, "drain refused"),
        other => panic!("expected the original failure, got {other:?}"),
    }
}

#[test]
fn the_drain_budget_is_bounded() {
    assert!(QUIT_DRAIN_BUDGET > Duration::ZERO);
    assert!(QUIT_DRAIN_BUDGET <= Duration::from_secs(30));
}

#[test]
fn gate_admits_one_drain_until_it_ends() {
    let gate = QuitGate::default();
    let attempts = [gate.begin(), gate.begin()];
    assert_eq!(attempts, [true, false]);
    gate.end();
    assert!(gate.begin());
}
