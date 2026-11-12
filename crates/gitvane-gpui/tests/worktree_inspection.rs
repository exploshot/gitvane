use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::element_ids::{
    CENTRE_TAB_CHANGES_ID, CENTRE_TAB_COMMITS_ID, DIFF_HEADER_SELECTOR, DIFF_HUNK_SELECTOR,
    WORKING_LIST_SELECTOR, WORKING_TITLE_SELECTOR, commit_row_selector, uncommitted_row_selector,
    working_row_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, TestAppContext, VisualTestContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

mod click_support;
mod support;

const NULL_DEVICE: &str = "/dev/null";
const POLLS: usize = 400;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const TRACKED_FILES: [&str; 2] = ["alpha.txt", "beta.txt"];
const ADDED_FILE: &str = "gamma.txt";
const LINKED_DIRECTORY: &str = "linked";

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

fn head_selector(repository: &Path) -> String {
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repository)
        .output()
        .expect("git");
    commit_row_selector(String::from_utf8(output.stdout).expect("utf8").trim())
}

struct Fixture {
    root: tempfile::TempDir,
    main: PathBuf,
    linked: PathBuf,
    tokio: Runtime,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().expect("directory");
    let base = root.path().canonicalize().expect("canonical root");
    let main = base.join("repository");
    git(&base, &["init", "--quiet", "repository"]);
    for file in TRACKED_FILES {
        fs::write(main.join(file), "one\n").expect("tracked file");
    }
    git(&main, &["add", "."]);
    git(&main, &["commit", "--quiet", "-m", "tracked"]);
    let linked = base.join(LINKED_DIRECTORY);
    git(&main, &["worktree", "add", "--quiet", "-b", "linked", &linked.to_string_lossy()]);
    for file in TRACKED_FILES {
        fs::write(linked.join(file), "one\ntwo\n").expect("modified file");
    }
    Fixture { root, main, linked, tokio: Runtime::new().expect("tokio runtime") }
}

struct Mounted<'a> {
    cx: &'a mut VisualTestContext,
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        support::redraw(self.cx);
    }

    fn present(&mut self, selector: &str) -> bool {
        support::bounds(self.cx, selector.to_owned()).is_some()
    }

    fn wait_for(&mut self, selector: &str) {
        for _ in 0..POLLS {
            self.redraw();
            if self.present(selector) {
                return;
            }
            sleep(POLL_INTERVAL);
        }
        panic!("{selector} never appeared");
    }

    fn click(&mut self, selector: &str) {
        click_support::click(self.cx, selector.to_owned());
        self.redraw();
    }

    fn file_rows(&mut self) -> usize {
        (0..TRACKED_FILES.len() + 2)
            .filter(|index| self.present(&working_row_selector(*index)))
            .count()
    }
}

fn mount<'a>(cx: &'a mut TestAppContext, fixture: &Fixture) -> Mounted<'a> {
    let data = fixture.root.path().join("state");
    let database = Arc::new(store::open_app_sql_store(&data).expect("store"));
    let session = Arc::new(
        fixture
            .tokio
            .block_on(async {
                DashboardSession::open(
                    database,
                    RecentRepositoryProfile::Development,
                    Arc::new(UnsupportedRemoteReopener),
                )
            })
            .expect("session"),
    );
    let canonical =
        fixture.tokio.block_on(session.open_repository(fixture.main.clone())).expect("canonical");
    let runtime = RepositoryRuntime::new(fixture.tokio.handle().clone(), Arc::clone(&session));
    let dashboard_runtime = DashboardRuntime::from_session(fixture.tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let (_, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    Mounted { cx: window_cx }
}

fn linked_row(fixture: &Fixture) -> String {
    uncommitted_row_selector(&fixture.linked.to_string_lossy())
}

#[test]
fn selecting_a_linked_worktree_wip_row_lists_its_two_files_and_their_diff() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&linked_row(&fixture));
    assert!(!mounted.present(WORKING_LIST_SELECTOR));
    mounted.click(&linked_row(&fixture));
    mounted.wait_for(&working_row_selector(1));
    assert!(mounted.present(WORKING_TITLE_SELECTOR));
    assert_eq!(mounted.file_rows(), TRACKED_FILES.len());
    mounted.click(&working_row_selector(0));
    mounted.wait_for(DIFF_HEADER_SELECTOR);
    mounted.wait_for(DIFF_HUNK_SELECTOR);
}

#[test]
fn a_file_written_in_the_inspected_worktree_joins_the_list_after_the_watch_tick() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&linked_row(&fixture));
    mounted.click(&linked_row(&fixture));
    mounted.wait_for(&working_row_selector(1));
    assert_eq!(mounted.file_rows(), TRACKED_FILES.len());
    fs::write(fixture.linked.join(ADDED_FILE), "new\n").expect("added file");
    mounted.wait_for(&working_row_selector(TRACKED_FILES.len()));
    assert_eq!(mounted.file_rows(), TRACKED_FILES.len() + 1);
}

fn main_row(fixture: &Fixture) -> String {
    uncommitted_row_selector(&fixture.main.to_string_lossy())
}

#[test]
fn switching_to_the_clean_active_checkout_clears_the_inspected_diff() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&linked_row(&fixture));
    mounted.click(&linked_row(&fixture));
    mounted.wait_for(&working_row_selector(1));
    mounted.click(&working_row_selector(0));
    mounted.wait_for(DIFF_HEADER_SELECTOR);
    mounted.wait_for(DIFF_HUNK_SELECTOR);
    mounted.click(CENTRE_TAB_COMMITS_ID);
    mounted.wait_for(&head_selector(&fixture.main));
    mounted.click(&head_selector(&fixture.main));
    mounted.click(CENTRE_TAB_CHANGES_ID);
    assert!(!mounted.present(DIFF_HEADER_SELECTOR));
    assert!(!mounted.present(DIFF_HUNK_SELECTOR));
    assert_eq!(mounted.file_rows(), 0);
}

#[test]
fn switching_from_the_active_checkout_diff_to_a_linked_worktree_shows_only_its_state() {
    let fixture = fixture();
    fs::write(fixture.main.join(TRACKED_FILES[0]), "one\nmain\n").expect("dirty main");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&main_row(&fixture));
    mounted.wait_for(&linked_row(&fixture));
    mounted.click(&main_row(&fixture));
    mounted.wait_for(&working_row_selector(0));
    mounted.click(&working_row_selector(0));
    mounted.wait_for(DIFF_HEADER_SELECTOR);
    mounted.wait_for(DIFF_HUNK_SELECTOR);
    mounted.click(CENTRE_TAB_COMMITS_ID);
    mounted.wait_for(&linked_row(&fixture));
    mounted.click(&linked_row(&fixture));
    mounted.wait_for(&working_row_selector(1));
    assert_eq!(mounted.file_rows(), TRACKED_FILES.len());
    assert!(!mounted.present(DIFF_HEADER_SELECTOR));
    assert!(!mounted.present(DIFF_HUNK_SELECTOR));
}
