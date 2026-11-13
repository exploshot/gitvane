use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::views::{AppShell, DashboardView, RepositoryView};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

use crate::support;

const NULL_DEVICE: &str = "/dev/null";
const POLLS: usize = 200;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const MANIFEST: &str = "Cargo.toml";
const MANIFEST_BODY: &str =
    "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n";
pub const REPOSITORY_DIRECTORY: &str = "repository";
pub const STATE_DIRECTORY: &str = "state";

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

pub fn manifest_fixture(root: &Path) {
    git(root, &["init", "--quiet", REPOSITORY_DIRECTORY]);
    let repository = root.join(REPOSITORY_DIRECTORY);
    std::fs::write(repository.join(MANIFEST), MANIFEST_BODY).expect("manifest");
    git(&repository, &["add", MANIFEST]);
    git(&repository, &["commit", "--quiet", "-m", "add manifest"]);
}

pub fn wait_until(
    window: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&mut VisualTestContext) -> bool,
) {
    let mut reached = false;
    for _ in 0..POLLS {
        support::redraw(window);
        reached = done(window);
        if reached {
            break;
        }
        sleep(POLL_INTERVAL);
    }
    assert!(reached, "{what}");
}

pub fn mount<'a>(
    cx: &'a mut TestAppContext,
    tokio: &Runtime,
    root: &Path,
) -> (&'a mut VisualTestContext, Entity<RepositoryView>) {
    let data = root.join(STATE_DIRECTORY);
    let database = Arc::new(store::open_app_sql_store(&data).expect("store"));
    let session = Arc::new(
        tokio
            .block_on(async {
                DashboardSession::open(
                    Arc::clone(&database),
                    RecentRepositoryProfile::Development,
                    Arc::new(UnsupportedRemoteReopener),
                )
            })
            .expect("session"),
    );
    let canonical = tokio
        .block_on(session.open_repository(root.join(REPOSITORY_DIRECTORY)))
        .expect("canonical");
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session))
        .with_dependency_insights(database, data);
    let dashboard_runtime = DashboardRuntime::from_session(tokio.handle().clone(), session);
    let messages = cx.new(|_| MessageCentre::new());
    let probe = FirstFrameProbe::new(StartupClock::start(), Rc::new(|_| {}));
    let dashboard = cx.new(|cx| DashboardView::new(dashboard_runtime, messages.clone(), probe, cx));
    let shell_dashboard = dashboard.clone();
    let (shell, window) = cx.add_window_view(move |_, cx| {
        AppShell::new(shell_dashboard, messages, cx).with_repository(runtime, cx)
    });
    dashboard.update(window, |dashboard, cx| dashboard.open_path(canonical, cx));
    wait_until(window, "repository never became ready", |window| {
        shell.read_with(&*window, |shell, cx| {
            shell.repository_view().is_some_and(|view| !view.read(cx).palette_refs().is_empty())
        })
    });
    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    (window, view)
}
