use std::cell::Cell;
use std::rc::Rc;

use gitvane_gpui::element_ids::{GRAPH_LIST_ID, commit_row_selector};
use gitvane_gpui::views::DashboardView;
use gpui::{
    Entity, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
};
use tokio::runtime::Runtime;

use crate::git_fixture;
use crate::repository_mount;
use crate::support;

const COMMITS: usize = 150;
const WARMUP_DRAWS: usize = 5;
const SCROLL_PIXELS: f32 = 100_000.0;
const WINDOW_WIDTH_PX: f32 = 1600.0;
const LOW_WINDOW_HEIGHT_PX: f32 = 600.0;
const TALL_WINDOW_HEIGHT_PX: f32 = 2000.0;
const DEEP_ROW: usize = 45;
const COMMIT_MESSAGE: &str = "commit";
const FIXTURE_FILE: &str = "a.txt";

fn wait_until_listed_and_settled(
    window: &mut VisualTestContext,
    dashboard: &Entity<DashboardView>,
) {
    repository_mount::wait_until(window, "history never settled", |window| {
        support::bounds(window, GRAPH_LIST_ID.to_owned()).is_some()
            && dashboard
                .read_with(&*window, |dashboard, cx| dashboard.jobs().read(cx).active_count() == 0)
    });
}

fn long_history(root: &std::path::Path) -> std::path::PathBuf {
    let repository = repository_mount::init_repository(root);
    repository_mount::commit_files(
        &repository,
        &[(FIXTURE_FILE.to_owned(), "a\n".to_owned())],
        COMMIT_MESSAGE,
    );
    for _ in 1..COMMITS {
        git_fixture::git(
            &repository,
            &["commit", "--allow-empty", "--quiet", "-m", COMMIT_MESSAGE],
        );
    }
    repository
}

#[test]
fn a_taller_window_fills_the_history_without_a_scroll() {
    let root = tempfile::tempdir().expect("root");
    let repository = long_history(root.path());
    let listed = git_fixture::git(&repository, &["rev-list", "HEAD"]);
    let oids: Vec<&str> = listed.lines().collect();
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    window.simulate_resize(size(px(WINDOW_WIDTH_PX), px(LOW_WINDOW_HEIGHT_PX)));
    wait_until_listed_and_settled(window, &dashboard);
    window.update(|window, _| window.refresh());
    support::redraw(window);
    let deep = commit_row_selector(oids[DEEP_ROW]);
    assert!(support::bounds(window, deep.clone()).is_none(), "the low window already shows it");
    window.simulate_resize(size(px(WINDOW_WIDTH_PX), px(TALL_WINDOW_HEIGHT_PX)));
    window.run_until_parked();
    assert!(support::bounds(window, deep).is_some(), "the taller list was not filled");
}

#[test]
fn scrolling_the_history_list_does_not_notify_the_repository_view() {
    let root = tempfile::tempdir().expect("root");
    let repository = long_history(root.path());
    let oldest = git_fixture::git(&repository, &["rev-list", "--max-parents=0", "HEAD"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    wait_until_listed_and_settled(window, &dashboard);
    for _ in 0..WARMUP_DRAWS {
        support::redraw(window);
    }
    assert!(
        support::bounds(window, commit_row_selector(&oldest)).is_none(),
        "the oldest commit is already inside the first window"
    );
    let list = support::bounds(window, GRAPH_LIST_ID.to_owned()).expect("graph list");
    window.simulate_mouse_move(list.center(), None, Modifiers::none());
    wait_until_listed_and_settled(window, &dashboard);
    let notifications = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&notifications);
    window.update(|_, cx| {
        cx.observe(&view, move |_, _| counter.set(counter.get() + 1)).detach();
    });
    window.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-SCROLL_PIXELS))),
        ..ScrollEvent::default()
    });
    support::redraw(window);
    let notified = notifications.get();
    assert!(
        support::bounds(window, commit_row_selector(&oldest)).is_some(),
        "the wheel did not move the history list"
    );
    assert_eq!(notified, 0, "a wheel tick notified the repository view");
}
