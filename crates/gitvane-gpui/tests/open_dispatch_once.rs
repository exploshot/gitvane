use std::thread::sleep;
use std::time::Duration;

use gitvane_gpui::views::RepositoryView;
use gpui::TestAppContext;

use crate::git_fixture::git;
use crate::watch_refresh::{HISTORY_COMMITS, MOVED_BRANCH, fixture, mount, revision};

const SETTLE_REDRAWS: usize = 40;
const SETTLE_INTERVAL: Duration = Duration::from_millis(25);

#[test]
fn a_graph_reload_dispatches_one_selection_check() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
    let repository = root.path().join("repository");
    let head = revision(&repository, "HEAD");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.first_page();
    mounted.select(&head);
    git(&repository, &["branch", "--force", MOVED_BRANCH, "HEAD"]);
    mounted.wait_until(
        |mounted| mounted.observe(RepositoryView::selection_checks_started) > 0,
        "selection check never dispatched",
    );
    for _ in 0..SETTLE_REDRAWS {
        mounted.wait_until(|_| true, "redraw");
        sleep(SETTLE_INTERVAL);
    }
    let dispatched = mounted.observe(RepositoryView::selection_checks_started);
    assert!(dispatched > 0);
    assert_eq!(dispatched, 1);
}

#[test]
fn opening_a_repository_selects_head_and_checks_it_once() {
    let (root, tokio) = fixture(HISTORY_COMMITS);
    let repository = root.path().join("repository");
    let head = revision(&repository, "HEAD");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.first_page();
    mounted.wait_until(
        |mounted| mounted.observe(|view| view.selected_commit().map(str::to_owned)).is_some(),
        "opening never selected a commit",
    );
    assert_eq!(mounted.observe(|view| view.selected_commit().map(str::to_owned)), Some(head));
    assert_eq!(mounted.observe(RepositoryView::selection_checks_started), 1);
}
