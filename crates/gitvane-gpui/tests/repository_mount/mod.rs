use providers::transport::SpendCaller;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::RepositoryKind;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use store::SqlStore;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::DashboardSession;

use crate::git_fixture::git;
use crate::support;

const POLLS: usize = 200;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
pub const REPOSITORY_DIRECTORY: &str = "repository";
pub const STATE_DIRECTORY: &str = "state";

struct MountOptions<'a> {
    directory: &'a str,
    terminal_sessions: Option<Rc<RefCell<Vec<gitvane_terminal::Session>>>>,
    engine: bool,
}

const PLAIN_MOUNT: MountOptions<'static> =
    MountOptions { directory: REPOSITORY_DIRECTORY, terminal_sessions: None, engine: false };

pub fn init_repository(root: &Path) -> PathBuf {
    init_repository_named(root, REPOSITORY_DIRECTORY)
}

pub fn init_repository_named(root: &Path, directory: &str) -> PathBuf {
    git(root, &["init", "--quiet", "--initial-branch=main", directory]);
    root.join(directory)
}

pub fn commit_files(repository: &Path, files: &[(String, String)], message: &str) {
    for (path, body) in files {
        let target = repository.join(path);
        std::fs::create_dir_all(target.parent().expect("parent")).expect("directory");
        std::fs::write(target, body).expect("file");
    }
    git(repository, &["add", "--all"]);
    git(repository, &["commit", "--quiet", "-m", message]);
}

pub fn wait_until(
    window: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&mut VisualTestContext) -> bool,
) {
    assert!(polled(window, done), "{what}");
}

pub fn polled(
    window: &mut VisualTestContext,
    done: impl Fn(&mut VisualTestContext) -> bool,
) -> bool {
    for _ in 0..POLLS {
        support::redraw(window);
        if done(window) {
            return true;
        }
        sleep(POLL_INTERVAL);
    }
    false
}

pub fn open_store_session(
    tokio: &Runtime,
    root: &Path,
) -> (Arc<SqlStore>, Arc<DashboardSession>, PathBuf) {
    open_store_session_in(tokio, root, REPOSITORY_DIRECTORY)
}

fn open_store_session_in(
    tokio: &Runtime,
    root: &Path,
    directory: &str,
) -> (Arc<SqlStore>, Arc<DashboardSession>, PathBuf) {
    let data = root.join(STATE_DIRECTORY);
    let database = Arc::new(store::open_app_sql_store(&data).expect("store"));
    let session = crate::support::open_session(tokio, Arc::clone(&database));
    let canonical =
        tokio.block_on(session.open_repository(root.join(directory))).expect("canonical");
    (database, session, canonical)
}

pub fn mount<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    root: &Path,
) -> (Entity<AppShell>, Entity<DashboardView>, &'a mut VisualTestContext) {
    let (shell, dashboard, window, _) = mount_with_messages(cx, tokio, root);
    (shell, dashboard, window)
}

pub fn mount_with_store<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    root: &Path,
) -> (Entity<AppShell>, Entity<DashboardView>, &'a mut VisualTestContext, Arc<SqlStore>) {
    let (shell, dashboard, window, _, database) = mount_inner(cx, tokio, root, PLAIN_MOUNT);
    (shell, dashboard, window, database)
}

pub fn mount_with_messages<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    root: &Path,
) -> (Entity<AppShell>, Entity<DashboardView>, &'a mut VisualTestContext, Entity<MessageCentre>) {
    let (shell, dashboard, window, messages, _) = mount_inner(cx, tokio, root, PLAIN_MOUNT);
    (shell, dashboard, window, messages)
}

pub fn mount_with_engine<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    root: &Path,
) -> (Entity<AppShell>, &'a mut VisualTestContext, Entity<MessageCentre>, Arc<SqlStore>) {
    let (shell, _, window, messages, database) =
        mount_inner(cx, tokio, root, MountOptions { engine: true, ..PLAIN_MOUNT });
    (shell, window, messages, database)
}

pub fn mount_directory<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    root: &Path,
    directory: &str,
) -> (Entity<AppShell>, &'a mut VisualTestContext, Entity<MessageCentre>) {
    let (shell, _, window, messages, _) =
        mount_inner(cx, tokio, root, MountOptions { directory, ..PLAIN_MOUNT });
    (shell, window, messages)
}

pub fn with_providers(
    runtime: RepositoryRuntime,
    database: &Arc<SqlStore>,
    data: &Path,
) -> RepositoryRuntime {
    let environment = Arc::new(
        ProviderEnvironment::from_store(Arc::clone(database), SpendCaller::ManualRefresh)
            .expect("provider environment"),
    );
    let cache = Arc::new(store::open_gui_cache_store(data).expect("cache store"));
    runtime.with_providers(environment, cache, data.to_path_buf())
}

pub fn mount_with_terminal_sessions<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    root: &Path,
    tracker: Rc<RefCell<Vec<gitvane_terminal::Session>>>,
) -> (Entity<AppShell>, Entity<DashboardView>, &'a mut VisualTestContext) {
    let (shell, dashboard, window, ..) = mount_inner(
        cx,
        tokio,
        root,
        MountOptions { terminal_sessions: Some(tracker), ..PLAIN_MOUNT },
    );
    (shell, dashboard, window)
}

fn mount_inner<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    root: &Path,
    options: MountOptions<'_>,
) -> (
    Entity<AppShell>,
    Entity<DashboardView>,
    &'a mut VisualTestContext,
    Entity<MessageCentre>,
    Arc<SqlStore>,
) {
    let MountOptions { directory, terminal_sessions, engine } = options;
    let data = root.join(STATE_DIRECTORY);
    let (database, session, canonical) = open_store_session_in(tokio, root, directory);
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session))
        .with_dependency_insights(Arc::clone(&database), data.clone());
    let runtime = if engine || terminal_sessions.is_some() {
        with_providers(runtime, &database, &data).with_issues(Arc::clone(&database))
    } else {
        runtime
    };
    let backend = ManagedBackend::new(
        tokio.handle().clone(),
        Arc::clone(&database),
        Arc::clone(
            ProviderEnvironment::from_store(Arc::clone(&database), SpendCaller::ManualRefresh)
                .expect("env")
                .provider(),
        ),
        data,
    );
    let backend = if engine { backend.with_engine(runtime.clone()) } else { backend };
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    cx.update(gpui_component::init);
    let shell_messages = messages.clone();
    let kept = Arc::clone(&database);
    let (shell, window) = cx.add_window_view(move |_, cx| {
        let shell = AppShell::new(shell_dashboard, shell_messages, cx)
            .with_repository(runtime, cx)
            .with_settings(database, backend, cx);
        match terminal_sessions {
            Some(tracker) => shell.with_terminal_sessions_tracker(tracker),
            None => shell,
        }
    });
    dashboard.update(window, |dashboard, cx| dashboard.open_path(canonical, cx));
    wait_until(window, "repository never became ready", |window| {
        shell.read_with(&*window, |shell, cx| {
            shell.repository_view().is_some_and(|view| {
                let view = view.read(cx);
                !view.palette_refs().is_empty()
                    || (view.kind() == RepositoryKind::Lore && view.footer_branch(cx).is_some())
            })
        })
    });
    (shell, dashboard, window, messages, kept)
}
