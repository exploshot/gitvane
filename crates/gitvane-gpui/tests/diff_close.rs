use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use git_fixture::git;
use gitvane_gpui::copy::{
    GRAPH_VIEW_LOAD_FAILED, PANE_LAYOUT_LOAD_FAILED, SIDEBAR_LAYOUT_LOAD_FAILED,
};
use gitvane_gpui::element_ids::{
    DIFF_CLOSE_ID, DIFF_HEADER_SELECTOR, GRAPH_LIST_SELECTOR, REPOSITORY_CENTRE_SELECTOR,
    commit_row_selector, detail_file_selector, tab_close_id,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::theme;
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{
    AppContext, Bounds, Entity, FocusHandle, Modifiers, MouseButton, Pixels, TestAppContext,
    VisualTestContext, px,
};
use shared_types::{RepositoryPaneLayout, WorktreeViewPatch};
use store::SqlStore;
use tokio::runtime::Runtime;

use crate::click_support;
use crate::git_fixture;
use crate::support;

const FIRST_TAB_INDEX: usize = 0;
const READY_POLLS: usize = 200;
const READY_POLL_INTERVAL: Duration = Duration::from_millis(25);
const TRACKED_FILE: &str = "tracked.txt";
const SAVED_VIEW_FAILURES: [&str; 3] =
    [PANE_LAYOUT_LOAD_FAILED, GRAPH_VIEW_LOAD_FAILED, SIDEBAR_LAYOUT_LOAD_FAILED];
const UNREADABLE_LAYOUT_ROW: &[u8] = &[255];

fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("directory");
    git(root.path(), &["init", "--quiet", "repository"]);
    let repository = root.path().join("repository");
    std::fs::write(repository.join(TRACKED_FILE), "alpha\nbeta\n").expect("file");
    git(&repository, &["add", TRACKED_FILE]);
    git(&repository, &["commit", "--quiet", "-m", "add tracked file"]);
    root
}

fn open_store(data: &Path) -> Arc<SqlStore> {
    Arc::new(store::open_app_sql_store(data).expect("store"))
}

fn runtime() -> Runtime {
    Runtime::new().expect("tokio runtime")
}

struct Mounted<'a> {
    shell: Entity<AppShell>,
    runtime: RepositoryRuntime,
    messages: Entity<MessageCentre>,
    cx: &'a mut VisualTestContext,
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        support::redraw(self.cx);
    }

    fn bounds(&mut self, selector: &str) -> Option<Bounds<Pixels>> {
        support::bounds(self.cx, selector.to_owned())
    }

    fn present(&mut self, selector: &str) -> bool {
        self.bounds(selector).is_some()
    }

    fn click(&mut self, selector: String) {
        click_support::click(self.cx, selector);
        self.redraw();
    }

    fn focused(&mut self) -> Option<FocusHandle> {
        self.cx.update(|window, cx| window.focused(cx))
    }

    fn wait_until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        for _ in 0..READY_POLLS {
            self.redraw();
            if done(self) {
                return;
            }
            sleep(READY_POLL_INTERVAL);
        }
        panic!("{what}");
    }

    fn wait_until_diff_closed(&mut self) {
        self.wait_until("diff pane never closed", |mounted| {
            let centre = mounted.bounds(REPOSITORY_CENTRE_SELECTOR);
            let graph = mounted.bounds(GRAPH_LIST_SELECTOR);
            matches!((centre, graph), (Some(centre), Some(graph))
                if centre.bottom() - graph.bottom() < px(theme::DIFF_MIN_HEIGHT_PX))
        });
    }

    fn load_failures(&mut self) -> usize {
        self.messages.read_with(&*self.cx, |messages, _| {
            messages
                .entries()
                .iter()
                .filter(|message| SAVED_VIEW_FAILURES.contains(&message.summary.as_ref()))
                .count()
        })
    }

    fn wait_until_persisted(&mut self, tokio: &Runtime, repository: &Path, closed: bool) {
        for _ in 0..READY_POLLS {
            self.cx.run_until_parked();
            let layout = tokio
                .block_on(self.runtime.pane_layout(repository.to_path_buf()))
                .expect("saved layout");
            if layout.is_some_and(|layout| layout.diff_closed == closed) {
                return;
            }
            sleep(READY_POLL_INTERVAL);
        }
        panic!("diff pane state was never persisted");
    }

    fn graph_shortfall(&mut self) -> Pixels {
        let centre = self.bounds(REPOSITORY_CENTRE_SELECTOR).expect("centre");
        let graph = self.bounds(GRAPH_LIST_SELECTOR).expect("graph");
        centre.bottom() - graph.bottom()
    }
}

fn mount<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    database: &Arc<SqlStore>,
    repository: &Path,
) -> Mounted<'a> {
    let session = crate::support::open_session(tokio, Arc::clone(database));
    let canonical =
        tokio.block_on(session.open_repository(repository.to_path_buf())).expect("canonical");
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session));
    let persisted = runtime.clone();
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let reported = messages.clone();
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    cx.update(gpui_component::init);
    let (shell, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    let mut mounted = Mounted { shell, runtime: persisted, messages: reported, cx: window_cx };
    for _ in 0..READY_POLLS {
        mounted.redraw();
        let ready = mounted.shell.read_with(&*mounted.cx, |shell, cx| {
            shell.repository_view().is_some_and(|view| !view.read(cx).palette_refs().is_empty())
        });
        if ready {
            return mounted;
        }
        sleep(READY_POLL_INTERVAL);
    }
    panic!("repository never became ready");
}

fn settle_pane(mounted: &mut Mounted<'_>, sha: &str) {
    let row = commit_row_selector(sha);
    mounted.wait_until("history rows never rendered", |mounted| mounted.present(&row));
    mounted.click(row);
    mounted.wait_until("commit detail never listed its file", |mounted| {
        mounted.present(&detail_file_selector(0))
    });
}

#[test]
fn closing_the_diff_pane_frees_the_graph_and_a_file_selection_reopens_it_across_a_reload() {
    let root = fixture();
    let repository = root.path().join("repository");
    let data = root.path().join("state");
    let sha = git(&repository, &["rev-parse", "HEAD"]);
    let open_shortfall;
    let database = open_store(&data);
    {
        let tokio = runtime();
        let mut cx = TestAppContext::single();
        let mut mounted = mount(&mut cx, &tokio, &database, &repository);
        settle_pane(&mut mounted, &sha);
        assert!(mounted.present(DIFF_HEADER_SELECTOR));
        assert!(mounted.present(DIFF_CLOSE_ID));
        open_shortfall = mounted.graph_shortfall();
        assert!(open_shortfall >= px(theme::DIFF_MIN_HEIGHT_PX));
        mounted.click(DIFF_CLOSE_ID.to_owned());
        assert!(!mounted.present(DIFF_HEADER_SELECTOR));
        let closed_shortfall = mounted.graph_shortfall();
        assert!(closed_shortfall < px(theme::DIFF_MIN_HEIGHT_PX));
        assert!(closed_shortfall < open_shortfall);
        mounted.click(detail_file_selector(0));
        assert!(mounted.present(DIFF_HEADER_SELECTOR));
        mounted.click(DIFF_CLOSE_ID.to_owned());
        assert!(!mounted.present(DIFF_HEADER_SELECTOR));
        mounted.wait_until_persisted(&tokio, &repository, true);
    }
    let tokio = runtime();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &database, &repository);
    mounted.wait_until_diff_closed();
    assert!(!mounted.present(DIFF_HEADER_SELECTOR));
    assert!(mounted.graph_shortfall() < px(theme::DIFF_MIN_HEIGHT_PX));
    assert!(mounted.graph_shortfall() < open_shortfall);
}

fn plant_unreadable_layout(data: &Path, repository: &Path) {
    let canonical = std::fs::canonicalize(repository).expect("canonical repository");
    let key = store::worktree_view_state_key(&canonical).expect("view state key");
    let database = store::open_app_sql_store(data).expect("store");
    store::put_raw_durable_blob_for_test(
        &database,
        &store::engine::WORKTREE_VIEW_STATE,
        &store::engine::RecordKey::new().text(&key),
        &key,
        UNREADABLE_LAYOUT_ROW,
    )
    .expect("unreadable row");
}

fn persist_closed(data: &Path, repository: &Path) {
    let canonical = std::fs::canonicalize(repository).expect("canonical repository");
    let database = store::open_app_sql_store(data).expect("store");
    let layout = RepositoryPaneLayout {
        diff_height: theme::DIFF_DEFAULT_HEIGHT_PX as u32,
        diff_closed: true,
        ..Default::default()
    };
    let patch = WorktreeViewPatch::pane_layout(canonical.to_string_lossy().into_owned(), &layout)
        .expect("patch");
    store::patch_worktree_view_state(&database, &patch).expect("closed layout");
}

#[test]
fn an_unreadable_saved_layout_is_reported_once_and_the_default_pane_stays_open() {
    let root = fixture();
    let repository = root.path().join("repository");
    let data = root.path().join("state");
    let sha = git(&repository, &["rev-parse", "HEAD"]);
    plant_unreadable_layout(&data, &repository);
    let database = open_store(&data);
    let tokio = runtime();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &database, &repository);
    mounted
        .wait_until("unreadable layout was never reported", |mounted| mounted.load_failures() > 0);
    settle_pane(&mut mounted, &sha);
    assert_eq!(mounted.load_failures(), 1);
    assert!(mounted.present(DIFF_HEADER_SELECTOR));
    assert!(mounted.graph_shortfall() >= px(theme::DIFF_MIN_HEIGHT_PX));
}

#[test]
fn a_reopened_pane_is_saved_even_when_the_repository_tab_closes_during_the_save() {
    let root = fixture();
    let repository = root.path().join("repository");
    let data = root.path().join("state");
    let sha = git(&repository, &["rev-parse", "HEAD"]);
    let database = open_store(&data);
    let tokio = runtime();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &database, &repository);
    settle_pane(&mut mounted, &sha);
    mounted.click(DIFF_CLOSE_ID.to_owned());
    mounted.click(detail_file_selector(0));
    assert!(mounted.present(DIFF_HEADER_SELECTOR));
    mounted.click(tab_close_id(FIRST_TAB_INDEX).to_string());
    mounted.wait_until_persisted(&tokio, &repository, false);
}

#[test]
fn a_saved_layout_never_overrides_a_pane_the_user_already_acted_on() {
    let root = fixture();
    let repository = root.path().join("repository");
    let data = root.path().join("state");
    let sha = git(&repository, &["rev-parse", "HEAD"]);
    persist_closed(&data, &repository);
    let database = open_store(&data);
    let tokio = runtime();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &database, &repository);
    settle_pane(&mut mounted, &sha);
    assert!(mounted.present(DIFF_HEADER_SELECTOR));
}

#[test]
fn closing_the_focused_diff_pane_returns_focus_to_the_selected_file() {
    let root = fixture();
    let repository = root.path().join("repository");
    let data = root.path().join("state");
    let sha = git(&repository, &["rev-parse", "HEAD"]);
    let database = open_store(&data);
    let tokio = runtime();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &database, &repository);
    settle_pane(&mut mounted, &sha);
    mounted.click(detail_file_selector(0));
    let before = mounted.focused();
    assert!(before.is_some(), "selecting a file left nothing focused");
    let close = mounted.bounds(DIFF_CLOSE_ID).expect("close control").center();
    mounted.cx.simulate_mouse_down(close, MouseButton::Left, Modifiers::none());
    assert!(mounted.focused().is_some(), "close control is not focused");
    assert_ne!(mounted.focused(), before);
    mounted.cx.simulate_mouse_up(close, MouseButton::Left, Modifiers::none());
    mounted.redraw();
    assert!(!mounted.present(DIFF_HEADER_SELECTOR));
    assert_eq!(mounted.focused(), before);
}

#[test]
fn deleted_file_view_is_unavailable_without_a_load_failure() {
    use gitvane_gpui::element_ids::{DIFF_EMPTY_SELECTOR, DIFF_MODE_FILE_ID};
    let root = fixture();
    let repository = root.path().join("repository");
    std::fs::remove_file(repository.join(TRACKED_FILE)).expect("remove tracked file");
    git(&repository, &["add", "--all"]);
    git(&repository, &["commit", "--quiet", "-m", "delete tracked file"]);
    let sha = git(&repository, &["rev-parse", "HEAD"]);
    let database = open_store(&root.path().join("state"));
    let tokio = runtime();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &database, &repository);
    settle_pane(&mut mounted, &sha);
    let messages_before =
        mounted.messages.read_with(&*mounted.cx, |messages, _| messages.entries().len());
    mounted.click(DIFF_MODE_FILE_ID.into());
    mounted.wait_until("deleted file never settled as unavailable", |mounted| {
        mounted.present(DIFF_EMPTY_SELECTOR)
    });
    mounted.messages.read_with(&*mounted.cx, |messages, _| {
        assert_eq!(messages.entries().len(), messages_before);
    });
}
#[test]
fn closing_the_diff_pane_preserves_focus_outside_the_pane() {
    let root = fixture();
    let repository = root.path().join("repository");
    let data = root.path().join("state");
    let sha = git(&repository, &["rev-parse", "HEAD"]);
    let database = open_store(&data);
    let tokio = runtime();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &database, &repository);
    settle_pane(&mut mounted, &sha);
    mounted.click(detail_file_selector(0));
    let outside = mounted.focused().expect("selected file focus");
    let close = mounted.bounds(DIFF_CLOSE_ID).expect("close control").center();
    mounted.cx.simulate_mouse_down(close, MouseButton::Left, Modifiers::none());
    assert_ne!(mounted.focused(), Some(outside.clone()));
    mounted.cx.update(|window, cx| window.focus(&outside, cx));
    mounted.cx.simulate_mouse_up(close, MouseButton::Left, Modifiers::none());
    mounted.redraw();
    assert!(!mounted.present(DIFF_HEADER_SELECTOR));
    assert_eq!(mounted.focused(), Some(outside));
}
#[test]
fn closing_a_stash_diff_keeps_focus_in_the_rendered_repository() {
    let root = fixture();
    let repository = root.path().join("repository");
    std::fs::write(repository.join(TRACKED_FILE), "changed\n").expect("modified file");
    git(&repository, &["stash", "push", "--quiet", "-m", "preview"]);
    let database = open_store(&root.path().join("state"));
    let tokio = runtime();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &database, &repository);
    let view = mounted
        .shell
        .read_with(&*mounted.cx, |shell, _| shell.repository_view().cloned().expect("repository"));
    view.update(mounted.cx, |view, cx| view.select("stash:0", cx));
    mounted.wait_until("stash diff never rendered", |mounted| {
        mounted.present(gitvane_gpui::element_ids::STASH_PAGE_SELECTOR)
            && mounted.present(DIFF_CLOSE_ID)
    });
    assert!(!mounted.present(gitvane_gpui::element_ids::INSPECTOR_SELECTOR));
    mounted.click(DIFF_CLOSE_ID.to_owned());
    let contexts = mounted.cx.update(|window, _| window.context_stack());
    assert!(!contexts.is_empty());
    assert!(
        contexts
            .iter()
            .any(|context| { context.contains(gitvane_gpui::shortcuts::REPOSITORY_CONTEXT) })
    );
}
