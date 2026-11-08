use std::cell::Cell;
use std::future::pending;
use std::rc::Rc;
use std::time::Duration;

use gitvane_gpui::copy;
use gitvane_gpui::jobs::{BackgroundJobs, JobOutcome};
use gitvane_gpui::messages::{MessageCentre, MessageSeverity};
use gitvane_gpui::quit::{
    QUIT_DRAIN_OPERATION, QuitApplication, QuitGate, QuitStep, bounded, install,
    route_window_close_through_drain,
};
use gitvane_gpui::runtime::RuntimeFuture;
use gpui::{App, AppContext, Entity, TestAppContext, VisualTestContext};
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
        Err(Error::OperationTimedOut { operation, budget }) => {
            assert_eq!((operation, budget), (QUIT_DRAIN_OPERATION, SHORT_BUDGET));
        }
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
fn gate_admits_one_drain_until_it_settles() {
    let gate = QuitGate::default();
    assert_eq!([gate.request(), gate.request()], [QuitStep::Drain, QuitStep::Wait]);
    assert!(!gate.drained());
}

#[test]
fn request_after_a_failed_drain_forces_the_quit() {
    let gate = QuitGate::default();
    assert_eq!(gate.request(), QuitStep::Drain);
    gate.settle(false);
    assert!(!gate.drained());
    assert_eq!([gate.request(), gate.request()], [QuitStep::Force, QuitStep::Force]);
}

#[test]
fn a_completed_drain_marks_the_fallback_unnecessary_and_never_drains_again() {
    let gate = QuitGate::default();
    assert!(!gate.drained());
    assert_eq!(gate.request(), QuitStep::Drain);
    gate.settle(true);
    assert!(gate.drained());
    assert_eq!([gate.request(), gate.request()], [QuitStep::Wait, QuitStep::Wait]);
    assert!(gate.drained());
}

struct Installed {
    cx: TestAppContext,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    gate: Rc<QuitGate>,
    drains: Rc<Cell<usize>>,
    quits: Rc<Cell<usize>>,
}

fn install_with(
    keystroke: &str,
    outcome: impl Fn() -> shared_errors::Result<()> + 'static,
) -> (Installed, shared_errors::Result<()>) {
    let mut cx = TestAppContext::single();
    let jobs = cx.new(|_| BackgroundJobs::new());
    let messages = cx.new(|_| MessageCentre::new());
    let gate = Rc::new(QuitGate::default());
    let (drains, quits) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (counted_drains, counted_quits) = (Rc::clone(&drains), Rc::clone(&quits));
    let drain = move || -> RuntimeFuture<()> {
        counted_drains.set(counted_drains.get() + 1);
        let result = outcome();
        Box::pin(async move { result })
    };
    let terminate = move |_: &App| counted_quits.set(counted_quits.get() + 1);
    let installed = cx.update(|cx| {
        install(keystroke, drain, terminate, jobs.clone(), messages.clone(), Rc::clone(&gate), cx)
    });
    (Installed { cx, jobs, messages, gate, drains, quits }, installed)
}

fn request_quit(window: &mut VisualTestContext) {
    window.dispatch_action(QuitApplication);
    window.run_until_parked();
}

#[test]
fn a_drained_quit_runs_one_tracked_job_terminates_once_and_ignores_repeats() {
    let (mut installed, result) = install_with("cmd-q", || Ok(()));
    assert!(result.is_ok());
    let window = installed.cx.add_empty_window();
    window.update(|window, cx| route_window_close_through_drain(window, cx));
    request_quit(window);
    request_quit(window);
    assert!(!window.simulate_close());
    window.run_until_parked();
    assert_eq!((installed.drains.get(), installed.quits.get()), (1, 1));
    assert!(installed.gate.drained());
    let finished = installed.jobs.read_with(&installed.cx, |jobs, _| jobs.finished().to_vec());
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].label.as_ref(), copy::JOB_QUIT_DRAIN);
    assert_eq!(finished[0].outcome, JobOutcome::Finished);
    let raised =
        installed.messages.read_with(&installed.cx, |messages, _| messages.entries().len());
    assert_eq!(raised, 0);
}

#[test]
fn a_failed_drain_keeps_a_force_quit_on_the_stored_message_until_used() {
    let timed_out = || {
        Err(Error::OperationTimedOut { operation: QUIT_DRAIN_OPERATION, budget: Duration::ZERO })
    };
    let (mut installed, result) = install_with("cmd-q", timed_out);
    assert!(result.is_ok());
    let window = installed.cx.add_empty_window();
    request_quit(window);
    assert_eq!((installed.drains.get(), installed.quits.get()), (1, 0));
    assert!(!installed.gate.drained());
    let finished = installed.jobs.read_with(&installed.cx, |jobs, _| jobs.finished().to_vec());
    assert_eq!(finished.iter().map(|job| job.outcome).collect::<Vec<_>>(), [JobOutcome::Failed]);
    let entries = installed.messages.read_with(&installed.cx, |m, _| m.entries().to_vec());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].severity, MessageSeverity::Error);
    assert_eq!(entries[0].summary.as_ref(), copy::QUIT_DRAIN_FAILED);
    let detail = entries[0].detail.as_ref().map(|detail| detail.to_string());
    assert_eq!(detail, Some(timed_out().unwrap_err().to_string()));
    let force = entries[0].action.clone().expect("force quit action on the stored entry");
    assert_eq!(force.label(), copy::FORCE_QUIT);
    window.update(|window, cx| force.run(window, cx));
    assert_eq!(installed.quits.get(), 1);
    request_quit(window);
    assert_eq!((installed.drains.get(), installed.quits.get()), (1, 2));
}

#[test]
fn a_rejected_binding_fails_install_without_draining_anything() {
    let (mut installed, result) = install_with("ctrl", || Ok(()));
    assert!(matches!(result, Err(Error::Validation { .. })));
    let window = installed.cx.add_empty_window();
    assert!(!window.simulate_close());
    assert_eq!((installed.drains.get(), installed.quits.get()), (0, 0));
    assert!(!installed.gate.drained());
}
