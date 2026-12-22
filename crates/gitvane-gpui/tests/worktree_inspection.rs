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
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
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
    shell: Entity<AppShell>,
    runtime: RepositoryRuntime,
    messages: Entity<MessageCentre>,
    jobs: Entity<gitvane_gpui::jobs::BackgroundJobs>,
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

    fn wait_for_job(&mut self, label: &str) -> gitvane_gpui::jobs::JobOutcome {
        for _ in 0..POLLS {
            self.redraw();
            if let Some(outcome) = self.jobs.read_with(&*self.cx, |jobs, _| {
                jobs.finished()
                    .iter()
                    .find(|job| job.label.as_ref() == label)
                    .map(|job| job.outcome)
            }) {
                return outcome;
            }
            sleep(POLL_INTERVAL);
        }
        panic!("{label} never finished");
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
    let mounted_runtime = runtime.clone();
    let shell_messages = messages.clone();
    let (shell, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, shell_messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    let jobs = dashboard.read_with(&*window_cx, |dashboard, _| dashboard.jobs().clone());
    Mounted { shell, runtime: mounted_runtime, messages, jobs, cx: window_cx }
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
    let paths = mounted.shell.read_with(&*mounted.cx, |shell, cx| {
        shell.repository_view().expect("repository").read(cx).diff_paths()
    });
    assert_eq!(paths, [TRACKED_FILES[0]]);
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
    let rows = mounted.shell.read_with(&*mounted.cx, |shell, cx| {
        let view = shell.repository_view().expect("repository").read(cx);
        view.graph_display_rows(0..usize::MAX)
    });
    assert!(!rows.is_empty());
    let counts = rows
        .iter()
        .find_map(|row| match row {
            gitvane_gpui::model::GraphRow::Wip { worktree, .. }
                if worktree.path == fixture.linked.to_string_lossy() =>
            {
                Some(worktree.readout)
            }
            _ => None,
        })
        .expect("linked WIP row");
    let gitvane_gpui::model::WorktreeReadout::Counts(counts) = counts else {
        panic!("linked worktree unavailable");
    };
    assert_eq!(counts.total(), TRACKED_FILES.len() + 1);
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

#[test]
fn a_mutation_failure_from_an_old_inspection_does_not_refresh_or_notify_the_new_one() {
    let fixture = fixture();
    let second = fixture.root.path().join("second");
    git(
        &fixture.main,
        &["worktree", "add", "--quiet", "-b", "second", second.to_str().expect("path")],
    );
    fs::write(second.join(TRACKED_FILES[1]), "second worktree\n").expect("second file");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&linked_row(&fixture));
    mounted.click(&linked_row(&fixture));
    mounted.wait_for(&working_row_selector(1));
    mounted.click(&working_row_selector(0));
    let (held_tx, held_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let holding = fixture.tokio.spawn(mounted.runtime.with_repository_lease(
        fixture.linked.clone(),
        move || async move {
            held_tx.send(()).expect("held");
            release_rx.await.expect("release");
            Ok(())
        },
    ));
    fixture.tokio.block_on(held_rx).expect("lease acquired");
    let lock =
        git(&fixture.linked, &["rev-parse", "--path-format=absolute", "--git-path", "index.lock"]);
    fs::write(lock, "locked").expect("block staging");
    let first_job = mounted.jobs.read_with(&*mounted.cx, |jobs, _| jobs.started_count());
    let view = mounted
        .shell
        .read_with(&*mounted.cx, |shell, _| shell.repository_view().cloned())
        .expect("view");
    view.update(mounted.cx, |view, cx| {
        view.shortcut(gitvane_gpui::model::RepositoryShortcut::Stage, cx)
    });
    mounted.redraw();
    mounted.click(&uncommitted_row_selector(&second.to_string_lossy()));
    mounted.wait_for(&working_row_selector(0));
    mounted.click(&working_row_selector(0));
    mounted.wait_for(DIFF_HUNK_SELECTOR);
    assert_eq!(view.read_with(&*mounted.cx, |view, _| view.diff_paths()), [TRACKED_FILES[1]]);
    release_tx.send(()).expect("release lease");
    fixture.tokio.block_on(holding).expect("lease task").expect("held lease");
    for _ in 0..POLLS {
        mounted.redraw();
        if mounted.jobs.read_with(&*mounted.cx, |jobs, _| {
            jobs.finished().iter().any(|job| {
                job.id >= first_job
                    && job.label.as_ref() == gitvane_gpui::copy::JOB_STAGING
                    && job.outcome == gitvane_gpui::jobs::JobOutcome::Failed
            })
        }) {
            break;
        }
        sleep(POLL_INTERVAL);
    }
    let failures = mounted.jobs.read_with(&*mounted.cx, |jobs, _| {
        jobs.finished()
            .iter()
            .filter(|job| {
                job.id >= first_job
                    && job.label.as_ref() == gitvane_gpui::copy::JOB_STAGING
                    && job.outcome == gitvane_gpui::jobs::JobOutcome::Failed
            })
            .count()
    });
    assert_eq!(failures, 1);
    assert_eq!(mounted.file_rows(), 1);
    let stale_failures = mounted.messages.read_with(&*mounted.cx, |messages, _| {
        messages
            .entries()
            .iter()
            .filter(|message| message.summary.as_ref() == gitvane_gpui::copy::STAGE_FAILED)
            .count()
    });
    assert_eq!(stale_failures, 0);
}

#[test]
fn a_successful_commit_from_an_old_inspection_resets_the_committed_composer() {
    commit_after_switch(false, false);
}

#[test]
fn commit_and_push_from_an_old_inspection_pushes_the_committed_worktree() {
    commit_after_switch(true, false);
}

#[test]
fn a_failed_commit_from_an_old_inspection_still_reports_the_failure() {
    commit_after_switch(false, true);
}

fn commit_after_switch(push: bool, fail: bool) {
    use gitvane_gpui::jobs::JobOutcome;
    use gitvane_gpui::{copy, element_ids, model::RepositoryShortcut};
    let fixture = fixture();
    git(&fixture.main, &["config", "user.name", "Ada"]);
    git(&fixture.main, &["config", "user.email", "ada@example.com"]);
    let remote = fixture.root.path().join("remote.git");
    git(fixture.root.path(), &["init", "--quiet", "--bare", remote.to_str().expect("remote")]);
    git(&fixture.main, &["remote", "add", "origin", remote.to_str().expect("remote")]);
    let second = fixture.root.path().join("second");
    git(
        &fixture.main,
        &["worktree", "add", "--quiet", "-b", "second", second.to_str().expect("path")],
    );
    fs::write(second.join(TRACKED_FILES[1]), "second worktree\n").expect("second file");
    git(&second, &["add", "."]);
    git(&fixture.linked, &["add", "."]);
    let before = git(&fixture.linked, &["rev-parse", "HEAD"]);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&linked_row(&fixture));
    mounted.click(&linked_row(&fixture));
    mounted.wait_for(&working_row_selector(1));
    let jobs = mounted.jobs.clone();
    crate::repository_mount::wait_until(mounted.cx, "initial reads never settled", |window| {
        jobs.read_with(&*window, |jobs, _| jobs.started_count() > 0 && jobs.active_count() == 0)
    });
    mounted.click(element_ids::COMPOSER_SUMMARY_ID);
    mounted.cx.simulate_input("commit from A");
    mounted.redraw();
    if push {
        mounted.click(element_ids::COMPOSER_OPTIONS_ID);
        mounted.click(element_ids::COMPOSER_PUSH_AFTER_ID);
    }
    let (held_tx, held_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let holding = fixture.tokio.spawn(mounted.runtime.with_repository_lease(
        fixture.linked.clone(),
        move || async move {
            held_tx.send(()).expect("held");
            release_rx.await.expect("release");
            Ok(())
        },
    ));
    fixture.tokio.block_on(held_rx).expect("lease acquired");
    if fail {
        let lock = git(
            &fixture.linked,
            &["rev-parse", "--path-format=absolute", "--git-path", "index.lock"],
        );
        fs::write(lock, "locked").expect("block commit");
    }
    let view = mounted
        .shell
        .read_with(&*mounted.cx, |shell, _| shell.repository_view().cloned())
        .expect("view");
    view.update(mounted.cx, |view, cx| view.shortcut(RepositoryShortcut::Commit, cx));
    mounted.redraw();
    mounted.click(&uncommitted_row_selector(&second.to_string_lossy()));
    mounted.wait_for(&working_row_selector(0));
    mounted.click(&working_row_selector(0));
    mounted.wait_for(DIFF_HUNK_SELECTOR);
    release_tx.send(()).expect("release lease");
    fixture.tokio.block_on(holding).expect("lease task").expect("held lease");
    assert_eq!(
        mounted.wait_for_job(copy::JOB_COMMITTING),
        if fail { JobOutcome::Failed } else { JobOutcome::Finished }
    );
    assert_eq!(mounted.file_rows(), 1);
    assert_eq!(view.read_with(&*mounted.cx, |view, _| view.diff_paths()), [TRACKED_FILES[1]]);
    assert_eq!(git(&second, &["rev-parse", "HEAD"]), before);
    if fail {
        assert_eq!(git(&fixture.linked, &["rev-parse", "HEAD"]), before);
        assert!(mounted.messages.read_with(&*mounted.cx, |messages, _| {
            messages.entries().iter().any(|message| message.summary.as_ref() == copy::COMMIT_FAILED)
        }));
        return;
    }
    let committed = git(&fixture.linked, &["rev-parse", "HEAD"]);
    assert_ne!(committed, before);
    if push {
        assert_eq!(mounted.wait_for_job(copy::JOB_PUSHING), JobOutcome::Finished);
        assert_eq!(git(&remote, &["rev-parse", "refs/heads/linked"]), committed);
        assert_eq!(git(&remote, &["for-each-ref", "--format=%(refname)"]), "refs/heads/linked");
        assert_eq!(mounted.file_rows(), 1);
        assert_eq!(view.read_with(&*mounted.cx, |view, _| view.diff_paths()), [TRACKED_FILES[1]]);
    }
    view.update(mounted.cx, |view, cx| view.shortcut(RepositoryShortcut::Commit, cx));
    mounted.redraw();
    assert!(mounted.messages.read_with(&*mounted.cx, |messages, _| {
        messages
            .entries()
            .iter()
            .any(|message| message.summary.as_ref() == copy::COMPOSER_EMPTY_MESSAGE)
    }));
}

#[test]
fn a_vanished_inspected_worktree_clears_its_file_rows() {
    let fixture = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&linked_row(&fixture));
    mounted.click(&linked_row(&fixture));
    mounted.wait_for(&working_row_selector(1));
    assert_eq!(mounted.file_rows(), TRACKED_FILES.len());
    let displaced = fixture.root.path().join("vanished");
    fs::rename(&fixture.linked, &displaced).expect("move worktree");
    let view = mounted
        .shell
        .read_with(&*mounted.cx, |shell, _| shell.repository_view().cloned())
        .expect("repository");
    view.update(mounted.cx, |view, cx| view.refresh(cx));
    for _ in 0..POLLS {
        mounted.redraw();
        if mounted.file_rows() == 0 {
            break;
        }
        sleep(POLL_INTERVAL);
    }
    assert_eq!(mounted.file_rows(), 0);
    assert_eq!(
        fs::read_to_string(displaced.join(TRACKED_FILES[0])).expect("preserved file"),
        "one\ntwo\n"
    );
}
