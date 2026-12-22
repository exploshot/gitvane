use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{GRAPH_LIST_SELECTOR, commit_row_selector, ref_row_selector};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{
    AppContext, Entity, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px,
};
use providers::transport::SpendCaller;
use shared_types::durable::DEFAULT_GRAPH_PAGE_SIZE;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::history_reveal::open_index;
use workspace_runtime::reads::ReadOperation;

use crate::click_support;
use crate::git_fixture::git;
use crate::support;

const NULL_DEVICE: &str = "/dev/null";
const READY_POLLS: usize = 1200;
const READY_POLL_INTERVAL: Duration = Duration::from_millis(25);
const FIRST_PAGES: usize = 3;
const TRUNK_COMMITS: usize = FIRST_PAGES * DEFAULT_GRAPH_PAGE_SIZE as usize + 100;
const BRANCHES: [&str; 3] = ["feature-a", "feature-b", "feature-c"];
const TARGET_BRANCH: &str = "feature-b";
const TARGET_TAG: &str = "release-1";
const TAGGED_BRANCH: &str = "feature-a";
const LINKED_WORKTREE_BRANCH: &str = "feature-c";
const LINKED_WORKTREE_DIRECTORY: &str = "linked";
const BRANCH_ID_PREFIX: &str = "branch:";
const TAG_ID_PREFIX: &str = "tag:";
const SCROLL_PIXELS: f32 = 400_000.0;
const BASE_TIMESTAMP: u64 = 1_000_000_000;
const TRUNK_TIMESTAMP: u64 = 1_500_000_000;
const IDENTITY: &str = "Ada <ada@example.com>";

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

fn imported_history(stream: &str) -> (tempfile::TempDir, Runtime) {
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
        .write_all(stream.as_bytes())
        .expect("history stream");
    assert!(importer.wait().expect("fast-import exit").success());
    git(&repository, &["reset", "--quiet", "--hard", "main"]);
    (root, Runtime::new().expect("tokio runtime"))
}

fn paged_history() -> (tempfile::TempDir, Runtime) {
    let (root, tokio) = imported_history(&history_stream());
    let repository = root.path().join("repository");
    git(&repository, &["tag", TARGET_TAG, TAGGED_BRANCH]);
    let linked = root.path().join(LINKED_WORKTREE_DIRECTORY);
    git(
        &repository,
        &["worktree", "add", "--detach", linked.to_str().expect("path"), LINKED_WORKTREE_BRANCH],
    );
    (root, tokio)
}

struct Mounted<'a> {
    shell: Entity<AppShell>,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
    cx: &'a mut VisualTestContext,
}

impl Mounted<'_> {
    fn active_jobs(&mut self) -> usize {
        self.jobs.read_with(&*self.cx, |jobs, _| jobs.active_count())
    }

    fn started_jobs(&mut self) -> u64 {
        self.jobs.read_with(&*self.cx, |jobs, _| jobs.started_count())
    }

    fn finished_since(&mut self, label: &str, first_id: u64) -> bool {
        self.jobs.read_with(&*self.cx, |jobs, _| {
            jobs.finished().iter().any(|job| job.label.as_ref() == label && job.id >= first_id)
        })
    }

    fn settled(&mut self) -> bool {
        let history_settled = self.shell.read_with(&*self.cx, |shell, cx| {
            shell.repository_view().is_some_and(|view| view.read(cx).history_settled())
        });
        history_settled && self.active_jobs() == 0
    }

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

    fn ref_id(&mut self, prefix: &str, label: &str) -> String {
        self.wait_until(
            |mounted| mounted.has_ref(prefix, label),
            &format!("{label} never appeared in the ref list"),
        );
        self.shell.read_with(&*self.cx, |shell, cx| {
            shell
                .repository_view()
                .and_then(|view| {
                    view.read(cx)
                        .palette_refs()
                        .into_iter()
                        .find(|row| row.label == label && row.id.starts_with(prefix))
                })
                .map(|row| row.id)
                .expect("ref row")
        })
    }

    fn wait_until(&mut self, ready: impl Fn(&mut Self) -> bool, what: &str) {
        for _ in 0..READY_POLLS {
            self.redraw();
            if ready(self) {
                return;
            }
            sleep(READY_POLL_INTERVAL);
        }
        let diagnostic = self.diagnostic();
        panic!("{what}\n{diagnostic}");
    }

    fn diagnostic(&mut self) -> String {
        let messages = self.messages.read_with(&*self.cx, |messages, _| {
            messages
                .entries()
                .iter()
                .map(|message| {
                    format!("  [{:?}] {} | {:?}", message.severity, message.summary, message.detail)
                })
                .collect::<Vec<_>>()
        });
        let jobs = self.jobs.read_with(&*self.cx, |jobs, _| {
            jobs.running()
                .chain(jobs.queued())
                .map(|job| format!("  {} {:?}", job.label, job.stage))
                .collect::<Vec<_>>()
        });
        let view = self.shell.read_with(&*self.cx, |shell, cx| {
            shell.repository_view().map(|view| view.read(cx).reveal_diagnostic())
        });
        format!(
            "view: {}\nmessages ({}):\n{}\njobs ({}):\n{}",
            view.unwrap_or_else(|| "no repository view".to_owned()),
            messages.len(),
            messages.join("\n"),
            jobs.len(),
            jobs.join("\n"),
        )
    }

    fn has_ref(&mut self, prefix: &str, label: &str) -> bool {
        self.shell.read_with(&*self.cx, |shell, cx| {
            shell.repository_view().is_some_and(|view| {
                view.read(cx)
                    .palette_refs()
                    .iter()
                    .any(|row| row.label == label && row.id.starts_with(prefix))
            })
        })
    }

    fn reveal_lands(&mut self, sha: &str, what: &str) {
        let expected = Some(sha.to_owned());
        self.wait_until(
            |mounted| mounted.selected() == expected,
            &format!("{what}: never selected"),
        );
        self.wait_until(
            |mounted| mounted.visible(sha),
            &format!("{what}: selected but not visible"),
        );
    }

    fn scroll(&mut self, pixels: f32) {
        let list = support::bounds(self.cx, GRAPH_LIST_SELECTOR.to_owned()).expect("graph list");
        self.cx.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(pixels))),
            ..ScrollEvent::default()
        });
        self.redraw();
    }

    fn visible(&mut self, sha: &str) -> bool {
        let list = support::bounds(self.cx, GRAPH_LIST_SELECTOR.to_owned()).expect("graph list");
        support::bounds(self.cx, commit_row_selector(sha))
            .is_some_and(|row| list.contains(&row.center()))
    }

    fn scroll_until_visible(&mut self, sha: &str, pixels: f32) {
        self.wait_until(
            |mounted| {
                mounted.scroll(pixels);
                mounted.visible(sha)
            },
            &format!("{sha} never became visible by scrolling"),
        );
    }
}

fn index_position(
    tokio: &Runtime,
    session: &DashboardSession,
    repository: &Path,
    sha: &str,
) -> u64 {
    let read = |operation| session.read(repository.to_path_buf(), operation);
    tokio.block_on(async {
        let snapshot = open_index(&read, None).await.expect("index snapshot");
        for _ in 0..READY_POLLS {
            let position = read(ReadOperation::CommitPosition {
                snapshot: snapshot.clone(),
                sha: sha.to_owned(),
            })
            .await
            .expect("position")
            .into_commit_position()
            .expect("position result");
            if let Some(position) = position {
                return position;
            }
            tokio::time::sleep(READY_POLL_INTERVAL).await;
        }
        panic!("{sha} never reached the index");
    })
}

fn open_session(tokio: &Runtime, data: &Path) -> Arc<DashboardSession> {
    let store = Arc::new(store::open_app_sql_store(data).expect("app store"));
    crate::support::open_session(tokio, store)
}

fn mount<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    session: Arc<DashboardSession>,
    data: &Path,
    repository: &Path,
) -> Mounted<'a> {
    let database = session.store();
    let environment = Arc::new(
        ProviderEnvironment::from_store(Arc::clone(&database), SpendCaller::ManualRefresh)
            .expect("provider environment"),
    );
    let cache = Arc::new(store::open_gui_cache_store(data).expect("cache store"));
    let canonical =
        tokio.block_on(session.open_repository(repository.to_path_buf())).expect("canonical");
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session))
        .with_providers(environment, cache, data.to_path_buf())
        .with_dependency_insights(database, data.to_path_buf());
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let shell_messages = messages.clone();
    cx.update(gpui_component::init);
    let (shell, window_cx) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, shell_messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window_cx, |dashboard, cx| dashboard.open_path(canonical, cx));
    let jobs = dashboard.read_with(&*window_cx, |dashboard, _| dashboard.jobs().clone());
    let mut mounted = Mounted { shell, messages, jobs, cx: window_cx };
    for _ in 0..READY_POLLS {
        mounted.redraw();
        let ready = mounted.shell.read_with(&*mounted.cx, |shell, cx| {
            shell.repository_view().is_some_and(|view| !view.read(cx).palette_refs().is_empty())
        });
        if ready && support::bounds(mounted.cx, GRAPH_LIST_SELECTOR.to_owned()).is_some() {
            return mounted;
        }
        sleep(READY_POLL_INTERVAL);
    }
    panic!("repository never became ready");
}

#[test]
fn clicking_any_ref_beyond_the_first_window_reveals_it_and_the_whole_history_stays_reachable() {
    let (root, tokio) = paged_history();
    let mut cx = TestAppContext::single();
    let repository = root.path().join("repository");
    let population: usize =
        git(&repository, &["rev-list", "--all", "--count"]).parse().expect("commit count");
    assert!(population > FIRST_PAGES * DEFAULT_GRAPH_PAGE_SIZE as usize);
    let data = tempfile::tempdir().expect("data");
    let session = open_session(&tokio, data.path());
    let canonical =
        tokio.block_on(session.open_repository(repository.to_path_buf())).expect("canonical");
    let targets = [
        (TARGET_BRANCH, git(&repository, &["rev-parse", TARGET_BRANCH])),
        (TARGET_TAG, git(&repository, &["rev-parse", &format!("{TARGET_TAG}^{{commit}}")])),
    ];
    for (_, sha) in &targets {
        let position = index_position(&tokio, &session, &canonical, sha);
        assert!(
            position >= u64::from(DEFAULT_GRAPH_PAGE_SIZE),
            "{sha} sits at index row {position}, inside the first page"
        );
    }
    let first = git(&repository, &["rev-parse", "main"]);
    let last = git(&repository, &["rev-list", "--max-parents=0", "main"]);
    let mut mounted = mount(&mut cx, &tokio, session, data.path(), &repository);
    let ids = [mounted.ref_id("branch:", TARGET_BRANCH), mounted.ref_id(TAG_ID_PREFIX, TARGET_TAG)];
    assert!(!mounted.visible(&targets[0].1), "target is already inside the first window");
    for (id, (name, sha)) in ids.iter().zip(&targets) {
        click_support::click(mounted.cx, ref_row_selector(id));
        mounted.reveal_lands(sha, name);
        assert!(mounted.visible(sha), "{name} row is outside the list");
    }
    mounted.scroll_until_visible(&first, SCROLL_PIXELS);
    mounted.scroll_until_visible(&last, -SCROLL_PIXELS);
    assert_eq!(mounted.message_count(), 0, "{}", mounted.diagnostic());
}

#[test]
fn a_reveal_never_replaces_a_newer_selection_and_a_newer_reveal_wins_over_a_local_selection() {
    let (root, tokio) = paged_history();
    let mut cx = TestAppContext::single();
    let repository = root.path().join("repository");
    let deep = git(&repository, &["rev-parse", TARGET_BRANCH]);
    let local = git(&repository, &["rev-parse", "main"]);
    assert_ne!(deep, local);
    let data = tempfile::tempdir().expect("data");
    let session = open_session(&tokio, data.path());
    let mut mounted = mount(&mut cx, &tokio, session, data.path(), &repository);
    let id = mounted.ref_id(BRANCH_ID_PREFIX, TARGET_BRANCH);
    mounted.wait_until(Mounted::settled, "the opened repository never settled");
    assert!(mounted.visible(&local), "the local commit is outside the first window");
    assert!(!mounted.visible(&deep), "the deep commit is inside the first window");
    let first_reveal_job = mounted.started_jobs();
    let reference = support::bounds(mounted.cx, ref_row_selector(&id)).expect("ref row");
    let row = support::bounds(mounted.cx, commit_row_selector(&local)).expect("local row");
    mounted.cx.update(|window, cx| {
        for position in [reference.center(), row.center()] {
            window.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position,
                    modifiers: gpui::Modifiers::none(),
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position,
                    modifiers: gpui::Modifiers::none(),
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                }),
                cx,
            );
        }
    });
    assert_eq!(mounted.selected(), Some(local.clone()));
    mounted.wait_until(
        |mounted| mounted.finished_since(copy::JOB_REVEALING_COMMIT, first_reveal_job),
        "the slow reveal never finished",
    );
    mounted.wait_until(|mounted| mounted.active_jobs() == 0, "background jobs never settled");
    assert_eq!(
        mounted.selected(),
        Some(local.clone()),
        "the older reveal replaced the newer local selection"
    );
    click_support::click(mounted.cx, ref_row_selector(&id));
    mounted.reveal_lands(&deep, "a reveal after a local selection");
    assert_eq!(mounted.message_count(), 0, "{}", mounted.diagnostic());
}

#[test]
fn clearing_selection_for_the_composer_supersedes_a_pending_reveal() {
    let (root, tokio) = paged_history();
    let mut cx = TestAppContext::single();
    let repository = root.path().join("repository");
    let data = tempfile::tempdir().expect("data");
    let session = open_session(&tokio, data.path());
    let mut mounted = mount(&mut cx, &tokio, session, data.path(), &repository);
    let id = mounted.ref_id(BRANCH_ID_PREFIX, TARGET_BRANCH);
    let first_job = mounted.started_jobs();
    click_support::click(mounted.cx, ref_row_selector(&id));
    click_support::click(
        mounted.cx,
        gitvane_gpui::element_ids::toolbar_action_id(gitvane_gpui::element_ids::SLUG_COMMIT)
            .to_string(),
    );
    mounted.wait_until(
        |mounted| mounted.finished_since(copy::JOB_REVEALING_COMMIT, first_job),
        "reveal never finished",
    );
    mounted.wait_until(|mounted| mounted.active_jobs() == 0, "jobs never settled");
    assert_eq!(mounted.selected(), None);
}
