use gitvane_gpui::symbols;
use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::copy::{self, HISTORY_LOAD_FAILED};
use gitvane_gpui::element_ids::{
    COMPOSER_OPTIONS_ID, COMPOSER_PUSH_AFTER_ID, COMPOSER_SELECTOR, GRAPH_LIST_ID,
    OPERATIONS_BAR_SELECTOR, TOAST_HOST_ID, commit_row_selector, detail_hash_copy_selector,
    uncommitted_count_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::jobs::JobOutcome;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::RepositorySubview;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::theme::COMMIT_ROW_HEIGHT_PX;
use gitvane_gpui::views::{AppShell, DashboardView, RepositoryView};
use gpui::{
    AppContext, Entity, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point,
    px,
};
use shared_types::durable::DEFAULT_GRAPH_PAGE_SIZE;
use test_support::isolated_git_command as git_command;
use tokio::runtime::Runtime;

use crate::click_support;
use crate::git_fixture::git;
use crate::support;

const POLLS: usize = 400;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const HISTORY_COMMITS: usize = 80;
const PAGE_COMMITS: usize = DEFAULT_GRAPH_PAGE_SIZE as usize;
const PAGED_COMMITS: usize = PAGE_COMMITS + 200;
const PAGED_SELECTION_DEPTH: usize = PAGE_COMMITS + 100;
const FIRST_COMMIT_TIMESTAMP: usize = 1_700_000_000;
const SCROLL_PIXELS: f32 = -14.0;
const SCROLL_TO_END_PIXELS: f32 = -1_000_000.0;
const SCROLL_TOLERANCE_PIXELS: f32 = 0.5;
const MAIN_BRANCH: &str = "main";
const TRACKED_FILE: &str = "tracked.txt";
const ADDED_FILE: &str = "added.txt";
const CONFLICT_BRANCH: &str = "conflicting";
const REFRESH_BRANCH: &str = "watch-refresh";
const SELECTED_REVISION: &str = "HEAD~5";

#[derive(Debug, PartialEq)]
struct Retained {
    selected: Option<String>,
    detail: bool,
    diff: Vec<String>,
    row_y: Pixels,
}

fn revision(directory: &Path, name: &str) -> String {
    git(directory, &["rev-parse", name])
}

fn history_stream(commits: usize) -> String {
    let mut stream = String::new();
    for index in 0..commits {
        let message = format!("commit {index}\n");
        let content = format!("{index}\n");
        stream.push_str(&format!(
            "commit refs/heads/{MAIN_BRANCH}\nmark :{}\ncommitter Ada <ada@example.com> {} +0000\ndata {}\n{message}",
            index + 1,
            FIRST_COMMIT_TIMESTAMP + index,
            message.len(),
        ));
        if index > 0 {
            stream.push_str(&format!("from :{index}\n"));
        }
        stream.push_str(&format!(
            "M 100644 inline {TRACKED_FILE}\ndata {}\n{content}\n",
            content.len()
        ));
    }
    stream
}

fn import_history(directory: &Path, commits: usize) {
    let mut child = git_command(directory)
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .expect("fast-import");
    child
        .stdin
        .take()
        .expect("fast-import stdin")
        .write_all(history_stream(commits).as_bytes())
        .expect("history stream");
    assert!(child.wait().expect("fast-import exit").success());
}

fn fixture(commits: usize) -> (tempfile::TempDir, Runtime) {
    let root = tempfile::tempdir().expect("directory");
    let repository = root.path().join("repository");
    git(root.path(), &["init", "--quiet", "--initial-branch", MAIN_BRANCH, "repository"]);
    import_history(&repository, commits);
    git(&repository, &["reset", "--hard", "--quiet"]);
    (root, Runtime::new().expect("tokio runtime"))
}

pub(crate) struct Mounted<'a> {
    dashboard: Entity<DashboardView>,
    shell: Entity<AppShell>,
    messages: Entity<MessageCentre>,
    pub(crate) cx: &'a mut VisualTestContext,
    head: String,
    oldest: String,
}

impl Mounted<'_> {
    pub(crate) fn redraw(&mut self) {
        support::redraw(self.cx);
    }

    pub(crate) fn repository(&mut self) -> Entity<RepositoryView> {
        self.shell
            .read_with(&*self.cx, |shell, _| shell.repository_view().cloned())
            .expect("repository view")
    }

    fn observe<T>(&mut self, read: impl FnOnce(&RepositoryView) -> T) -> T {
        self.repository().read_with(&*self.cx, |view, _| read(view))
    }

    pub(crate) fn present(&mut self, selector: String) -> bool {
        support::bounds(self.cx, selector).is_some()
    }

    fn retained(&mut self) -> Retained {
        let selected = self.observe(|view| view.selected_commit().map(str::to_owned));
        let sha = selected.as_deref().expect("selected commit");
        let detail = self.present(detail_hash_copy_selector(sha));
        let row_y =
            support::bounds(self.cx, commit_row_selector(sha)).expect("selected row").center().y;
        Retained { selected, detail, diff: self.observe(RepositoryView::diff_paths), row_y }
    }

    fn idle(&mut self) -> bool {
        self.dashboard
            .read_with(&*self.cx, |dashboard, cx| dashboard.jobs().read(cx).active_count())
            == 0
    }

    fn lists_ref(&mut self, label: &str) -> bool {
        self.observe(|view| view.palette_refs().iter().any(|row| row.label == label))
    }

    pub(crate) fn wait_until(&mut self, ready: impl Fn(&mut Self) -> bool, what: &str) {
        for _ in 0..POLLS {
            self.redraw();
            if ready(self) {
                return;
            }
            sleep(POLL_INTERVAL);
        }
        panic!("{what}: {}", self.live_state());
    }

    fn live_state(&mut self) -> String {
        let repository =
            self.shell.read_with(&*self.cx, |shell, _| shell.repository_view().cloned());
        let view_state = match repository {
            Some(repository) => repository
                .read_with(&*self.cx, |view, _| format!("selected {:?}", view.selected_commit())),
            None => "no repository view".to_owned(),
        };
        let failures = self.history_failures();
        let failed_jobs = self.failed_jobs();
        format!(
            "{view_state}, history failures {failures:?}, recent jobs {:?}, failed {failed_jobs}",
            self.recent_jobs()
        )
    }

    fn recent_jobs(&mut self) -> Vec<String> {
        self.dashboard.read_with(&*self.cx, |dashboard, cx| {
            dashboard
                .jobs()
                .read(cx)
                .finished()
                .iter()
                .map(|job| format!("{} {:?}", job.label, job.outcome))
                .collect()
        })
    }

    fn failed_jobs(&mut self) -> usize {
        self.dashboard.read_with(&*self.cx, |dashboard, cx| {
            dashboard
                .jobs()
                .read(cx)
                .finished()
                .iter()
                .filter(|job| job.outcome == JobOutcome::Failed)
                .count()
        })
    }

    fn wait_retaining(
        &mut self,
        ready: impl Fn(&mut Self) -> bool,
        retained_state: &Retained,
        what: &str,
    ) {
        self.wait_until(
            |mounted| {
                assert_eq!(&mounted.retained(), retained_state);
                ready(mounted)
            },
            what,
        );
    }

    fn scroll_by(&mut self, pixels: f32) {
        let list = support::bounds(self.cx, GRAPH_LIST_ID.to_owned()).expect("graph list");
        self.cx.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(pixels))),
            ..ScrollEvent::default()
        });
        self.redraw();
    }

    fn scroll_to_row(&mut self, row: usize) {
        self.scroll_by(-SCROLL_TO_END_PIXELS);
        self.scroll_by(-(row as f32) * COMMIT_ROW_HEIGHT_PX);
    }

    fn history_failures(&mut self) -> Vec<String> {
        self.failures(&HISTORY_LOAD_FAILED)
    }

    fn failures(&mut self, summary: &str) -> Vec<String> {
        let entries = self.messages.read_with(&*self.cx, |messages, _| messages.entries().to_vec());
        entries
            .into_iter()
            .filter(|entry| entry.summary.as_ref() == summary)
            .map(|entry| format!("{:?}", entry.detail))
            .collect()
    }

    fn select(&mut self, sha: &str) {
        click_support::click(self.cx, commit_row_selector(sha));
        let expected = sha.to_owned();
        self.wait_until(
            |mounted| {
                mounted.present(detail_hash_copy_selector(&expected))
                    && !mounted.observe(RepositoryView::diff_paths).is_empty()
            },
            "detail and diff never loaded",
        );
    }

    fn select_after_scrolling(&mut self, sha: &str) {
        self.wait_until(
            |mounted| mounted.present(GRAPH_LIST_ID.to_owned()),
            "graph list never mounted",
        );
        self.scroll_by(SCROLL_PIXELS);
        self.select(sha);
    }

    fn first_page(&mut self) {
        let head = self.head.clone();
        self.wait_until(
            |mounted| mounted.present(commit_row_selector(&head)) && mounted.idle(),
            "first history page never loaded",
        );
    }

    fn scroll_past_first_page(&mut self) {
        self.first_page();
        let oldest = self.oldest.clone();
        assert!(!self.present(commit_row_selector(&oldest)));
        self.wait_until(
            |mounted| {
                mounted.scroll_by(SCROLL_TO_END_PIXELS);
                mounted.present(commit_row_selector(&oldest))
            },
            "history never paged to the end",
        );
        self.scroll_to_row(PAGED_SELECTION_DEPTH);
    }
}

pub(crate) fn mount<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    data: &Path,
    repository: &Path,
) -> Mounted<'a> {
    let database = Arc::new(store::open_app_sql_store(data).expect("store"));
    let session = crate::support::open_session(tokio, Arc::clone(&database));
    let canonical =
        tokio.block_on(session.open_repository(repository.to_path_buf())).expect("canonical");
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session))
        .with_dependency_insights(database, data.to_path_buf());
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let messages_for_shell = messages.clone();
    cx.update(gpui_component::init);
    let (shell, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, messages_for_shell, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    let head = revision(repository, "HEAD");
    let oldest = git(repository, &["rev-list", "--max-parents=0", "HEAD"]);
    let mut mounted = Mounted { dashboard, shell, messages, cx: window_cx, head, oldest };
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
fn a_toast_leaves_the_commit_composer_visible_and_clickable() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
    let repository = root.path().join("repository");
    std::fs::write(repository.join(ADDED_FILE), "new\n").expect("write");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.wait_until(
        |mounted| mounted.present(COMPOSER_OPTIONS_ID.to_owned()),
        "commit composer never appeared",
    );
    mounted.messages.update(mounted.cx, |messages, cx| {
        messages.push(HISTORY_LOAD_FAILED, None, cx);
    });
    mounted.redraw();
    let toast = support::bounds(mounted.cx, TOAST_HOST_ID.to_owned()).expect("toast");
    let composer = support::bounds(mounted.cx, COMPOSER_SELECTOR.to_owned()).expect("composer");
    assert!(toast.size.height > px(0.0));
    assert!(!toast.intersects(&composer), "{toast:?} {composer:?}");
    click_support::click(mounted.cx, COMPOSER_OPTIONS_ID.to_owned());
    mounted.wait_until(
        |mounted| mounted.present(COMPOSER_PUSH_AFTER_ID.to_owned()),
        "commit options never opened",
    );
}

#[test]
fn a_conflict_refreshes_the_working_count_and_keeps_the_selection() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
    let repository = root.path().join("repository");
    git(&repository, &["switch", "--quiet", "-c", CONFLICT_BRANCH, "HEAD~1"]);
    std::fs::write(repository.join(TRACKED_FILE), "conflicting change\n").expect("write");
    git(&repository, &["add", TRACKED_FILE]);
    git(&repository, &["commit", "--quiet", "-m", "conflict"]);
    git(&repository, &["switch", "--quiet", MAIN_BRANCH]);
    let selected = revision(&repository, SELECTED_REVISION);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.first_page();
    mounted.select_after_scrolling(&selected);
    let before = mounted.retained();
    assert_eq!(before.selected.as_deref(), Some(selected.as_str()));
    assert!(before.detail);
    assert!(!before.diff.is_empty());
    let canonical = repository.canonicalize().expect("canonical repository path");
    let count_selector = uncommitted_count_selector(
        canonical.to_str().expect("repository path"),
        symbols::GRAPH_WIP_CONFLICTED,
    );
    assert!(!mounted.present(count_selector.clone()));
    let merge = git_command(&repository)
        .args(["merge", "--no-edit", CONFLICT_BRANCH])
        .output()
        .expect("merge");
    assert!(!merge.status.success(), "merge must conflict");
    git(&repository, &["branch", REFRESH_BRANCH]);
    mounted.wait_retaining(
        |mounted| {
            mounted.present(count_selector.clone())
                && mounted.present(OPERATIONS_BAR_SELECTOR.to_owned())
                && mounted.lists_ref(REFRESH_BRANCH)
        },
        &before,
        "working conflict count never appeared",
    );
    git(&repository, &["merge", "--abort"]);
    git(&repository, &["branch", "-D", REFRESH_BRANCH]);
    mounted.wait_retaining(
        |mounted| {
            !mounted.present(count_selector.clone())
                && !mounted.present(OPERATIONS_BAR_SELECTOR.to_owned())
                && !mounted.lists_ref(REFRESH_BRANCH)
        },
        &before,
        "working conflict count never disappeared",
    );
}

#[test]
fn a_working_change_keeps_the_selected_row_below_it_in_place() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
    let repository = root.path().join("repository");
    git(&repository, &["switch", "--quiet", "-c", CONFLICT_BRANCH]);
    git(&repository, &["commit", "--quiet", "--allow-empty", "-m", "newer"]);
    git(&repository, &["switch", "--quiet", MAIN_BRANCH]);
    let selected = revision(&repository, SELECTED_REVISION);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.first_page();
    mounted.select_after_scrolling(&selected);
    let before = mounted.retained();
    let canonical = repository.canonicalize().expect("canonical repository path");
    let count_selector = uncommitted_count_selector(
        canonical.to_str().expect("repository path"),
        copy::GRAPH_WIP_MODIFIED.as_str(),
    );
    std::fs::write(repository.join(TRACKED_FILE), "changed\n").expect("write");
    mounted.wait_retaining(
        |mounted| mounted.present(count_selector.clone()),
        &before,
        "working change never appeared",
    );
    git(&repository, &["checkout", "--quiet", "--", TRACKED_FILE]);
    mounted.wait_retaining(
        |mounted| !mounted.present(count_selector.clone()),
        &before,
        "working change never disappeared",
    );
}

#[test]
fn amending_the_selected_commit_clears_the_selection_while_history_is_paged() {
    let (root, tokio) = fixture(PAGED_COMMITS);
    let repository = root.path().join("repository");
    let head = revision(&repository, "HEAD");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.first_page();
    mounted.select(&head);
    git(&repository, &["commit", "--amend", "--quiet", "-m", "amended"]);
    mounted.wait_until(
        |mounted| mounted.observe(|view| view.selected_commit().is_none()),
        "selection never cleared",
    );
    assert!(!mounted.present(detail_hash_copy_selector(&head)));
    assert!(mounted.observe(RepositoryView::diff_paths).is_empty());
    let failures = mounted.history_failures();
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn a_ref_change_keeps_the_scroll_anchor_past_the_first_page() {
    let (root, tokio) = fixture(PAGED_COMMITS);
    let repository = root.path().join("repository");
    let selected = revision(&repository, &format!("HEAD~{PAGED_SELECTION_DEPTH}"));
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.scroll_past_first_page();
    mounted.select(&selected);
    let before = mounted.retained();
    git(&repository, &["commit", "--allow-empty", "--quiet", "-m", "tip"]);
    git(&repository, &["branch", REFRESH_BRANCH]);
    mounted.wait_until(
        |mounted| mounted.lists_ref(REFRESH_BRANCH) && mounted.idle(),
        "history never reloaded",
    );
    let after = mounted.retained();
    assert_eq!(after.selected, before.selected);
    assert_eq!(after.detail, before.detail);
    assert_eq!(after.diff, before.diff);
    assert!((f32::from(after.row_y) - f32::from(before.row_y)).abs() < SCROLL_TOLERANCE_PIXELS);
}

#[test]
fn a_commit_in_a_detached_linked_worktree_reloads_the_graph() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
    let repository = root.path().join("repository");
    let linked = root.path().join("linked");
    let linked_argument = linked.to_str().expect("utf8 path");
    git(&repository, &["worktree", "add", "--quiet", "--detach", linked_argument]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.first_page();
    git(&linked, &["commit", "--allow-empty", "--quiet", "-m", "linked"]);
    let linked_head = revision(&linked, "HEAD");
    mounted.wait_until(
        |mounted| mounted.present(commit_row_selector(&linked_head)),
        "linked worktree commit never appeared",
    );
}

#[test]
fn a_new_commit_moves_a_head_selection_to_the_new_head() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
    let repository = root.path().join("repository");
    let head = revision(&repository, "HEAD");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.first_page();
    mounted.select(&head);
    git(&repository, &["commit", "--allow-empty", "--quiet", "-m", "next"]);
    let new_head = revision(&repository, "HEAD");
    mounted.wait_until(
        |mounted| mounted.observe(|view| view.selected_commit() == Some(new_head.as_str())),
        "selection never followed the new head",
    );
}

#[test]
fn an_unreadable_installed_manifest_reaches_the_message_centre_on_first_open() {
    let root = tempfile::tempdir().expect("directory");
    let repository = root.path().join("repository");
    git(root.path(), &["init", "--quiet", "--initial-branch", "main", "repository"]);
    git(&repository, &["config", "user.name", "Ada"]);
    git(&repository, &["config", "user.email", "ada@example.com"]);
    let manifest = r#"{"dependencies":{"left":"1.0.0"}}"#;
    let lock = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      left:\n        specifier: 1.0.0\n        version: 1.0.0\npackages:\n  left@1.0.0:\n    resolution: {integrity: sha512-left}\nsnapshots:\n  left@1.0.0: {}\n";
    std::fs::write(repository.join("package.json"), manifest).expect("manifest");
    std::fs::write(repository.join("pnpm-lock.yaml"), lock).expect("lockfile");
    git(&repository, &["add", "package.json", "pnpm-lock.yaml"]);
    git(&repository, &["commit", "--quiet", "-m", "dependencies"]);
    let package = repository.join("node_modules/left");
    std::fs::create_dir_all(&package).expect("package folder");
    std::fs::write(package.join("package.json"), "{").expect("unreadable manifest");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    let view = mounted.repository();
    view.update(mounted.cx, |view, cx| view.show_subview(RepositorySubview::Dependencies, cx));
    mounted.wait_until(
        |mounted| {
            mounted.messages.read_with(&*mounted.cx, |messages, _| {
                messages
                    .entries()
                    .iter()
                    .any(|entry| entry.summary.as_ref() == copy::DEPENDENCY_LICENSE_NOTICE.as_str())
            })
        },
        "the notice of the late licence read never arrived",
    );
}
