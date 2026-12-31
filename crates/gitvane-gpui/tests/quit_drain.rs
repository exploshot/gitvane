use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use gitvane_gpui::copy;
use gitvane_gpui::jobs::{BackgroundJobs, JobOutcome};
use gitvane_gpui::messages::{MessageCentre, MessageSeverity};
use gitvane_gpui::model::QuitAgreement;
use gitvane_gpui::quit::{
    CacheSettler, QUIT_DRAIN_OPERATION, QuitApplication, QuitGate, QuitStep, drain, install,
    route_window_close_through_drain,
};
use gitvane_gpui::remote::RemoteRuntime;
use gitvane_gpui::runtime::{DashboardRuntime, RuntimeFuture};
use gpui::{App, AppContext, Entity, TestAppContext, VisualTestContext};
use shared_errors::Error;
use tokio::runtime::Runtime;
use workspace_runtime::jobs::{GitOperationKind, named_job};

use crate::support;

const DEADLINE: Duration = Duration::from_secs(20);
const STILL_RUNNING: Duration = Duration::from_millis(500);

#[test]
fn gate_admits_one_drain_until_it_settles() {
    let gate = QuitGate::default();
    assert_eq!([gate.request(), gate.request()], [QuitStep::Drain, QuitStep::Wait]);
    assert!(!gate.drained());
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
    let (active, listed) = installed
        .jobs
        .read_with(&installed.cx, |jobs, _| (jobs.active_count(), jobs.finished().len()));
    assert_eq!((active, listed), (0, 0));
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
    let finished = installed.jobs.read_with(&*window, |jobs, _| jobs.finished().to_vec());
    assert_eq!(finished.iter().map(|job| job.outcome).collect::<Vec<_>>(), [JobOutcome::Failed]);
    let entries = installed.messages.read_with(&*window, |m, _| m.entries().to_vec());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].severity, MessageSeverity::Error);
    assert_eq!(entries[0].summary.as_ref(), copy::QUIT_DRAIN_FAILED.as_str());
    let detail = entries[0].detail.as_ref().map(|detail| detail.to_string());
    assert_eq!(detail, Some(timed_out().unwrap_err().to_string()));
    let force = entries[0].action.clone().expect("force quit action on the stored entry");
    assert_eq!(force.label(), copy::FORCE_QUIT.as_str());
    assert!(!installed.gate.settled());
    request_quit(window);
    assert_eq!((installed.drains.get(), installed.quits.get()), (2, 0));
    window.update(|window, cx| force.run(window, cx));
    assert_eq!((installed.drains.get(), installed.quits.get()), (2, 1));
    assert!(installed.gate.settled());
}

#[test]
fn a_quit_waits_for_the_running_checkout_to_finish() {
    let tokio = Runtime::new().expect("runtime");
    let data = tempfile::tempdir().expect("data");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("store"));
    let remote = RemoteRuntime::build(tokio.handle().clone(), Arc::clone(&store));
    let remote = Arc::new(remote.expect("remote"));
    let session = support::open_session(&tokio, store);
    let cache = Arc::new(store::open_gui_cache_store(data.path()).expect("cache"));
    let scheduler = session.scheduler();
    let (entered, running) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let checkout = tokio.spawn({
        let scheduler = scheduler.clone();
        let job = named_job("quit-checkout").expect("job");
        async move {
            let repository = Some(PathBuf::from("repository"));
            let work =
                scheduler.run(GitOperationKind::Mutation, repository, Some(job), move |_| {
                    entered.send(()).expect("entered");
                    released.recv_timeout(DEADLINE).expect("released");
                    Ok(())
                });
            work.await
        }
    });
    running.recv_timeout(DEADLINE).expect("checkout runs");

    let runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let settler = CacheSettler::new(data.path().to_path_buf(), cache);
    let mut quitting = drain(&remote, &runtime, scheduler.clone(), settler, DEADLINE, Vec::new());
    let early = tokio.block_on(async { tokio::time::timeout(STILL_RUNNING, &mut quitting).await });
    assert!(early.is_err(), "the quit cut a running checkout");
    let read = named_job("read-while-quitting").expect("job");
    tokio
        .block_on(scheduler.run(GitOperationKind::Read, None, Some(read), |_| Ok(())))
        .expect("a user who stays can go on");

    release.send(()).expect("release");
    tokio.block_on(quitting).expect("drained");
    tokio.block_on(checkout).expect("joined").expect("the checkout completed");
}

#[test]
fn an_agreement_to_quit_is_gone_once_the_quit_did_not_happen() {
    let mut agreement = QuitAgreement::default();
    assert!(agreement.asks());
    agreement.give();
    assert!(!agreement.asks() && !agreement.ending());
    agreement.withdraw();
    assert!(agreement.asks());
    agreement.end();
    assert!(agreement.ending() && !agreement.asks());
}
