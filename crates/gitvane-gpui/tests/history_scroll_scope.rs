use std::cell::Cell;
use std::rc::Rc;

use gitvane_gpui::element_ids::{GRAPH_LIST_SELECTOR, commit_row_selector};
use gitvane_gpui::views::AppShell;
use gpui::{
    Entity, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px,
};
use tokio::runtime::Runtime;

use crate::git_fixture;
use crate::repository_mount;
use crate::support;

const COMMITS: usize = 150;
const WARMUP_DRAWS: usize = 5;
const SCROLL_PIXELS: f32 = 100_000.0;
const COMMIT_MESSAGE: &str = "commit";
const FIXTURE_FILE: &str = "a.txt";

fn wait_until_listed_and_settled(window: &mut VisualTestContext, shell: &Entity<AppShell>) {
    repository_mount::wait_until(window, "history never settled", |window| {
        support::bounds(window, GRAPH_LIST_SELECTOR.to_owned()).is_some()
            && shell.read_with(&*window, |shell, cx| {
                shell.repository_view().is_some_and(|view| view.read(cx).history_settled())
            })
    });
}

#[test]
fn scrolling_the_history_list_does_not_notify_the_repository_view() {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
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
    let oldest = git_fixture::git(&repository, &["rev-list", "--max-parents=0", "HEAD"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    wait_until_listed_and_settled(window, &shell);
    for _ in 0..WARMUP_DRAWS {
        support::redraw(window);
    }
    assert!(
        support::bounds(window, commit_row_selector(&oldest)).is_none(),
        "the oldest commit is already inside the first window"
    );
    let list = support::bounds(window, GRAPH_LIST_SELECTOR.to_owned()).expect("graph list");
    window.simulate_mouse_move(list.center(), None, Modifiers::none());
    wait_until_listed_and_settled(window, &shell);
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
