use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::element_ids::{
    COMMIT_CARD_ROOT_SELECTOR, DETAIL_EMPTY_SELECTOR, DETAIL_HEADER_SELECTOR, DIFF_EMPTY_SELECTOR,
    DIFF_HEADER_SELECTOR, GRAPH_LIST_SELECTOR, GRAPH_ROW_ACCENT_BAR_SELECTOR,
    INSIGHTS_PANEL_SELECTOR, INSPECTOR_SELECTOR, ISSUES_PANEL_SELECTOR, MANAGEMENT_PANEL_SELECTOR,
    PURGE_CLOSE_ID, PURGE_PANEL_SELECTOR, REPO_PR_PANEL_SELECTOR, REPOSITORY_CENTRE_SELECTOR,
    REPOSITORY_SIDEBAR_SELECTOR, REPOSITORY_VIEW_SELECTOR, SHELL_STAGE_SELECTOR, SLUG_REFRESH,
    STACK_PANEL_SELECTOR, commit_row_selector, toolbar_action_id,
};
use gitvane_gpui::instrumentation::{FirstFrameProbe, StartupClock};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{RepositorySubview, RepositorySurface};
use gitvane_gpui::runtime::{DashboardRuntime, RepositoryRuntime};
use gitvane_gpui::theme;
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{
    AppContext, Bounds, Entity, Pixels, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, point, px,
};
use shared_types::recent_repositories::RecentRepositoryProfile;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

mod click_support;
mod support;

const NULL_DEVICE: &str = "/dev/null";
const TRACKED_FILE: &str = "a.txt";
const READY_POLLS: usize = 200;
const READY_POLL_INTERVAL: Duration = Duration::from_millis(25);
const ISLANDS: [&str; 3] =
    [REPOSITORY_SIDEBAR_SELECTOR, REPOSITORY_CENTRE_SELECTOR, INSPECTOR_SELECTOR];
const HISTORY_COMMITS: usize = 80;
const SCROLL_PIXELS: f32 = 100_000.0;
const OVERLAY_SURFACES: [RepositorySurface; 4] = [
    RepositorySurface::HistoryPurge,
    RepositorySurface::Branches,
    RepositorySurface::Stashes,
    RepositorySurface::Worktrees,
];
const SURFACES: [(RepositorySurface, &str); 7] = [
    (RepositorySurface::PullRequests, REPO_PR_PANEL_SELECTOR),
    (RepositorySurface::Issues, ISSUES_PANEL_SELECTOR),
    (RepositorySurface::Stack, STACK_PANEL_SELECTOR),
    (RepositorySurface::HistoryPurge, PURGE_PANEL_SELECTOR),
    (RepositorySurface::Branches, MANAGEMENT_PANEL_SELECTOR),
    (RepositorySurface::Stashes, MANAGEMENT_PANEL_SELECTOR),
    (RepositorySurface::Worktrees, MANAGEMENT_PANEL_SELECTOR),
];

fn successor(subview: RepositorySubview) -> Option<RepositorySubview> {
    match subview {
        RepositorySubview::History => Some(RepositorySubview::PullRequests),
        RepositorySubview::PullRequests => Some(RepositorySubview::Stacks),
        RepositorySubview::Stacks => Some(RepositorySubview::Issues),
        RepositorySubview::Issues => Some(RepositorySubview::Insights),
        RepositorySubview::Insights => None,
    }
}

fn panel_of(subview: RepositorySubview) -> Option<&'static str> {
    match subview {
        RepositorySubview::History => None,
        RepositorySubview::PullRequests => Some(REPO_PR_PANEL_SELECTOR),
        RepositorySubview::Stacks => Some(STACK_PANEL_SELECTOR),
        RepositorySubview::Issues => Some(ISSUES_PANEL_SELECTOR),
        RepositorySubview::Insights => Some(INSIGHTS_PANEL_SELECTOR),
    }
}

fn declared_variants(name: &str) -> usize {
    let source = include_str!("../src/model/repository.rs");
    let header = format!("pub enum {name} {{");
    let body = source.split(&header).nth(1).expect("enum declaration");
    let body = body.split('}').next().expect("enum body");
    body.lines().map(str::trim).filter(|line| line.ends_with(',') && !line.starts_with('#')).count()
}

fn subviews() -> Vec<(RepositorySubview, &'static str)> {
    let mut found = Vec::new();
    let mut visited = 0;
    let mut current = Some(RepositorySubview::default());
    while let Some(subview) = current {
        visited += 1;
        if let Some(panel) = panel_of(subview) {
            found.push((subview, panel));
        }
        current = successor(subview);
    }
    assert_eq!(visited, declared_variants("RepositorySubview"));
    assert_eq!(found.len() + 1, visited);
    found
}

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
    dashboard: Entity<DashboardView>,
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
        let view = self.repository();
        view.update(&mut *self.cx, |view, cx| view.open_surface(surface, cx));
        self.redraw();
    }

    fn repository(&mut self) -> Entity<gitvane_gpui::views::RepositoryView> {
        self.shell
            .read_with(&*self.cx, |shell, _| shell.repository_view().cloned())
            .expect("repository view")
    }

    fn show(&mut self, subview: RepositorySubview) {
        let view = self.repository();
        view.update(&mut *self.cx, |view, cx| view.show_subview(subview, cx));
        self.redraw();
    }

    fn subview(&mut self) -> RepositorySubview {
        self.repository().read_with(&*self.cx, |view, _| view.subview())
    }

    fn jobs_started(&mut self) -> u64 {
        let jobs: Entity<BackgroundJobs> =
            self.dashboard.read_with(&*self.cx, |d, _| d.jobs().clone());
        jobs.read_with(&*self.cx, |jobs, _| jobs.started_count())
    }

    fn wait_for_jobs_after(&mut self, started: u64) {
        let jobs: Entity<BackgroundJobs> =
            self.dashboard.read_with(&*self.cx, |d, _| d.jobs().clone());
        let mut settled = false;
        for _ in 0..READY_POLLS {
            settled = jobs.read_with(&*self.cx, |jobs, _| {
                jobs.started_count() > started && jobs.active_count() == 0
            });
            if settled {
                break;
            }
            sleep(READY_POLL_INTERVAL);
            self.redraw();
        }
        assert!(settled, "reload jobs never finished");
        self.redraw();
    }

    fn select_root_commit(&mut self, repository: &Path) {
        click_support::click(self.cx, commit_row_selector(&oldest_commit(repository)));
        self.redraw();
    }

    fn selection_agrees(&mut self) -> (bool, bool, bool) {
        (
            self.present(GRAPH_ROW_ACCENT_BAR_SELECTOR),
            self.present(DETAIL_HEADER_SELECTOR) && !self.present(DETAIL_EMPTY_SELECTOR),
            self.present(DIFF_HEADER_SELECTOR) && !self.present(DIFF_EMPTY_SELECTOR),
        )
    }

    fn selection_settles_to(&mut self, expected: (bool, bool, bool)) -> (bool, bool, bool) {
        let mut observed = self.selection_agrees();
        for _ in 0..READY_POLLS {
            if observed == expected {
                break;
            }
            sleep(READY_POLL_INTERVAL);
            self.redraw();
            observed = self.selection_agrees();
        }
        observed
    }

    fn scroll_graph_to_the_end(&mut self) {
        let list = self.bounds(GRAPH_LIST_SELECTOR).expect("graph list");
        self.cx.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-SCROLL_PIXELS))),
            ..ScrollEvent::default()
        });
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
    let mut mounted = Mounted { shell, dashboard, cx: window_cx };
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
    fixture_with_commits(1)
}

fn fixture_with_commits(count: usize) -> (tempfile::TempDir, Runtime) {
    let root = tempfile::tempdir().expect("directory");
    git(root.path(), &["init", "--quiet", "repository"]);
    let repository = root.path().join("repository");
    for index in 0..count {
        let message = format!("commit {index}");
        std::fs::write(repository.join(TRACKED_FILE), format!("{index}\n")).expect("file");
        git(&repository, &["add", TRACKED_FILE]);
        git(&repository, &["commit", "--quiet", "-m", &message]);
    }
    (root, Runtime::new().expect("tokio runtime"))
}

fn oldest_commit(repository: &Path) -> String {
    let output = Command::new("git")
        .args(["rev-list", "--max-parents=0", "HEAD"])
        .current_dir(repository)
        .output()
        .expect("git");
    String::from_utf8(output.stdout).expect("utf8").trim().to_owned()
}

#[test]
fn opening_any_surface_closes_every_other_surface() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted =
        mount(&mut cx, &tokio, &root.path().join("state"), &root.path().join("repository"));
    assert_eq!(SURFACES.len(), declared_variants("RepositorySurface"));
    assert!(mounted.visible_panels().is_empty());
    for (first, _) in SURFACES {
        for (second, selector) in SURFACES {
            mounted.open(first);
            mounted.open(second);
            assert_eq!(mounted.visible_panels(), [selector], "{first:?} then {second:?}");
        }
    }
}

#[test]
fn the_pull_request_surface_replaces_each_other_surface_and_is_replaced_by_it() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted =
        mount(&mut cx, &tokio, &root.path().join("state"), &root.path().join("repository"));
    let others = SURFACES.iter().filter(|(surface, _)| *surface != RepositorySurface::PullRequests);
    for (other, selector) in others {
        mounted.open(*other);
        mounted.open(RepositorySurface::PullRequests);
        assert_eq!(mounted.visible_panels(), [REPO_PR_PANEL_SELECTOR]);
        mounted.open(*other);
        assert_eq!(mounted.visible_panels(), [*selector]);
    }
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

#[test]
fn each_subview_renders_exactly_its_own_surface_and_no_graph() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted =
        mount(&mut cx, &tokio, &root.path().join("state"), &root.path().join("repository"));
    assert!(mounted.present(GRAPH_LIST_SELECTOR));
    let population = subviews();
    for (subview, selector) in population.clone() {
        mounted.show(subview);
        assert_eq!(mounted.repository().read_with(&*mounted.cx, |view, _| view.subview()), subview);
        let rendered: Vec<_> = population
            .iter()
            .map(|(_, panel)| *panel)
            .filter(|panel| mounted.present(panel))
            .collect();
        assert_eq!(rendered, [selector], "{subview:?}");
        assert!(!mounted.present(GRAPH_LIST_SELECTOR), "{subview:?}");
        assert!(ISLANDS.iter().all(|island| !mounted.present(island)), "{subview:?}");
    }
}

#[test]
fn history_restores_the_graph_after_any_subview() {
    let (root, tokio) = fixture_with_commits(HISTORY_COMMITS);
    let repository = root.path().join("repository");
    let oldest = commit_row_selector(&oldest_commit(&repository));
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    assert!(mounted.bounds(&oldest).is_none());
    mounted.scroll_graph_to_the_end();
    let scrolled = mounted.bounds(&oldest);
    assert!(scrolled.is_some());
    click_support::click(mounted.cx, oldest.clone());
    mounted.redraw();
    assert!(mounted.present(GRAPH_ROW_ACCENT_BAR_SELECTOR));
    for (subview, _) in subviews() {
        mounted.show(subview);
        mounted.show(RepositorySubview::History);
        assert!(mounted.present(GRAPH_LIST_SELECTOR), "{subview:?}");
        assert!(ISLANDS.iter().all(|island| mounted.present(island)), "{subview:?}");
        assert!(mounted.visible_panels().is_empty(), "{subview:?}");
        assert_eq!(mounted.bounds(&oldest), scrolled, "{subview:?}");
        assert!(mounted.present(GRAPH_ROW_ACCENT_BAR_SELECTOR), "{subview:?}");
    }
}

#[test]
fn an_overlay_keeps_the_active_subview() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted =
        mount(&mut cx, &tokio, &root.path().join("state"), &root.path().join("repository"));
    for (subview, panel) in subviews() {
        for overlay in OVERLAY_SURFACES {
            mounted.show(subview);
            mounted.open(overlay);
            assert_eq!(mounted.subview(), subview, "{subview:?} then {overlay:?}");
            assert!(!mounted.present(panel), "{subview:?} then {overlay:?}");
            assert!(!mounted.present(GRAPH_LIST_SELECTOR), "{subview:?} then {overlay:?}");
            if overlay == RepositorySurface::HistoryPurge {
                click_support::click(mounted.cx, PURGE_CLOSE_ID.to_owned());
                mounted.redraw();
                assert_eq!(mounted.subview(), subview, "{subview:?} after closing");
                assert!(mounted.present(panel), "{subview:?} after closing");
            }
            mounted.show(RepositorySubview::History);
        }
    }
}

#[test]
fn selecting_the_active_subview_dismisses_overlays_and_otherwise_changes_nothing() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted =
        mount(&mut cx, &tokio, &root.path().join("state"), &root.path().join("repository"));
    for (subview, panel) in subviews() {
        mounted.show(subview);
        mounted.open(RepositorySurface::Branches);
        assert!(mounted.present(MANAGEMENT_PANEL_SELECTOR), "{subview:?}");
        mounted.show(subview);
        assert!(!mounted.present(MANAGEMENT_PANEL_SELECTOR), "{subview:?}");
        assert!(mounted.present(panel), "{subview:?}");
        assert_eq!(mounted.subview(), subview);
        let started = mounted.jobs_started();
        mounted.show(subview);
        assert!(mounted.present(panel), "{subview:?}");
        assert_eq!(mounted.jobs_started(), started, "{subview:?}");
        mounted.show(RepositorySubview::History);
    }
}

#[test]
fn the_commit_card_is_gone_after_a_subview_switch() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let mut mounted =
        mount(&mut cx, &tokio, &root.path().join("state"), &root.path().join("repository"));
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root.path().join("repository"))
        .output()
        .expect("git");
    let sha = String::from_utf8(head.stdout).expect("utf8").trim().to_owned();
    let view = mounted.repository();
    view.update(&mut *mounted.cx, |view, cx| view.pin_commit_card(sha, cx));
    mounted.redraw();
    assert!(mounted.present(COMMIT_CARD_ROOT_SELECTOR));
    mounted.show(RepositorySubview::PullRequests);
    mounted.show(RepositorySubview::History);
    assert!(!mounted.present(COMMIT_CARD_ROOT_SELECTOR));
}

#[test]
fn deselecting_empties_graph_detail_and_diff_together() {
    let (root, tokio) = fixture();
    let repository = root.path().join("repository");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.select_root_commit(&repository);
    assert_eq!(mounted.selection_settles_to((true, true, true)), (true, true, true));
    let row = mounted.bounds(&commit_row_selector(&oldest_commit(&repository))).expect("root row");
    let toggle = mounted.cx.read(gpui::Modifiers::secondary_key);
    mounted.cx.simulate_click(row.center(), toggle);
    assert_eq!(mounted.selection_settles_to((false, false, false)), (false, false, false));
    assert!(mounted.present(DETAIL_EMPTY_SELECTOR));
    assert!(mounted.present(DIFF_EMPTY_SELECTOR));
}

#[test]
fn reloading_the_repository_keeps_graph_detail_and_diff_consistent() {
    let (root, tokio) = fixture();
    let repository = root.path().join("repository");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.select_root_commit(&repository);
    assert_eq!(mounted.selection_settles_to((true, true, true)), (true, true, true));
    let started = mounted.jobs_started();
    click_support::click(mounted.cx, toolbar_action_id(SLUG_REFRESH).to_string());
    mounted.redraw();
    mounted.wait_for_jobs_after(started);
    let (graph, detail, diff) = mounted.selection_agrees();
    assert_eq!((graph, detail), (diff, diff));
}
