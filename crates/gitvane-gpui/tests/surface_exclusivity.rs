use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::element_ids::{
    INSPECTOR_SELECTOR, ISSUES_PANEL_SELECTOR, MANAGEMENT_PANEL_SELECTOR, PURGE_PANEL_SELECTOR,
    REPO_PR_PANEL_SELECTOR, REPOSITORY_CENTRE_SELECTOR, REPOSITORY_SIDEBAR_SELECTOR,
    REPOSITORY_VIEW_SELECTOR, SHELL_STAGE_SELECTOR, STACK_PANEL_SELECTOR,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::RepositorySurface;
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::theme;
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{AppContext, Bounds, Entity, Pixels, TestAppContext, VisualTestContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

mod support;

const NULL_DEVICE: &str = "/dev/null";
const READY_POLLS: usize = 200;
const READY_POLL_INTERVAL: Duration = Duration::from_millis(25);
const ISLANDS: [&str; 3] =
    [REPOSITORY_SIDEBAR_SELECTOR, REPOSITORY_CENTRE_SELECTOR, INSPECTOR_SELECTOR];
const SURFACES: [(RepositorySurface, &str); 7] = [
    (RepositorySurface::PullRequests, REPO_PR_PANEL_SELECTOR),
    (RepositorySurface::Issues, ISSUES_PANEL_SELECTOR),
    (RepositorySurface::Stack, STACK_PANEL_SELECTOR),
    (RepositorySurface::HistoryPurge, PURGE_PANEL_SELECTOR),
    (RepositorySurface::Branches, MANAGEMENT_PANEL_SELECTOR),
    (RepositorySurface::Stashes, MANAGEMENT_PANEL_SELECTOR),
    (RepositorySurface::Worktrees, MANAGEMENT_PANEL_SELECTOR),
];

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

struct Mounted<'a> {
    shell: Entity<AppShell>,
    cx: &'a mut VisualTestContext,
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        support::redraw(self.cx);
    }

    fn present(&mut self, selector: &str) -> bool {
        support::bounds(self.cx, selector.to_owned()).is_some()
    }

    fn bounds(&mut self, selector: &str) -> Option<Bounds<Pixels>> {
        support::bounds(self.cx, selector.to_owned())
    }

    fn open(&mut self, surface: RepositorySurface) {
        let view = self
            .shell
            .read_with(&*self.cx, |shell, _| shell.repository_view().cloned())
            .expect("repository view");
        view.update(&mut *self.cx, |view, cx| view.open_surface(surface, cx));
        self.redraw();
    }

    fn visible_panels(&mut self) -> Vec<&'static str> {
        let mut panels = SURFACES.iter().map(|(_, selector)| *selector).collect::<Vec<_>>();
        panels.dedup();
        panels.into_iter().filter(|selector| self.present(selector)).collect()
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

fn fixture() -> (tempfile::TempDir, Runtime) {
    let root = tempfile::tempdir().expect("directory");
    git(root.path(), &["init", "--quiet", "repository"]);
    git(&root.path().join("repository"), &["commit", "--quiet", "--allow-empty", "-m", "first"]);
    (root, Runtime::new().expect("tokio runtime"))
}

#[test]
fn opening_any_surface_closes_every_other_surface() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted =
        mount(&mut cx, &tokio, &root.path().join("state"), &root.path().join("repository"));
    assert!(SURFACES.len() >= 7);
    assert!(mounted.visible_panels().is_empty());
    let mut checked = 0;
    for (first, _) in SURFACES {
        for (second, selector) in SURFACES {
            mounted.open(first);
            mounted.open(second);
            assert_eq!(mounted.visible_panels(), [selector], "{first:?} then {second:?}");
            checked += 1;
        }
    }
    assert_eq!(checked, SURFACES.len() * SURFACES.len());
}

#[test]
fn the_pull_request_surface_replaces_each_other_surface_and_is_replaced_by_it() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted =
        mount(&mut cx, &tokio, &root.path().join("state"), &root.path().join("repository"));
    let others = SURFACES.iter().filter(|(surface, _)| *surface != RepositorySurface::PullRequests);
    let mut population = 0;
    for (other, selector) in others {
        mounted.open(*other);
        mounted.open(RepositorySurface::PullRequests);
        assert_eq!(mounted.visible_panels(), [REPO_PR_PANEL_SELECTOR]);
        mounted.open(*other);
        assert_eq!(mounted.visible_panels(), [*selector]);
        population += 1;
    }
    assert_eq!(population, SURFACES.len() - 1);
}

#[test]
fn three_repository_islands_are_inset_from_the_shell_and_separated_by_the_gap() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted =
        mount(&mut cx, &tokio, &root.path().join("state"), &root.path().join("repository"));
    mounted.redraw();
    let islands: Vec<_> = ISLANDS.iter().filter_map(|selector| mounted.bounds(selector)).collect();
    assert_eq!(islands.len(), ISLANDS.len());
    let stage = mounted.bounds(SHELL_STAGE_SELECTOR);
    let view = mounted.bounds(REPOSITORY_VIEW_SELECTOR);
    assert!(stage.is_some() && view.is_some());
    let gap = gpui::px(theme::ISLAND_GAP_PX);
    let [sidebar, centre, inspector] = [islands[0], islands[1], islands[2]];
    assert_eq!(centre.left() - sidebar.right(), gap);
    assert_eq!(inspector.left() - centre.right(), gap);
    if let (Some(stage), Some(view)) = (stage, view) {
        assert_eq!(view.left() - stage.left(), gap);
        assert_eq!(view.top() - stage.top(), gap);
        assert_eq!(stage.right() - view.right(), gap);
        assert_eq!(stage.bottom() - view.bottom(), gap);
    }
}
