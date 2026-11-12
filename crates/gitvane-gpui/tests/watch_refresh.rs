use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::element_ids::{
    GRAPH_LIST_SELECTOR, commit_ref_chip_selector, commit_row_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView, RepositoryView};
use gpui::{
    AppContext, Entity, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point,
    px,
};
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

mod click_support;
mod support;

const NULL_DEVICE: &str = "/dev/null";
const POLLS: usize = 400;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const HISTORY_COMMITS: usize = 80;
const SCROLL_PIXELS: f32 = -14.0;
const TRACKED_FILE: &str = "tracked.txt";
const ADDED_FILE: &str = "added.txt";
const MOVED_BRANCH: &str = "moved";
const SELECTED_REVISION: &str = "HEAD~5";

#[derive(Debug, PartialEq)]
struct Retained {
    selected: Option<String>,
    detail: Option<String>,
    diff: Vec<String>,
    scroll: Pixels,
}

fn retained(view: &RepositoryView) -> Retained {
    Retained {
        selected: view.selected_commit().map(str::to_owned),
        detail: view.detail_sha().map(str::to_owned),
        diff: view.diff_paths(),
        scroll: view.graph_scroll_offset(),
    }
}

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

fn revision(directory: &Path, name: &str) -> String {
    let output =
        Command::new("git").args(["rev-parse", name]).current_dir(directory).output().expect("git");
    String::from_utf8(output.stdout).expect("utf8").trim().to_owned()
}

fn fixture() -> (tempfile::TempDir, Runtime) {
    let root = tempfile::tempdir().expect("directory");
    let repository = root.path().join("repository");
    git(root.path(), &["init", "--quiet", "repository"]);
    for index in 0..HISTORY_COMMITS {
        std::fs::write(repository.join(TRACKED_FILE), format!("{index}\n")).expect("write");
        git(&repository, &["add", TRACKED_FILE]);
        git(&repository, &["commit", "--quiet", "-m", &format!("commit {index}")]);
    }
    git(&repository, &["branch", MOVED_BRANCH, "HEAD~1"]);
    (root, Runtime::new().expect("tokio runtime"))
}

struct Mounted<'a> {
    shell: Entity<AppShell>,
    cx: &'a mut VisualTestContext,
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        support::redraw(self.cx);
    }

    fn repository(&mut self) -> Entity<RepositoryView> {
        self.shell
            .read_with(&*self.cx, |shell, _| shell.repository_view().cloned())
            .expect("repository view")
    }

    fn observe<T>(&mut self, read: impl FnOnce(&RepositoryView) -> T) -> T {
        self.repository().read_with(&*self.cx, |view, _| read(view))
    }

    fn present(&mut self, selector: String) -> bool {
        support::bounds(self.cx, selector).is_some()
    }

    fn wait_until(&mut self, ready: impl Fn(&mut Self) -> bool, what: &str) {
        for _ in 0..POLLS {
            self.redraw();
            if ready(self) {
                return;
            }
            sleep(POLL_INTERVAL);
        }
        panic!("{what}");
    }

    fn select_after_scrolling(&mut self, sha: &str) {
        let list = support::bounds(self.cx, GRAPH_LIST_SELECTOR.to_owned()).expect("graph list");
        self.cx.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(SCROLL_PIXELS))),
            ..ScrollEvent::default()
        });
        self.redraw();
        click_support::click(self.cx, commit_row_selector(sha));
        let expected = sha.to_owned();
        self.wait_until(
            |mounted| {
                mounted.observe(|view| {
                    view.detail_sha() == Some(expected.as_str()) && !view.diff_paths().is_empty()
                })
            },
            "detail and diff never loaded",
        );
    }
}

fn mount<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    data: &Path,
    repository: &Path,
) -> Mounted<'a> {
    let database = Arc::new(store::open_app_sql_store(data).expect("store"));
    let session = Arc::new(
        tokio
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
        tokio.block_on(session.open_repository(repository.to_path_buf())).expect("canonical");
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session));
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let (shell, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    let mut mounted = Mounted { shell, cx: window_cx };
    mounted.wait_until(
        |mounted| {
            mounted.shell.read_with(&*mounted.cx, |shell, cx| {
                shell.repository_view().is_some_and(|view| !view.read(cx).palette_refs().is_empty())
            })
        },
        "repository never became ready",
    );
    mounted
}

#[test]
fn a_file_change_refreshes_the_working_count_and_keeps_the_selection() {
    let (root, tokio) = fixture();
    let repository = root.path().join("repository");
    let selected = revision(&repository, SELECTED_REVISION);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.select_after_scrolling(&selected);
    let before = mounted.observe(retained);
    let changes = mounted.observe(RepositoryView::working_changes);
    assert_eq!(before.selected.as_deref(), Some(selected.as_str()));
    assert!(before.scroll < px(0.0));
    assert!(!before.diff.is_empty());
    std::fs::write(repository.join(ADDED_FILE), "new\n").expect("write");
    mounted.wait_until(
        |mounted| mounted.observe(RepositoryView::working_changes) > changes,
        "working count never rose",
    );
    assert_eq!(mounted.observe(retained), before);
}

#[test]
fn moving_a_branch_updates_its_label_without_resetting_the_selection() {
    let (root, tokio) = fixture();
    let repository = root.path().join("repository");
    let selected = revision(&repository, SELECTED_REVISION);
    let departed = revision(&repository, "HEAD~1");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.select_after_scrolling(&selected);
    let before = mounted.observe(retained);
    let chip = commit_ref_chip_selector(&departed);
    assert!(mounted.present(chip.clone()));
    git(&repository, &["branch", "--force", MOVED_BRANCH, "HEAD"]);
    mounted.wait_until(|mounted| !mounted.present(chip.clone()), "ref label never moved");
    assert_eq!(mounted.observe(retained), before);
}
