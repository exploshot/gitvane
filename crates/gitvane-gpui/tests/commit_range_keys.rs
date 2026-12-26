use gitvane_gpui::element_ids::{CONTEXT_MENU_SELECTOR, HISTORY_COMPARE_ID, commit_row_selector};
use gpui::{TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;

use crate::click_support;
use crate::git_fixture::git;
use crate::repository_mount;
use crate::support;

fn comparing_after(window: &mut VisualTestContext, keys: &str) -> bool {
    window.simulate_keystrokes(keys);
    support::redraw(window);
    support::bounds(window, HISTORY_COMPARE_ID.to_owned()).is_some()
}

#[test]
fn a_commit_range_is_chosen_from_the_keyboard() {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(&repository, &[("a.txt".to_owned(), "a\n".to_owned())], "root");
    for message in ["second", "third"] {
        git(&repository, &["commit", "--allow-empty", "--quiet", "-m", message]);
    }
    std::fs::write(repository.join("a.txt"), "changed\n").expect("uncommitted change");
    let newest = commit_row_selector(&git(&repository, &["rev-parse", "HEAD"]));
    let second = commit_row_selector(&git(&repository, &["rev-parse", "HEAD~1"]));
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    repository_mount::wait_until(window, "the newest commit never rendered", |window| {
        support::bounds(window, newest.clone()).is_some()
    });
    click_support::click(window, second);
    support::redraw(window);
    assert!(comparing_after(window, "shift-pageup"));
    click_support::click(window, newest);
    support::redraw(window);

    assert!(comparing_after(window, "shift-down"));
    assert!(!comparing_after(window, "escape"));
    assert!(comparing_after(window, "shift-home"));
    assert!(!comparing_after(window, "escape"));
    assert!(!comparing_after(window, "pagedown"));
    assert!(!comparing_after(window, "pageup"));
    assert!(!comparing_after(window, "down"));
    assert!(!comparing_after(window, "down"));
    assert!(comparing_after(window, "shift-space"));
    assert!(!comparing_after(window, "shift-space"));
    assert!(comparing_after(window, "shift-end"));
    window.simulate_keystrokes("shift-f10");
    repository_mount::wait_until(window, "the commit menu never opened", |window| {
        support::bounds(window, CONTEXT_MENU_SELECTOR.to_owned()).is_some()
    });
}
