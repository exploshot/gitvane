use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::copy::{HISTORY_LOAD_FAILED, JOB_LOADING_REPOSITORY};
use gitvane_gpui::element_ids::{
    GRAPH_LIST_SELECTOR, commit_ref_chip_selector, commit_row_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::jobs::JobOutcome;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::theme::{COMMIT_ROW_HEIGHT_PX, WATCH_REFRESH_MAX_WAIT};
use gitvane_gpui::views::{AppShell, DashboardView, RepositoryView};
use gpui::{
    AppContext, Entity, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point,
    px,
};
use shared_types::durable::DEFAULT_GRAPH_PAGE_SIZE;
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

use crate::click_support;
use crate::git_fixture;
use crate::support;
use git_fixture::git;

const NULL_DEVICE: &str = "/dev/null";
const POLLS: usize = 400;
const SETTLE_POLLS: usize = 4;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
pub(crate) const HISTORY_COMMITS: usize = 80;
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
pub(crate) const MOVED_BRANCH: &str = "moved";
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

fn git_command(directory: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_CONFIG_SYSTEM", NULL_DEVICE)
        .current_dir(directory);
    command
}

pub(crate) fn revision(directory: &Path, name: &str) -> String {
    let output = git_command(directory).args(["rev-parse", name]).output().expect("git");
    assert!(
        output.status.success(),
        "git rev-parse {name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf8").trim().to_owned()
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

pub(crate) fn fixture(commits: usize) -> (tempfile::TempDir, Runtime) {
    let root = tempfile::tempdir().expect("directory");
    let repository = root.path().join("repository");
    git(root.path(), &["init", "--quiet", "--initial-branch", MAIN_BRANCH, "repository"]);
    import_history(&repository, commits);
    git(&repository, &["reset", "--hard", "--quiet"]);
    git(&repository, &["branch", MOVED_BRANCH, "HEAD~1"]);
    (root, Runtime::new().expect("tokio runtime"))
}

pub(crate) struct Mounted<'a> {
    dashboard: Entity<DashboardView>,
    shell: Entity<AppShell>,
    messages: Entity<MessageCentre>,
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

    pub(crate) fn observe<T>(&mut self, read: impl FnOnce(&RepositoryView) -> T) -> T {
        self.repository().read_with(&*self.cx, |view, _| read(view))
    }

    fn present(&mut self, selector: String) -> bool {
        support::bounds(self.cx, selector).is_some()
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
            Some(repository) => repository.read_with(&*self.cx, |view, _| {
                format!(
                    "selection checks started {}, selected {:?}",
                    view.selection_checks_started(),
                    view.selected_commit()
                )
            }),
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

    fn repository_load_jobs(&mut self) -> (usize, usize) {
        self.dashboard.read_with(&*self.cx, |dashboard, cx| {
            let jobs = dashboard.jobs().read(cx);
            let active = jobs
                .running()
                .chain(jobs.queued())
                .filter(|job| job.label.as_ref() == JOB_LOADING_REPOSITORY)
                .count();
            let finished = jobs
                .finished()
                .iter()
                .filter(|job| job.label.as_ref() == JOB_LOADING_REPOSITORY)
                .count();
            (active, finished)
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
                assert_eq!(&mounted.observe(retained), retained_state);
                ready(mounted)
            },
            what,
        );
    }

    fn scroll_by(&mut self, pixels: f32) {
        let list = support::bounds(self.cx, GRAPH_LIST_SELECTOR.to_owned()).expect("graph list");
        self.cx.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(pixels))),
            ..ScrollEvent::default()
        });
        self.redraw();
    }

    fn scroll_to_row(&mut self, row: usize) {
        let current = f32::from(self.observe(RepositoryView::graph_scroll_offset));
        self.scroll_by(-(row as f32) * COMMIT_ROW_HEIGHT_PX - current);
    }

    fn history_failures(&mut self) -> Vec<String> {
        let entries = self.messages.read_with(&*self.cx, |messages, _| messages.entries().to_vec());
        entries
            .into_iter()
            .filter(|entry| entry.summary.as_ref() == HISTORY_LOAD_FAILED)
            .map(|entry| format!("{:?}", entry.detail))
            .collect()
    }

    pub(crate) fn select(&mut self, sha: &str) {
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

    fn select_after_scrolling(&mut self, sha: &str) {
        self.wait_until(
            |mounted| mounted.present(GRAPH_LIST_SELECTOR.to_owned()),
            "graph list never mounted",
        );
        self.scroll_by(SCROLL_PIXELS);
        self.select(sha);
    }

    pub(crate) fn first_page(&mut self) {
        self.wait_until(
            |mounted| mounted.observe(RepositoryView::graph_len) > 0,
            "first history page never loaded",
        );
        assert!(self.observe(RepositoryView::graph_len) < PAGED_COMMITS);
    }

    fn scroll_past_first_page(&mut self) {
        self.first_page();
        self.wait_until(
            |mounted| {
                mounted.scroll_by(SCROLL_TO_END_PIXELS);
                mounted.observe(RepositoryView::graph_len) == PAGED_COMMITS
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
    let messages_for_shell = messages.clone();
    cx.update(gpui_component::init);
    let (shell, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, messages_for_shell, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    let mut mounted = Mounted { dashboard, shell, messages, cx: window_cx };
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
fn opening_a_repository_loads_it_once() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
    let repository = root.path().join("repository");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.wait_until(
        |mounted| {
            let (active, finished) = mounted.repository_load_jobs();
            active == 0 && finished > 0
        },
        "opening load never finished",
    );
    for _ in 0..SETTLE_POLLS {
        sleep(WATCH_REFRESH_MAX_WAIT);
        mounted.redraw();
    }
    let (active, finished) = mounted.repository_load_jobs();
    let loads = active + finished;
    assert_eq!(loads, 1);
}

#[test]
fn a_file_change_refreshes_the_working_count_and_keeps_the_selection() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
    let repository = root.path().join("repository");
    let selected = revision(&repository, SELECTED_REVISION);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.select_after_scrolling(&selected);
    let before = mounted.observe(retained);
    let changes = mounted.observe(RepositoryView::working_changes);
    let rows = mounted.observe(RepositoryView::graph_len);
    assert_eq!(before.selected.as_deref(), Some(selected.as_str()));
    assert!(before.scroll < px(0.0));
    assert!(!before.diff.is_empty());
    assert_eq!(rows, HISTORY_COMMITS);
    std::fs::write(repository.join(ADDED_FILE), "new\n").expect("write");
    mounted.wait_retaining(
        |mounted| mounted.observe(RepositoryView::working_changes) > changes,
        &before,
        "working count never rose",
    );
    assert_eq!(mounted.observe(RepositoryView::graph_len), rows);
}

#[test]
fn moving_a_branch_updates_its_label_without_resetting_the_selection() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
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
    mounted.wait_retaining(
        |mounted| !mounted.present(chip.clone()),
        &before,
        "ref label never moved",
    );
    assert_eq!(mounted.observe(retained), before);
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
    assert_eq!(mounted.observe(|view| view.detail_sha().map(str::to_owned)), None);
    assert!(mounted.observe(RepositoryView::diff_paths).is_empty());
    assert!(mounted.observe(RepositoryView::selection_checks_started) >= 1);
    let failures = mounted.history_failures();
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn a_file_change_keeps_the_scroll_anchor_past_the_first_page() {
    let (root, tokio) = fixture(PAGED_COMMITS);
    let repository = root.path().join("repository");
    let selected = revision(&repository, &format!("HEAD~{PAGED_SELECTION_DEPTH}"));
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.scroll_past_first_page();
    mounted.select(&selected);
    let before = mounted.observe(retained);
    let changes = mounted.observe(RepositoryView::working_changes);
    assert!(f32::from(before.scroll) <= -(PAGE_COMMITS as f32) * COMMIT_ROW_HEIGHT_PX);
    std::fs::write(repository.join(ADDED_FILE), "new\n").expect("write");
    mounted.wait_retaining(
        |mounted| mounted.observe(RepositoryView::working_changes) > changes,
        &before,
        "working count never rose",
    );
    assert_eq!(mounted.observe(RepositoryView::graph_len), PAGED_COMMITS);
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
    let before = mounted.observe(retained);
    git(&repository, &["commit", "--allow-empty", "--quiet", "-m", "tip"]);
    mounted.wait_until(
        |mounted| mounted.observe(RepositoryView::graph_len) == PAGED_COMMITS + 1,
        "history never reloaded",
    );
    let after = mounted.observe(retained);
    assert_eq!(after.selected, before.selected);
    assert_eq!(after.detail, before.detail);
    assert_eq!(after.diff, before.diff);
    let shifted = f32::from(before.scroll) - COMMIT_ROW_HEIGHT_PX;
    assert!((f32::from(after.scroll) - shifted).abs() < SCROLL_TOLERANCE_PIXELS);
}

#[test]
fn a_commit_on_a_detached_head_reloads_the_graph() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
    let repository = root.path().join("repository");
    git(&repository, &["checkout", "--quiet", "--detach"]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.wait_until(
        |mounted| mounted.observe(RepositoryView::graph_len) == HISTORY_COMMITS,
        "history never loaded",
    );
    git(&repository, &["commit", "--allow-empty", "--quiet", "-m", "detached"]);
    mounted.wait_until(
        |mounted| mounted.observe(RepositoryView::graph_len) == HISTORY_COMMITS + 1,
        "detached head commit never appeared",
    );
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
    mounted.wait_until(
        |mounted| mounted.observe(RepositoryView::graph_len) == HISTORY_COMMITS,
        "history never loaded",
    );
    git(&linked, &["commit", "--allow-empty", "--quiet", "-m", "linked"]);
    mounted.wait_until(
        |mounted| mounted.observe(RepositoryView::graph_len) == HISTORY_COMMITS + 1,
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
