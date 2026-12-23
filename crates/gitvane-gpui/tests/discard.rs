use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    CONTEXT_CONFIRM_ID, CONTEXT_MENU_SELECTOR, CONTEXT_SLUG_RESTORE_FILE, DIFF_HUNK_SELECTOR,
    DISCARD_ACTION_DELETE, DISCARD_ACTION_RESTORE, DISCARD_SAVE_REQUIRED_CONFIRM_ID,
    DISCARD_SAVE_REQUIRED_CONFIRM_SELECTOR, DISCARDS_DELETE_CONFIRM_ID,
    DISCARDS_DELETE_CONFIRM_SELECTOR, DISCARDS_LIST_ID, DISCARDS_MODAL_SELECTOR,
    WORKING_DISCARDS_OPEN_ID, context_item_id, discards_action_id, discards_row_id,
    hunk_discard_id, working_row_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;

use crate::repository_mount::{commit_files, init_repository};
use crate::support;
use crate::wait_support::block_until;

const TRACKED_FILE: &str = "alpha.txt";
const BASELINE: &str = "one\n";
const OVERSIZED_BYTES: usize = (50 * 1024 * 1024) + 1;

struct Fixture {
    root: tempfile::TempDir,
    repository: PathBuf,
    tokio: Runtime,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().expect("directory");
    let base = root.path().canonicalize().expect("canonical root");
    let repository = init_repository(&base);
    commit_files(&repository, &[(TRACKED_FILE.to_owned(), BASELINE.to_owned())], "tracked");
    Fixture { root, repository, tokio: Runtime::new().expect("tokio runtime") }
}

struct Mounted<'a> {
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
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
        let background = self.cx.executor();
        let foreground = self.cx.foreground_executor().clone();
        block_until(&background, &foreground, "the element to appear", || {
            support::draw(self.cx);
            self.present(selector)
        });
    }

    fn click(&mut self, selector: &str) {
        crate::click_support::click(self.cx, selector.to_owned());
        self.redraw();
    }

    fn right_click(&mut self, selector: &str) {
        let found = support::bounds(self.cx, selector.to_owned());
        assert!(found.is_some(), "no element for {selector}");
        if let Some(found) = found {
            self.cx.simulate_mouse_down(found.center(), MouseButton::Right, Modifiers::none());
        }
        self.redraw();
    }

    fn jobs_idle(&mut self) {
        let background = self.cx.executor();
        let foreground = self.cx.foreground_executor().clone();
        block_until(&background, &foreground, "jobs to settle", || {
            support::draw(self.cx);
            self.jobs.read_with(&*self.cx, |jobs, _| jobs.active_count() == 0)
        });
    }

    fn wait_for_discard(&mut self, repository: &Path) -> String {
        let background = self.cx.executor();
        let foreground = self.cx.foreground_executor().clone();
        let mut found = None;
        block_until(&background, &foreground, "a discard entry", || {
            support::draw(self.cx);
            found = discard_entries(repository).into_iter().next();
            found.is_some()
        });
        found.expect("no discard entry ever appeared").id
    }
}

fn mount<'a>(cx: &'a mut TestAppContext, fixture: &Fixture) -> Mounted<'a> {
    let data = fixture.root.path().join("state");
    let database = Arc::new(store::open_app_sql_store(&data).expect("store"));
    let session = crate::support::open_session(&fixture.tokio, database);
    let canonical = fixture
        .tokio
        .block_on(session.open_repository(fixture.repository.clone()))
        .expect("canonical");
    let runtime = RepositoryRuntime::new(fixture.tokio.handle().clone(), Arc::clone(&session));
    let dashboard_runtime = DashboardRuntime::from_session(fixture.tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    cx.update(gpui_component::init);
    let shell_messages = messages.clone();
    let (_shell, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, shell_messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    let jobs = dashboard.read_with(&*window_cx, |dashboard, _| dashboard.jobs().clone());
    Mounted { jobs, messages, cx: window_cx }
}

fn discard_entries(repository: &Path) -> Vec<shared_types::DiscardSummary> {
    let path = repository.to_string_lossy().into_owned();
    git_engine::list_discards(&path).expect("list discards").entries
}

#[test]
fn restoring_a_discarded_hunk_from_the_message_centre_brings_the_file_back() {
    let fixture = fixture();
    fs::write(fixture.repository.join(TRACKED_FILE), "one\ntwo\n").expect("modified file");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&working_row_selector(0));
    mounted.click(&working_row_selector(0));
    mounted.wait_for(DIFF_HUNK_SELECTOR);
    mounted.click(&hunk_discard_id(0, 0).to_string());
    mounted.wait_for(gitvane_gpui::element_ids::DISCARD_CONFIRM_ID);
    mounted.click(gitvane_gpui::element_ids::DISCARD_CONFIRM_ID);
    mounted.jobs_idle();
    assert_eq!(
        fs::read_to_string(fixture.repository.join(TRACKED_FILE)).expect("file"),
        BASELINE,
        "the hunk must be discarded from the working tree"
    );
    let action = mounted.messages.read_with(&*mounted.cx, |messages, _| {
        messages
            .entries()
            .iter()
            .find(|message| message.summary.as_ref() == copy::DISCARD_HUNK_MESSAGE)
            .and_then(|message| message.action.clone())
    });
    let action = action.expect("restore action on the discard message");
    assert_eq!(action.label(), copy::ACTION_RESTORE);
    mounted.cx.update(|window, cx| action.run(window, cx));
    mounted.jobs_idle();
    assert_eq!(
        fs::read_to_string(fixture.repository.join(TRACKED_FILE)).expect("file"),
        "one\ntwo\n",
        "restoring the discard must bring the hunk back"
    );
}

#[test]
fn the_discards_modal_restores_and_deletes_an_entry() {
    let fixture = fixture();
    fs::write(fixture.repository.join(TRACKED_FILE), "one\ntwo\n").expect("modified file");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&working_row_selector(0));
    mounted.right_click(&working_row_selector(0));
    mounted.wait_for(CONTEXT_MENU_SELECTOR);
    mounted.click(&context_item_id(CONTEXT_SLUG_RESTORE_FILE).to_string());
    mounted.wait_for(CONTEXT_CONFIRM_ID);
    mounted.click(CONTEXT_CONFIRM_ID);
    mounted.jobs_idle();
    assert_eq!(fs::read_to_string(fixture.repository.join(TRACKED_FILE)).expect("file"), BASELINE);
    let id = mounted.wait_for_discard(&fixture.repository);

    mounted.click(WORKING_DISCARDS_OPEN_ID);
    mounted.wait_for(DISCARDS_MODAL_SELECTOR);
    mounted.wait_for(DISCARDS_LIST_ID);
    mounted.wait_for(&discards_row_id(&id).to_string());

    mounted.click(&discards_action_id(&id, DISCARD_ACTION_RESTORE).to_string());
    mounted.jobs_idle();
    assert_eq!(
        fs::read_to_string(fixture.repository.join(TRACKED_FILE)).expect("file"),
        "one\ntwo\n",
        "the modal's Restore action must bring the file back"
    );

    mounted.click(&discards_action_id(&id, DISCARD_ACTION_DELETE).to_string());
    mounted.wait_for(DISCARDS_DELETE_CONFIRM_SELECTOR);
    mounted.click(DISCARDS_DELETE_CONFIRM_ID);
    mounted.jobs_idle();
    assert!(
        discard_entries(&fixture.repository).is_empty(),
        "deleting the entry for good must remove it from the ledger"
    );
}

#[test]
fn a_file_too_large_to_back_up_asks_before_discarding_without_one() {
    let fixture = fixture();
    fs::write(fixture.repository.join(TRACKED_FILE), vec![b'a'; OVERSIZED_BYTES])
        .expect("oversized file");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&working_row_selector(0));
    mounted.right_click(&working_row_selector(0));
    mounted.wait_for(CONTEXT_MENU_SELECTOR);
    mounted.click(&context_item_id(CONTEXT_SLUG_RESTORE_FILE).to_string());
    mounted.wait_for(CONTEXT_CONFIRM_ID);
    mounted.click(CONTEXT_CONFIRM_ID);
    mounted.wait_for(DISCARD_SAVE_REQUIRED_CONFIRM_SELECTOR);
    assert_eq!(
        fs::metadata(fixture.repository.join(TRACKED_FILE)).expect("metadata").len(),
        OVERSIZED_BYTES as u64,
        "the oversized file must still be present before the person confirms without a backup"
    );
    mounted.click(DISCARD_SAVE_REQUIRED_CONFIRM_ID);
    mounted.jobs_idle();
    assert_eq!(
        fs::read_to_string(fixture.repository.join(TRACKED_FILE)).expect("file"),
        BASELINE,
        "confirming without a backup must still discard the change"
    );
}
