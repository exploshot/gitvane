use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::element_ids::{
    SWITCH_DIALOG_SELECTOR, SWITCH_DIALOG_STASH_SWITCH_ID, SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;

use crate::click_support;
use crate::git_fixture::git;
use crate::support;

const POLLS: usize = 400;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const FEATURE_ITEM_SELECTOR: &str = "branch-switcher-item-1";
const SHARED_FILE: &str = "shared.txt";
const NEW_FILE: &str = "new.txt";

struct Fixture {
    root: tempfile::TempDir,
    repository: PathBuf,
    tokio: Runtime,
}

fn init(name: &str) -> Fixture {
    let root = tempfile::tempdir().expect("directory");
    let base = root.path().canonicalize().expect("canonical root");
    git(&base, &["init", "--quiet", "--initial-branch", "main", name]);
    let repository = base.join(name);
    git(&repository, &["config", "user.name", "Ada"]);
    git(&repository, &["config", "user.email", "ada@example.com"]);
    Fixture { root, repository, tokio: Runtime::new().expect("tokio runtime") }
}

fn write_and_commit(repository: &Path, file: &str, body: &str, message: &str) {
    fs::write(repository.join(file), body).expect("file");
    git(repository, &["add", "."]);
    git(repository, &["commit", "--quiet", "-m", message]);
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

    fn wait_until_gone(&mut self, selector: &str) {
        for _ in 0..POLLS {
            self.redraw();
            if !self.present(selector) {
                return;
            }
            sleep(POLL_INTERVAL);
        }
        panic!("{selector} never disappeared");
    }

    fn click(&mut self, selector: &str) {
        click_support::click(self.cx, selector.to_owned());
        self.redraw();
    }

    fn switch_to_feature(&mut self) {
        self.click(gitvane_gpui::element_ids::BRANCH_SWITCHER_ID);
        self.wait_for(FEATURE_ITEM_SELECTOR);
        self.click(FEATURE_ITEM_SELECTOR);
    }
}

fn mount<'a>(cx: &'a mut TestAppContext, fixture: &Fixture) -> Mounted<'a> {
    let data = fixture.root.path().join("state");
    let database = Arc::new(store::open_app_sql_store(&data).expect("store"));
    let session = crate::support::open_session(&fixture.tokio, database);
    let canonical =
        fixture.tokio.block_on(session.open_repository(fixture.repository.clone())).expect("ok");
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
    let mut mounted = Mounted { cx: window_cx };
    mounted.wait_for(gitvane_gpui::element_ids::BRANCH_SWITCHER_ID);
    mounted
}

fn current_branch(repository: &Path) -> String {
    git(repository, &["symbolic-ref", "--short", "HEAD"])
}

#[test]
fn a_blocked_switch_opens_the_dialog_and_stash_and_switch_switches() {
    let fixture = init("repository");
    write_and_commit(&fixture.repository, SHARED_FILE, "base\n", "base");
    git(&fixture.repository, &["checkout", "--quiet", "-b", "feature"]);
    write_and_commit(&fixture.repository, SHARED_FILE, "feature\n", "feature change");
    git(&fixture.repository, &["checkout", "--quiet", "main"]);
    fs::write(fixture.repository.join(SHARED_FILE), "local\n").expect("local edit");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.switch_to_feature();
    mounted.wait_for(SWITCH_DIALOG_SELECTOR);
    mounted.click(SWITCH_DIALOG_STASH_SWITCH_ID);
    mounted.wait_until_gone(SWITCH_DIALOG_SELECTOR);
    assert_eq!(current_branch(&fixture.repository), "feature");
    assert_eq!(
        fs::read_to_string(fixture.repository.join(SHARED_FILE)).expect("file"),
        "feature\n"
    );
    assert!(!git(&fixture.repository, &["stash", "list"]).is_empty());
}

#[test]
fn untracked_files_need_the_checkbox_before_stash_choices_work() {
    let fixture = init("repository");
    write_and_commit(&fixture.repository, "base.txt", "base\n", "base");
    git(&fixture.repository, &["checkout", "--quiet", "-b", "feature"]);
    write_and_commit(&fixture.repository, NEW_FILE, "feature\n", "add new file");
    git(&fixture.repository, &["checkout", "--quiet", "main"]);
    fs::write(fixture.repository.join(NEW_FILE), "untracked\n").expect("untracked file");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.switch_to_feature();
    mounted.wait_for(SWITCH_DIALOG_SELECTOR);
    mounted.click(SWITCH_DIALOG_STASH_SWITCH_ID);
    mounted.redraw();
    assert!(mounted.present(SWITCH_DIALOG_SELECTOR));
    assert_eq!(current_branch(&fixture.repository), "main");
    mounted.click(SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID);
    mounted.click(SWITCH_DIALOG_STASH_SWITCH_ID);
    mounted.wait_until_gone(SWITCH_DIALOG_SELECTOR);
    assert_eq!(current_branch(&fixture.repository), "feature");
}
