use std::process::Command;

use gitvane_gpui::element_ids::{
    BRANCH_REVIEW_PANEL_SELECTOR, COMMIT_CARD_ROOT_SELECTOR, DETAIL_EMPTY_SELECTOR,
    DETAIL_HEADER_SELECTOR, DIFF_EMPTY_SELECTOR, DIFF_HEADER_SELECTOR, DIFF_LIST_SELECTOR,
    GRAPH_LIST_SELECTOR, GRAPH_ROW_ACCENT_BAR_SELECTOR, INSPECTOR_SELECTOR, ISSUES_PANEL_SELECTOR,
    MANAGEMENT_PANEL_SELECTOR, PURGE_CLOSE_ID, PURGE_PANEL_SELECTOR, RELEASE_PANEL_SELECTOR,
    REPO_PR_PANEL_SELECTOR, REPO_SETTINGS_PANEL_SELECTOR, REPOSITORY_CENTRE_SELECTOR,
    REPOSITORY_FAILED_SELECTOR, REPOSITORY_OVERLAY_ID, REPOSITORY_SIDEBAR_SELECTOR,
    REPOSITORY_SUBVIEW_ID, REPOSITORY_VIEW_SELECTOR, SETTINGS_CLOSE_ID, SETTINGS_VIEW_SELECTOR,
    SHELL_STAGE_SELECTOR, SLUG_REFRESH, STACK_PANEL_SELECTOR, WORKTREES_MODAL_SELECTOR,
    commit_row_selector, toolbar_action_id,
};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::model::{RepositorySubview, RepositorySurface, SettingsDestination};
use gitvane_gpui::theme;
use gitvane_gpui::views::{AppShell, DashboardView};
use gpui::{
    Bounds, Entity, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px,
};
use subview_population::{declared_variants, subviews};
use tokio::runtime::Runtime;

use crate::click_support;
use crate::repository_mount;
use crate::subview_population;
use crate::support;
use crate::wait_support;

const TRACKED_FILE: &str = "a.txt";
const ISLANDS: [&str; 3] =
    [REPOSITORY_SIDEBAR_SELECTOR, REPOSITORY_CENTRE_SELECTOR, INSPECTOR_SELECTOR];
const HISTORY_ISLANDS: [&str; 2] = [REPOSITORY_SIDEBAR_SELECTOR, REPOSITORY_CENTRE_SELECTOR];
const SINGLE_COMMIT: usize = 1;
const CORRUPT_PACKED_REFS: &str = "not a packed refs file\n";
const HISTORY_COMMITS: usize = 80;
const SCROLL_PIXELS: f32 = 100_000.0;
const NON_SURFACE_SUBVIEWS: usize = 2;
const OVERLAY_SURFACES: [(RepositorySurface, &str); 6] = [
    (RepositorySurface::BranchReview, BRANCH_REVIEW_PANEL_SELECTOR),
    (RepositorySurface::HistoryPurge, PURGE_PANEL_SELECTOR),
    (RepositorySurface::Releases, RELEASE_PANEL_SELECTOR),
    (RepositorySurface::Settings, REPO_SETTINGS_PANEL_SELECTOR),
    (RepositorySurface::Stashes, MANAGEMENT_PANEL_SELECTOR),
    (RepositorySurface::Worktrees, WORKTREES_MODAL_SELECTOR),
];
const SURFACES: [(RepositorySurface, &str); 9] = [
    (RepositorySurface::BranchReview, BRANCH_REVIEW_PANEL_SELECTOR),
    (RepositorySurface::PullRequests, REPO_PR_PANEL_SELECTOR),
    (RepositorySurface::Issues, ISSUES_PANEL_SELECTOR),
    (RepositorySurface::Stack, STACK_PANEL_SELECTOR),
    (RepositorySurface::HistoryPurge, PURGE_PANEL_SELECTOR),
    (RepositorySurface::Releases, RELEASE_PANEL_SELECTOR),
    (RepositorySurface::Settings, REPO_SETTINGS_PANEL_SELECTOR),
    (RepositorySurface::Stashes, MANAGEMENT_PANEL_SELECTOR),
    (RepositorySurface::Worktrees, WORKTREES_MODAL_SELECTOR),
];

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

    fn jobs(&mut self) -> Entity<BackgroundJobs> {
        self.dashboard.read_with(&*self.cx, |dashboard, _| dashboard.jobs().clone())
    }

    fn jobs_started(&mut self) -> u64 {
        self.jobs().read_with(&*self.cx, |jobs, _| jobs.started_count())
    }

    #[track_caller]
    fn settle(&mut self, description: &'static str, mut done: impl FnMut(&mut Self) -> bool) {
        let background = self.cx.executor();
        let foreground = self.cx.foreground_executor().clone();
        wait_support::block_until(&background, &foreground, description, || {
            support::draw(self.cx);
            done(self)
        });
    }

    fn wait_for_consistent_selection_once_idle(&mut self) {
        let jobs = self.jobs();
        self.settle("idle jobs and a consistent selection", |mounted| {
            let idle = jobs.read_with(&*mounted.cx, |jobs, _| jobs.active_count() == 0);
            let (graph, detail, diff) = mounted.selection_agrees();
            idle && (graph, detail) == (diff, diff)
        });
        self.redraw();
    }

    fn select_root_commit(&mut self, root: &tempfile::TempDir) {
        click_support::click(self.cx, commit_row_selector(&oldest_commit(root)));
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
        self.settle("the selection to reach its expected state", |mounted| {
            mounted.selection_agrees() == expected
        });
        self.selection_agrees()
    }

    fn assert_selection_agrees(&mut self) {
        let (graph, detail, diff) = self.selection_agrees();
        assert_eq!((graph, detail), (diff, diff));
        assert!(detail || self.present(DETAIL_EMPTY_SELECTOR));
        assert!(diff || self.present(DIFF_EMPTY_SELECTOR));
    }

    fn scroll_to_the_end(&mut self, selector: &str) {
        let list = self.bounds(selector).expect("scrolled list");
        self.cx.simulate_event(ScrollEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-SCROLL_PIXELS))),
            ..ScrollEvent::default()
        });
        self.redraw();
    }

    fn visible_panels(&mut self) -> Vec<&'static str> {
        let mut panels: Vec<_> = SURFACES.iter().map(|(_, selector)| *selector).collect();
        panels.dedup();
        panels.retain(|selector| self.present(selector));
        panels
    }
}

fn mount<'a>(cx: &'a mut TestAppContext, tokio: &Runtime, root: &tempfile::TempDir) -> Mounted<'a> {
    let (shell, dashboard, window) = repository_mount::mount(cx, tokio, root.path());
    let mut mounted = Mounted { shell, dashboard, cx: window };
    let newest = newest_commit(root);
    mounted
        .settle("the newest commit row", |mounted| mounted.present(&commit_row_selector(&newest)));
    mounted
}

fn newest_commit(root: &tempfile::TempDir) -> String {
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root.path().join(repository_mount::REPOSITORY_DIRECTORY))
        .output()
        .expect("git");
    String::from_utf8(output.stdout).expect("utf8").trim().to_owned()
}

fn fixture(count: usize) -> (tempfile::TempDir, Runtime) {
    let root = tempfile::tempdir().expect("directory");
    let repository = repository_mount::init_repository(root.path());
    for index in 0..count {
        let files = [(TRACKED_FILE.to_owned(), format!("{index}\n"))];
        repository_mount::commit_files(&repository, &files, &format!("commit {index}"));
    }
    (root, Runtime::new().expect("tokio runtime"))
}

fn oldest_commit(root: &tempfile::TempDir) -> String {
    let output = Command::new("git")
        .args(["rev-list", "--max-parents=0", "HEAD"])
        .current_dir(root.path().join(repository_mount::REPOSITORY_DIRECTORY))
        .output()
        .expect("git");
    String::from_utf8(output.stdout).expect("utf8").trim().to_owned()
}

#[test]
fn opening_any_surface_closes_every_other_surface() {
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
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
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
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
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let islands: Vec<_> = ISLANDS.iter().filter_map(|selector| mounted.bounds(selector)).collect();
    assert_eq!(islands.len(), ISLANDS.len());
    let stage = mounted.bounds(SHELL_STAGE_SELECTOR).expect("stage");
    let view = mounted.bounds(REPOSITORY_VIEW_SELECTOR).expect("view");
    let gap = gpui::px(theme::ISLAND_GAP_PX);
    let split = gpui::px(theme::SPLIT_HIT_PX);
    let [sidebar, centre, inspector] = [islands[0], islands[1], islands[2]];
    assert_eq!(centre.left() - sidebar.right(), split);
    assert_eq!(inspector.left() - centre.right(), split);
    assert_eq!(view.left() - stage.left(), gap);
    assert_eq!(view.top() - stage.top(), gap);
    assert_eq!(stage.right() - view.right(), gap);
    assert_eq!(stage.bottom() - view.bottom(), gap);
}

#[test]
fn each_subview_renders_exactly_its_own_surface_and_no_graph() {
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    assert!(mounted.present(GRAPH_LIST_SELECTOR));
    let population = subviews();
    for (subview, selector) in population {
        mounted.show(subview);
        assert_eq!(mounted.subview(), subview);
        let rendered: Vec<_> = population
            .iter()
            .map(|(_, panel)| *panel)
            .filter(|panel| mounted.present(panel))
            .collect();
        assert_eq!(rendered, [selector], "{subview:?}");
        assert!(!mounted.present(GRAPH_LIST_SELECTOR), "{subview:?}");
        assert!(HISTORY_ISLANDS.iter().all(|island| !mounted.present(island)), "{subview:?}");
    }
}

#[test]
fn history_restores_the_graph_after_any_subview() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
    let oldest = commit_row_selector(&oldest_commit(&root));
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    assert!(mounted.bounds(&oldest).is_none());
    mounted.scroll_to_the_end(GRAPH_LIST_SELECTOR);
    let scrolled = mounted.bounds(&oldest);
    assert!(scrolled.is_some());
    click_support::click(mounted.cx, oldest.clone());
    mounted.settle("the clicked row to show its accent bar", |mounted| {
        mounted.present(GRAPH_ROW_ACCENT_BAR_SELECTOR)
    });
    let selected = mounted.bounds(&oldest);
    assert!(selected.is_some());
    for (subview, _) in subviews() {
        mounted.show(subview);
        mounted.show(RepositorySubview::History);
        assert!(mounted.present(GRAPH_LIST_SELECTOR), "{subview:?}");
        assert!(ISLANDS.iter().all(|island| mounted.present(island)), "{subview:?}");
        assert!(mounted.visible_panels().is_empty(), "{subview:?}");
        assert_eq!(mounted.bounds(&oldest), selected, "{subview:?}");
        assert!(mounted.present(GRAPH_ROW_ACCENT_BAR_SELECTOR), "{subview:?}");
    }
}

#[test]
fn management_overlays_switch_to_history_while_purge_and_settings_keep_the_subview() {
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    for (subview, panel) in subviews() {
        for (overlay, _) in OVERLAY_SURFACES {
            let floats =
                matches!(overlay, RepositorySurface::Stashes | RepositorySurface::Worktrees);
            mounted.show(subview);
            mounted.open(overlay);
            let kept = if floats { RepositorySubview::History } else { subview };
            assert_eq!(mounted.subview(), kept, "{subview:?} then {overlay:?}");
            assert!(!mounted.present(panel), "{subview:?} then {overlay:?}");
            assert_eq!(
                mounted.present(GRAPH_LIST_SELECTOR),
                floats,
                "{subview:?} then {overlay:?}"
            );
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
fn selecting_the_active_subview_closes_the_management_panel_and_starts_no_reload() {
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    for (subview, panel) in subviews() {
        mounted.show(subview);
        mounted.open(RepositorySurface::Stashes);
        assert!(mounted.present(MANAGEMENT_PANEL_SELECTOR), "{subview:?}");
        mounted.show(subview);
        assert!(!mounted.present(MANAGEMENT_PANEL_SELECTOR), "{subview:?}");
        assert!(mounted.present(panel), "{subview:?}");
        assert_eq!(mounted.subview(), subview);
        let jobs = mounted.jobs();
        let mut idle_at = None;
        mounted.settle("the subview load and its follow-up loads to finish", |mounted| {
            mounted.redraw();
            let idle = jobs.read_with(&*mounted.cx, |jobs, _| jobs.active_count() == 0);
            let started = mounted.jobs_started();
            let quiet = idle && idle_at == Some(started);
            idle_at = idle.then_some(started);
            quiet
        });
        let started = mounted.jobs_started();
        mounted.show(subview);
        assert!(mounted.present(panel), "{subview:?}");
        assert_eq!(mounted.jobs_started(), started, "{subview:?}");
        mounted.show(RepositorySubview::History);
    }
}

#[test]
fn the_commit_card_is_gone_after_a_subview_switch() {
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let sha = oldest_commit(&root);
    let view = mounted.repository();
    view.update(&mut *mounted.cx, |view, cx| view.pin_commit_card(sha, cx));
    mounted.redraw();
    assert!(mounted.present(COMMIT_CARD_ROOT_SELECTOR));
    mounted.show(RepositorySubview::PullRequests);
    mounted.show(RepositorySubview::History);
    assert!(!mounted.present(COMMIT_CARD_ROOT_SELECTOR));
}

#[test]
fn deselecting_swaps_the_detail_for_the_working_column_and_drops_the_diff() {
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    mounted.select_root_commit(&root);
    assert_eq!(mounted.selection_settles_to((true, true, true)), (true, true, true));
    let row = mounted.bounds(&commit_row_selector(&oldest_commit(&root))).expect("root row");
    let toggle = mounted.cx.read(gpui::Modifiers::secondary_key);
    mounted.cx.simulate_click(row.center(), toggle);
    assert_eq!(mounted.selection_settles_to((false, false, false)), (false, false, false));
    assert!(mounted.present(INSPECTOR_SELECTOR));
    assert!(!mounted.present(DETAIL_EMPTY_SELECTOR));
    assert!(!mounted.present(DIFF_EMPTY_SELECTOR));
}

#[test]
fn reloading_the_repository_keeps_graph_detail_and_diff_consistent() {
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    mounted.select_root_commit(&root);
    assert_eq!(mounted.selection_settles_to((true, true, true)), (true, true, true));
    click_support::click(mounted.cx, toolbar_action_id(SLUG_REFRESH).to_string());
    mounted.wait_for_consistent_selection_once_idle();
    mounted.assert_selection_agrees();
}

#[test]
fn history_returns_whole_after_the_settings_overlay_closes() {
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    mounted.select_root_commit(&root);
    assert_eq!(mounted.selection_settles_to((true, true, true)), (true, true, true));
    mounted.shell.update(&mut *mounted.cx, |shell, cx| {
        shell.open_settings(SettingsDestination::Repository, cx)
    });
    mounted.redraw();
    assert!(mounted.present(SETTINGS_VIEW_SELECTOR));
    assert!(!mounted.present(GRAPH_LIST_SELECTOR));
    click_support::click(mounted.cx, SETTINGS_CLOSE_ID.to_owned());
    mounted.redraw();
    assert!(!mounted.present(SETTINGS_VIEW_SELECTOR));
    assert!(mounted.present(GRAPH_LIST_SELECTOR));
    mounted.assert_selection_agrees();
}

impl Mounted<'_> {
    fn assert_reaches_view_bottom(&mut self, selector: &str, label: &str) -> Bounds<Pixels> {
        let view = self.bounds(REPOSITORY_VIEW_SELECTOR).expect("view");
        let area = self.bounds(selector).expect(label);
        assert_eq!(area.bottom(), view.bottom(), "{label}");
        area
    }

    fn assert_fills_view(&mut self, selector: &str, label: &str) -> Bounds<Pixels> {
        let view = self.bounds(REPOSITORY_VIEW_SELECTOR).expect("view");
        let area = self.assert_reaches_view_bottom(selector, label);
        assert_eq!(area.size.width, view.size.width, "{label}");
        area
    }
}

#[test]
fn a_failed_reload_shows_its_message_while_an_overlay_is_open() {
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    mounted.open(RepositorySurface::Stashes);
    assert!(mounted.present(MANAGEMENT_PANEL_SELECTOR));
    std::fs::write(
        root.path().join(repository_mount::REPOSITORY_DIRECTORY).join(".git").join("packed-refs"),
        CORRUPT_PACKED_REFS,
    )
    .expect("corrupt packed refs");
    click_support::click(mounted.cx, toolbar_action_id(SLUG_REFRESH).to_string());
    mounted.settle("the failed repository message", |mounted| {
        mounted.present(REPOSITORY_FAILED_SELECTOR)
    });
}

#[test]
fn every_subview_and_overlay_fills_the_repository_body_area() {
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    let panels = subviews();
    mounted.show(RepositorySubview::History);
    mounted.assert_reaches_view_bottom(REPOSITORY_CENTRE_SELECTOR, "History");
    for (subview, selector) in panels {
        mounted.show(subview);
        let body = mounted.assert_fills_view(REPOSITORY_SUBVIEW_ID, &format!("{subview:?}"));
        let panel = mounted.bounds(selector).expect("panel");
        assert_eq!(panel.size, body.size, "{subview:?}");
    }
    assert_eq!(
        OVERLAY_SURFACES.len() + panels.len() - NON_SURFACE_SUBVIEWS,
        declared_variants("RepositorySurface")
    );
    for (overlay, selector) in OVERLAY_SURFACES {
        mounted.open(overlay);
        if selector == MANAGEMENT_PANEL_SELECTOR || selector == WORKTREES_MODAL_SELECTOR {
            assert!(mounted.present(GRAPH_LIST_SELECTOR), "{overlay:?}");
            assert!(mounted.present(REPOSITORY_SIDEBAR_SELECTOR), "{overlay:?}");
            assert!(mounted.present(selector), "{overlay:?}");
            mounted.show(RepositorySubview::History);
            continue;
        }
        let body = mounted.assert_fills_view(REPOSITORY_OVERLAY_ID, &format!("{overlay:?}"));
        let panel = mounted.bounds(selector).expect("overlay panel");
        assert_eq!(panel.bottom(), body.bottom(), "{overlay:?}");
        assert_eq!(panel.size.width, body.size.width, "{overlay:?}");
        mounted.show(RepositorySubview::History);
    }
}

#[test]
fn a_ticket_card_closes_on_scroll_and_on_a_page_change() {
    let (root, tokio) = fixture(SINGLE_COMMIT);
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root);
    mounted.select_root_commit(&root);
    mounted.settle("the diff list", |mounted| mounted.present(DIFF_LIST_SELECTOR));
    mounted.wait_for_consistent_selection_once_idle();
    let view = mounted
        .shell
        .read_with(&*mounted.cx, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    let hover = |mounted: &mut Mounted| {
        view.update(mounted.cx, |view, cx| {
            view.point_ticket(&["NGG-1".into()], Some(0), point(px(0.0), px(0.0)), cx);
            assert_eq!(view.ticket_card_key(), Some("NGG-1"));
        });
    };
    hover(&mut mounted);
    mounted.scroll_to_the_end(DIFF_LIST_SELECTOR);
    assert!(view.read_with(&*mounted.cx, |view, _| view.ticket_card_key().is_none()));
    hover(&mut mounted);
    mounted
        .shell
        .update(mounted.cx, |shell, cx| shell.open_settings(SettingsDestination::Repository, cx));
    assert!(view.read_with(&*mounted.cx, |view, _| view.ticket_card_key().is_none()));
}
