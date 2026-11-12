use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::element_ids::{GRAPH_LIST_SELECTOR, commit_row_selector, ref_row_selector};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use shared_types::durable::DEFAULT_GRAPH_PAGE_SIZE;
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

mod click_support;
mod support;

const NULL_DEVICE: &str = "/dev/null";
const READY_POLLS: usize = 1200;
const READY_POLL_INTERVAL: Duration = Duration::from_millis(25);
const FIRST_PAGES: usize = 3;
const TRUNK_COMMITS: usize = FIRST_PAGES * DEFAULT_GRAPH_PAGE_SIZE as usize + 100;
const BRANCHES: [&str; 3] = ["feature-a", "feature-b", "feature-c"];
const TARGET_BRANCH: &str = "feature-b";
const BASE_TIMESTAMP: u64 = 1_000_000_000;
const TRUNK_TIMESTAMP: u64 = 1_500_000_000;
const IDENTITY: &str = "Ada <ada@example.com>";

fn git(directory: &Path, args: &[&str]) -> String {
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
    String::from_utf8(output.stdout).expect("utf8").trim().to_owned()
}

fn commit_record(reference: &str, timestamp: u64, message: &str, parent: Option<&str>) -> String {
    let from = parent.map(|mark| format!("from {mark}\n")).unwrap_or_default();
    format!(
        "commit refs/heads/{reference}\ncommitter {IDENTITY} {timestamp} +0000\ndata {}\n{message}\n{from}\n",
        message.len() + 1
    )
}

fn history_stream() -> String {
    let mut stream = String::from("commit refs/heads/main\nmark :1\n");
    stream.push_str(&format!("committer {IDENTITY} {BASE_TIMESTAMP} +0000\ndata 5\nbase\n\n"));
    for (index, branch) in BRANCHES.iter().enumerate() {
        let timestamp = BASE_TIMESTAMP + 1 + index as u64;
        stream.push_str(&commit_record(branch, timestamp, branch, Some(":1")));
    }
    for index in 0..TRUNK_COMMITS {
        let timestamp = TRUNK_TIMESTAMP + index as u64;
        stream.push_str(&commit_record("main", timestamp, &format!("trunk {index}"), None));
    }
    stream
}

fn paged_history() -> (tempfile::TempDir, Runtime) {
    let root = tempfile::tempdir().expect("directory");
    let repository = root.path().join("repository");
    git(root.path(), &["init", "--quiet", "--initial-branch=main", "repository"]);
    let mut importer = Command::new("git")
        .args(["fast-import", "--quiet"])
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_CONFIG_SYSTEM", NULL_DEVICE)
        .current_dir(&repository)
        .stdin(Stdio::piped())
        .spawn()
        .expect("fast-import");
    importer
        .stdin
        .take()
        .expect("fast-import stdin")
        .write_all(history_stream().as_bytes())
        .expect("history stream");
    assert!(importer.wait().expect("fast-import exit").success());
    git(&repository, &["reset", "--quiet", "--hard", "main"]);
    (root, Runtime::new().expect("tokio runtime"))
}

struct Mounted<'a> {
    shell: Entity<AppShell>,
    messages: Entity<MessageCentre>,
    cx: &'a mut VisualTestContext,
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        support::redraw(self.cx);
    }

    fn selected(&mut self) -> Option<String> {
        self.shell.read_with(&*self.cx, |shell, cx| {
            shell
                .repository_view()
                .and_then(|view| view.read(cx).selected_commit().map(str::to_owned))
        })
    }

    fn message_count(&self) -> usize {
        self.messages.read_with(&*self.cx, |messages, _| messages.entries().len())
    }

    fn ref_id(&mut self, label: &str) -> String {
        self.shell.read_with(&*self.cx, |shell, cx| {
            shell
                .repository_view()
                .and_then(|view| {
                    view.read(cx).palette_refs().into_iter().find(|row| row.label == label)
                })
                .map(|row| row.id)
                .expect("ref row")
        })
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
    let shell_messages = messages.clone();
    let (shell, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, shell_messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    let mut mounted = Mounted { shell, messages, cx: window_cx };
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

#[test]
fn clicking_a_ref_beyond_the_first_window_selects_and_scrolls_to_its_commit() {
    let mut cx = TestAppContext::single();
    let (root, tokio) = paged_history();
    let repository = root.path().join("repository");
    let population: usize =
        git(&repository, &["rev-list", "--all", "--count"]).parse().expect("commit count");
    assert!(
        population > FIRST_PAGES * DEFAULT_GRAPH_PAGE_SIZE as usize,
        "fixture holds {population} commits, needs more than {FIRST_PAGES} pages"
    );
    let branches = git(&repository, &["for-each-ref", "--format=%(refname:short)", "refs/heads"]);
    assert_eq!(branches.lines().count(), BRANCHES.len() + 1, "main plus {BRANCHES:?}");
    let tip = git(&repository, &["rev-parse", TARGET_BRANCH]);
    let order = git(&repository, &["rev-list", "--date-order", "--all"]);
    let position = order.lines().position(|sha| sha == tip).expect("tip in history");
    assert!(
        position >= DEFAULT_GRAPH_PAGE_SIZE as usize,
        "tip sits at row {position}, inside the first window"
    );
    let data = tempfile::tempdir().expect("data");
    let mut mounted = mount(&mut cx, &tokio, data.path(), &repository);
    let id = mounted.ref_id(TARGET_BRANCH);
    click_support::click(mounted.cx, ref_row_selector(&id));
    let mut selected = None;
    for _ in 0..READY_POLLS {
        mounted.redraw();
        selected = mounted.selected();
        if selected.as_deref() == Some(tip.as_str()) {
            break;
        }
        sleep(READY_POLL_INTERVAL);
    }
    assert_eq!(selected.as_deref(), Some(tip.as_str()));
    mounted.redraw();
    let list = support::bounds(mounted.cx, GRAPH_LIST_SELECTOR.to_owned()).expect("graph list");
    let row = support::bounds(mounted.cx, commit_row_selector(&tip)).expect("revealed row");
    assert!(
        list.contains(&row.center()),
        "row at {:?} is outside the list at {:?}",
        row.center(),
        list
    );
    assert_eq!(mounted.message_count(), 0);
}
