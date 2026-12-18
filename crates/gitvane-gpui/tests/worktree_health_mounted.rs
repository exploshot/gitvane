use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::yield_now;
use std::time::{Duration, Instant};

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::element_ids::{
    uncommitted_counts_selector, uncommitted_current_selector, uncommitted_name_selector,
    uncommitted_open_selector, uncommitted_row_selector, uncommitted_unavailable_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::WorktreeFailure;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{
    AppContext, BackgroundExecutor, Entity, SharedString, TestAppContext, VisualTestContext,
};
use providers::transport::SpendCaller;
use shared_errors::Error;
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

use crate::support;

const NULL_DEVICE: &str = "/dev/null";
const WAIT_DEADLINE: Duration = Duration::from_secs(20);
const WATCH_SETTLE: Duration = Duration::from_millis(100);
const TRACKED_FILES: [&str; 2] = ["alpha.txt", "beta.txt"];
const LINKED_DIRECTORY: &str = "linked";
const REFRESHES: usize = 12;
const CLOCK_STEP: Duration = Duration::from_secs(120);
const REPOSITORY_LABEL: &str = "repository";
const INJECTED_DETAIL: &str = "injected inspection failure";
const INJECTED_OPERATION: &str = "status";
const INDEX_FILE: &str = "index";
const ADMIN_DIRECTORY: &str = ".git/worktrees";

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
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    executor: BackgroundExecutor,
    key: String,
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        support::redraw(self.cx);
    }

    fn tick(&mut self) {
        self.executor.advance_clock(CLOCK_STEP);
        self.redraw();
        yield_now();
    }

    fn wait_until(&mut self, what: &str, mut condition: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + WAIT_DEADLINE;
        while Instant::now() < deadline {
            self.tick();
            if condition(self) {
                return;
            }
        }
        let observed = self.observed();
        panic!("{what} did not hold within {WAIT_DEADLINE:?}\n{observed}");
    }

    fn wait_refreshing(
        &mut self,
        what: &str,
        main: &Path,
        mut condition: impl FnMut(&mut Self) -> bool,
    ) {
        let mut nudges = 0usize;
        let mut last = Instant::now();
        self.wait_until(what, |mounted| {
            if condition(mounted) {
                return true;
            }
            if last.elapsed() >= WATCH_SETTLE {
                fs::write(main.join(format!("nudge-{nudges}.txt")), "tick\n").expect("nudge file");
                nudges += 1;
                last = Instant::now();
            }
            false
        });
    }

    fn observed(&mut self) -> String {
        let entries = self.messages.read_with(self.cx, |messages, _| {
            messages
                .entries()
                .iter()
                .map(|entry| {
                    format!("  id={} key={:?} summary={}", entry.id, entry.key, entry.summary)
                })
                .collect::<Vec<_>>()
        });
        let selectors = [
            uncommitted_row_selector(&self.key),
            uncommitted_counts_selector(&self.key),
            uncommitted_unavailable_selector(&self.key),
            uncommitted_name_selector(&self.key),
            uncommitted_current_selector(&self.key),
            uncommitted_open_selector(&self.key),
        ];
        let mounted = selectors
            .into_iter()
            .map(|selector| format!("  {selector} mounted={}", self.present(&selector)))
            .collect::<Vec<_>>();
        format!(
            "entries={}\n{}\nselectors:\n{}",
            entries.len(),
            entries.join("\n"),
            mounted.join("\n")
        )
    }

    fn started(&mut self) -> u64 {
        self.jobs.read_with(self.cx, |jobs, _| jobs.started_count())
    }

    fn toasts(&mut self) -> usize {
        self.messages.read_with(self.cx, |messages, _| messages.toast_summaries().len())
    }

    fn entry_ids(&mut self) -> Vec<u64> {
        self.messages
            .read_with(self.cx, |messages, _| messages.entries().iter().map(|e| e.id).collect())
    }

    fn present(&mut self, selector: &str) -> bool {
        support::bounds(self.cx, selector.to_owned()).is_some()
    }

    fn wait_for(&mut self, selector: &str) {
        self.wait_until(selector, |mounted| mounted.present(selector));
    }

    fn entries(&mut self) -> usize {
        self.messages.read_with(self.cx, |messages, _| messages.entries().len())
    }

    fn wait_for_entries(&mut self, expected: usize) {
        self.wait_until(&format!("message entries == {expected}"), |mounted| {
            mounted.entries() == expected
        });
    }

    fn refresh_watch(&mut self, main: &Path) -> u64 {
        let before = self.started();
        for round in 0..REFRESHES {
            fs::write(main.join(format!("refresh-{round}.txt")), "tick\n").expect("refresh file");
            let settled = Instant::now() + WATCH_SETTLE;
            while Instant::now() < settled {
                self.redraw();
                yield_now();
            }
        }
        self.started() - before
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
    let environment = Arc::new(
        ProviderEnvironment::from_store(session.store(), SpendCaller::ManualRefresh)
            .expect("provider environment"),
    );
    let cache = Arc::new(store::open_gui_cache_store(&data).expect("cache store"));
    let runtime = RepositoryRuntime::new(fixture.tokio.handle().clone(), Arc::clone(&session))
        .with_providers(environment, cache, data.to_path_buf());
    let dashboard_runtime = DashboardRuntime::from_session(fixture.tokio.handle().clone(), session);
    let executor = cx.executor();
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let jobs = dashboard.read_with(cx, |dashboard, _| dashboard.jobs().clone());
    let shell_dashboard = dashboard.clone();
    let retained = messages.clone();
    let shell_messages = messages;
    cx.update(gpui_component::init);
    let (_, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, shell_messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    let key = fixture.linked.to_string_lossy().into_owned();
    Mounted { cx: window_cx, messages: retained, jobs, executor, key }
}

fn linked_index(fixture: &Fixture) -> PathBuf {
    fixture.main.join(ADMIN_DIRECTORY).join(LINKED_DIRECTORY).join(INDEX_FILE)
}

fn linked_key(fixture: &Fixture) -> String {
    fixture.linked.to_string_lossy().into_owned()
}

#[test]
fn an_unreadable_linked_worktree_yields_one_entry_and_an_unavailable_row_then_heals() {
    let fixture = fixture();
    let key = linked_key(&fixture);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&uncommitted_counts_selector(&key));
    assert_eq!(mounted.entries(), 0);

    let index = linked_index(&fixture);
    let intact = fs::read(&index).expect("linked index");
    assert!(!intact.is_empty());
    fs::write(&index, b"corrupt").expect("corrupted index");

    let unavailable = uncommitted_unavailable_selector(&key);
    mounted
        .wait_refreshing("unavailable row", &fixture.main, |mounted| mounted.present(&unavailable));
    mounted.wait_for_entries(1);
    assert!(!mounted.present(&uncommitted_counts_selector(&key)));
    assert!(mounted.present(&uncommitted_row_selector(&key)));
    let later = mounted.refresh_watch(&fixture.main);
    assert!(later > 0);
    assert_eq!(mounted.entries(), 1);

    fs::write(&index, &intact).expect("restored index");
    mounted.wait_for(&uncommitted_counts_selector(&key));
    mounted.wait_for_entries(0);
    assert!(!mounted.present(&uncommitted_unavailable_selector(&key)));
}

#[test]
fn a_removed_linked_worktree_loses_its_row_and_leaves_no_entry() {
    let fixture = fixture();
    let key = linked_key(&fixture);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&uncommitted_counts_selector(&key));
    let index = linked_index(&fixture);
    let intact = fs::read(&index).expect("linked index");
    assert!(!intact.is_empty());
    fs::write(&index, b"corrupt").expect("corrupted index");
    let unavailable = uncommitted_unavailable_selector(&key);
    mounted
        .wait_refreshing("unavailable row", &fixture.main, |mounted| mounted.present(&unavailable));
    mounted.wait_for_entries(1);

    fs::remove_dir_all(&fixture.linked).expect("removed linked worktree");
    let row = uncommitted_row_selector(&key);
    mounted.wait_refreshing("row removed", &fixture.main, |mounted| !mounted.present(&row));
    mounted.wait_for_entries(0);
    assert!(!mounted.present(&uncommitted_unavailable_selector(&key)));
    assert!(fixture.main.exists());
}

#[test]
fn a_dismissed_entry_stays_dismissed_across_retries_and_heals_without_a_new_toast() {
    let fixture = fixture();
    let key = linked_key(&fixture);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&uncommitted_counts_selector(&key));
    let index = linked_index(&fixture);
    let intact = fs::read(&index).expect("linked index");
    assert!(!intact.is_empty());
    fs::write(&index, b"corrupt").expect("corrupted index");
    mounted.wait_refreshing("one entry", &fixture.main, |mounted| mounted.entries() == 1);
    let ids = mounted.entry_ids();
    assert_eq!(ids.len(), 1);
    mounted.messages.update(mounted.cx, |messages, cx| messages.dismiss_entries(&ids, cx));
    let toasts_before = mounted.toasts();

    let before = mounted.started();
    mounted.wait_until("a retry read", |mounted| mounted.started() > before);
    assert_eq!(mounted.entries(), 0);
    assert_eq!(mounted.toasts(), toasts_before);
    assert!(mounted.present(&uncommitted_unavailable_selector(&key)));

    fs::write(&index, &intact).expect("restored index");
    mounted.wait_for(&uncommitted_counts_selector(&key));
    assert_eq!(mounted.entries(), 0);
}

#[test]
fn an_entry_left_by_an_inspection_failure_is_removed_by_the_next_successful_read() {
    let fixture = fixture();
    let key = linked_key(&fixture);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &fixture);
    mounted.wait_for(&uncommitted_counts_selector(&key));
    let error = Error::Git { operation: INJECTED_OPERATION, detail: INJECTED_DETAIL.to_owned() };
    let failure = WorktreeFailure::classify(&error);
    assert!(matches!(failure, WorktreeFailure::Unreadable { .. }));
    mounted.messages.update(mounted.cx, |messages, cx| {
        messages.report_worktree_status(SharedString::from(REPOSITORY_LABEL), &key, &failure, cx)
    });
    assert_eq!(mounted.entries(), 1);

    let reads = mounted.refresh_watch(&fixture.main);
    assert!(reads > 0);
    mounted.wait_for_entries(0);
    assert!(mounted.present(&uncommitted_counts_selector(&key)));
}
