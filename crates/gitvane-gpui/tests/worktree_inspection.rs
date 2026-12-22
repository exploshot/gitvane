use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::element_ids::{
    DIFF_HEADER_SELECTOR, DIFF_HUNK_SELECTOR, WORKING_LIST_SELECTOR, WORKING_TITLE_SELECTOR,
    commit_row_selector, uncommitted_row_selector, working_row_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::shortcuts::StageSelected;
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;

use crate::click_support;
use crate::git_fixture;
use crate::support;
use git_fixture::git;

const POLLS: usize = 400;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const TRACKED_FILES: [&str; 2] = ["alpha.txt", "beta.txt"];
const ADDED_FILE: &str = "gamma.txt";
const LINKED_DIRECTORY: &str = "linked";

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
    let session = crate::support::open_session(&fixture.tokio, database);
    let canonical =
        fixture.tokio.block_on(session.open_repository(fixture.main.clone())).expect("canonical");
    let runtime = RepositoryRuntime::new(fixture.tokio.handle().clone(), Arc::clone(&session));
    let dashboard_runtime = DashboardRuntime::from_session(fixture.tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    cx.update(gpui_component::init);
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

fn checkout_head_row(fixture: &Fixture) -> String {
    commit_row_selector(&git(&fixture.main, &["rev-parse", "HEAD"]))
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
    assert!(!mounted.present(&main_row(&fixture)));
    mounted.wait_for(&checkout_head_row(&fixture));
    mounted.click(&checkout_head_row(&fixture));
    assert!(!mounted.present(WORKING_LIST_SELECTOR));
    assert!(!mounted.present(WORKING_TITLE_SELECTOR));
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
    mounted.wait_for(&linked_row(&fixture));
    mounted.click(&linked_row(&fixture));
    mounted.wait_for(&working_row_selector(1));
    assert_eq!(mounted.file_rows(), TRACKED_FILES.len());
    assert!(!mounted.present(DIFF_HEADER_SELECTOR));
    assert!(!mounted.present(DIFF_HUNK_SELECTOR));
}

#[test]
fn the_down_arrow_moves_the_selection_that_staging_acts_on() {
    let fixture = fixture();
    for file in TRACKED_FILES {
        fs::write(fixture.main.join(file), "one\nmain\n").expect("dirty main");
    }
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&main_row(&fixture));
    mounted.click(&main_row(&fixture));
    mounted.wait_for(&working_row_selector(1));
    mounted.click(&working_row_selector(0));
    mounted.wait_for(DIFF_HUNK_SELECTOR);
    mounted.cx.simulate_keystrokes("down");
    mounted.redraw();
    mounted.cx.dispatch_action(StageSelected);
    let staged = || git(&fixture.main, &["diff", "--cached", "--name-only"]);
    for _ in 0..POLLS {
        mounted.redraw();
        if !staged().is_empty() {
            break;
        }
        sleep(POLL_INTERVAL);
    }
    assert_eq!(staged(), TRACKED_FILES[1]);
}
