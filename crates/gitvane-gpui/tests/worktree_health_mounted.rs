use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::element_ids::{
    uncommitted_counts_selector, uncommitted_row_selector, uncommitted_unavailable_selector,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

mod support;

const NULL_DEVICE: &str = "/dev/null";
const POLLS: usize = 400;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const TRACKED_FILES: [&str; 2] = ["alpha.txt", "beta.txt"];
const LINKED_DIRECTORY: &str = "linked";
const REFRESHES: usize = 12;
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

    fn wait_until_absent(&mut self, selector: &str) {
        for _ in 0..POLLS {
            self.redraw();
            if !self.present(selector) {
                return;
            }
            sleep(POLL_INTERVAL);
        }
        panic!("{selector} never disappeared");
    }

    fn entries(&mut self) -> usize {
        self.messages.read_with(self.cx, |messages, _| messages.entries().len())
    }

    fn wait_for_entries(&mut self, expected: usize) {
        for _ in 0..POLLS {
            self.redraw();
            if self.entries() == expected {
                return;
            }
            sleep(POLL_INTERVAL);
        }
        panic!("message entries never reached {expected}, now {}", self.entries());
    }

    fn refresh_watch(&mut self, main: &Path) -> usize {
        for round in 0..REFRESHES {
            fs::write(main.join(format!("refresh-{round}.txt")), "tick\n").expect("refresh file");
            for _ in 0..4 {
                self.redraw();
                sleep(POLL_INTERVAL);
            }
        }
        REFRESHES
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
    let retained = messages.clone();
    let shell_messages = messages;
    let (_, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, shell_messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    Mounted { cx: window_cx, messages: retained }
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

    let refreshes = mounted.refresh_watch(&fixture.main);
    assert!(refreshes >= REFRESHES);
    mounted.wait_for(&uncommitted_unavailable_selector(&key));
    mounted.wait_for_entries(1);
    assert!(!mounted.present(&uncommitted_counts_selector(&key)));
    assert!(mounted.present(&uncommitted_row_selector(&key)));
    let later = mounted.refresh_watch(&fixture.main);
    assert!(later >= REFRESHES);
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
    mounted.refresh_watch(&fixture.main);
    mounted.wait_for(&uncommitted_unavailable_selector(&key));
    mounted.wait_for_entries(1);

    fs::remove_dir_all(&fixture.linked).expect("removed linked worktree");
    mounted.refresh_watch(&fixture.main);
    mounted.wait_until_absent(&uncommitted_row_selector(&key));
    mounted.wait_for_entries(0);
    assert!(!mounted.present(&uncommitted_unavailable_selector(&key)));
    assert!(fixture.main.exists());
}
