use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{GRAPH_EMPTY_SELECTOR, GRAPH_LIST_SELECTOR};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::jobs::JobOutcome;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, TestAppContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

mod support;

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
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session));
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let mut cx = TestAppContext::single();
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let shell_messages = messages.clone();
    let (_shell, window) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, shell_messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window, |dashboard, cx| dashboard.open_path(canonical, cx));
    let jobs = dashboard.read_with(&*window, |dashboard, _| dashboard.jobs().clone());
    let mut loading_rows = 0;
    let mut frames = 0;
    let mut completed = 0;
    for _ in 0..READY_POLLS {
        support::redraw(window);
        frames += 1;
        if support::bounds(window, GRAPH_EMPTY_SELECTOR.to_owned()).is_some() {
            loading_rows += 1;
        }
        let history = jobs.read_with(&*window, |jobs, _| {
            let running = jobs
                .running()
                .chain(jobs.queued())
                .any(|job| job.label.as_ref() == copy::JOB_LOADING_HISTORY);
            let finished = jobs
                .finished()
                .iter()
                .filter(|job| {
                    job.label.as_ref() == copy::JOB_LOADING_HISTORY
                        && job.outcome == JobOutcome::Finished
                })
                .count();
            (running, finished)
        });
        completed = history.1;
        if !history.0
            && completed > 0
            && support::bounds(window, GRAPH_LIST_SELECTOR.to_owned()).is_some()
        {
            break;
        }
        sleep(READY_POLL_INTERVAL);
    }
    assert!(frames > 0);
    assert!(completed > 0, "no history job completed");
    assert_eq!(loading_rows, 0, "the graph rendered a loading row");
    assert!(support::bounds(window, GRAPH_LIST_SELECTOR.to_owned()).is_some());
    let failures = messages.read_with(&*window, |messages, _| messages.entries().len());
    assert_eq!(failures, 0);
}

#[test]
fn an_oversized_patch_file_is_refused_before_it_is_read() {
    let tokio = Runtime::new().expect("tokio runtime");
    let data = tempfile::tempdir().expect("data");
    let session = open_session(&tokio, data.path());
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), session);
    let files = tempfile::tempdir().expect("files");
    let oversized = files.path().join("oversized.patch");
    std::fs::File::create(&oversized)
        .and_then(|file| file.set_len(git_engine::MAX_PATCH_BYTES as u64 + 1))
        .expect("sparse patch file");
    let refused = tokio.block_on(runtime.read_patch_file(oversized)).expect_err("refused");
    assert!(refused.to_string().contains("size limit"), "{refused}");
    let directory = tokio.block_on(runtime.read_patch_file(files.path().to_owned()));
    assert!(directory.expect_err("refused").to_string().contains("not a regular file"));
    let accepted = files.path().join("small.patch");
    std::fs::write(&accepted, "diff").expect("small patch");
    assert_eq!(tokio.block_on(runtime.read_patch_file(accepted)).expect("read"), "diff");
}
