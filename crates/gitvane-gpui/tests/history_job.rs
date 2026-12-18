use std::cell::Cell;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{GRAPH_EMPTY_SELECTOR, GRAPH_LIST_SELECTOR};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::jobs::{BackgroundJobs, JobOutcome};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, TestAppContext};
use providers::transport::SpendCaller;
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

use crate::support;

const NULL_DEVICE: &str = "/dev/null";
const READY_POLLS: usize = 1200;
const READY_POLL_INTERVAL: Duration = Duration::from_millis(25);
const COMMITS: usize = 5;

fn git(directory: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_CONFIG_SYSTEM", NULL_DEVICE)
        .current_dir(directory)
        .output()
        .expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn history_state(jobs: &BackgroundJobs) -> (bool, usize) {
    let running = jobs
        .running()
        .chain(jobs.queued())
        .any(|job| job.label.as_ref() == copy::JOB_LOADING_HISTORY);
    let finished = jobs
        .finished()
        .iter()
        .filter(|job| {
            job.label.as_ref() == copy::JOB_LOADING_HISTORY && job.outcome == JobOutcome::Finished
        })
        .count();
    (running, finished)
}

fn open_session(tokio: &Runtime, data: &Path) -> Arc<DashboardSession> {
    let database = Arc::new(store::open_app_sql_store(data).expect("app store"));
    let session = tokio
        .block_on(async {
            DashboardSession::open(
                database,
                RecentRepositoryProfile::Development,
                Arc::new(UnsupportedRemoteReopener),
            )
        })
        .expect("dashboard session");
    Arc::new(session)
}

#[test]
fn a_history_load_registers_and_completes_one_background_job_and_the_graph_shows_no_loading_row() {
    let root = tempfile::tempdir().expect("directory");
    let repository = root.path().join("repository");
    git(root.path(), &["init", "--quiet", "--initial-branch=main", "repository"]);
    for index in 0..COMMITS {
        git(&repository, &["commit", "--quiet", "--allow-empty", "-m", &format!("commit {index}")]);
    }
    let tokio = Runtime::new().expect("tokio runtime");
    let data = tempfile::tempdir().expect("data");
    let session = open_session(&tokio, data.path());
    let canonical =
        tokio.block_on(session.open_repository(repository.to_path_buf())).expect("canonical");
    let environment = Arc::new(
        ProviderEnvironment::from_store(session.store(), SpendCaller::ManualRefresh)
            .expect("provider environment"),
    );
    let cache = Arc::new(store::open_gui_cache_store(data.path()).expect("cache store"));
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session))
        .with_providers(environment, cache, data.path().to_path_buf());
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let mut cx = TestAppContext::single();
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let shell_messages = messages.clone();
    cx.update(gpui_component::init);
    let (_shell, window) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, shell_messages, cx).with_repository(runtime, cx)
    });
    let jobs = dashboard.read_with(&*window, |dashboard, _| dashboard.jobs().clone());
    let seen = Rc::new(Cell::new((false, 0usize)));
    let observed = Rc::clone(&seen);
    window.update(|_, app| {
        app.observe(&jobs, move |jobs, app| {
            let (running, finished) = history_state(jobs.read(app));
            let (was_running, was_finished) = observed.get();
            observed.set((was_running || running, was_finished.max(finished)));
        })
        .detach();
    });
    dashboard.update(window, |dashboard, cx| dashboard.open_path(canonical, cx));
    let mut loading_rows = 0;
    let mut frames = 0;
    let mut completed = 0;
    let mut registered = false;
    let mut running = true;
    for _ in 0..READY_POLLS {
        support::redraw(window);
        frames += 1;
        if support::bounds(window, GRAPH_EMPTY_SELECTOR.to_owned()).is_some() {
            loading_rows += 1;
        }
        let (now_running, now_finished) = jobs.read_with(&*window, |jobs, _| history_state(jobs));
        let (seen_running, seen_finished) = seen.get();
        let history = (now_running, now_finished.max(seen_finished));
        registered |= seen_running;
        running = history.0;
        registered |= running;
        completed = completed.max(history.1);
        if !running
            && (registered || completed > 0)
            && support::bounds(window, GRAPH_LIST_SELECTOR.to_owned()).is_some()
        {
            break;
        }
        sleep(READY_POLL_INTERVAL);
    }
    assert!(frames > 0);
    assert!(registered || completed > 0, "no history job registered");
    assert!(!running, "the history job never settled");
    assert_eq!(loading_rows, 0, "the graph rendered a loading row");
    assert!(support::bounds(window, GRAPH_LIST_SELECTOR.to_owned()).is_some());
    let failures = messages.read_with(&*window, |messages, _| messages.entries().len());
    assert_eq!(failures, 0);
}
