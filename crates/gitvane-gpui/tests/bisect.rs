use std::path::Path;

use gitvane_gpui::element_ids::{
    BISECT_BAR_SELECTOR, BISECT_STOP_BUTTON_ID, BISECT_STOP_CONFIRMATION, commit_row_selector,
};
use gpui::{TestAppContext, VisualTestContext};
use shared_types::bisect::BisectRequest;
use tokio::runtime::Runtime;

use crate::click_support;
use crate::git_fixture::git;
use crate::repository_mount;
use crate::support;

const ENV: git_engine::GitEnvironmentPolicy = git_engine::GitEnvironmentPolicy::ScrubInherited;
const COMMITS: usize = 20;
const SCROLL_TOLERANCE_PIXELS: f32 = 0.5;

fn fixture(commits: usize) -> (tempfile::TempDir, std::path::PathBuf) {
    let root = tempfile::tempdir().expect("directory");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(&repository, &[("a.txt".to_owned(), "a\n".to_owned())], "root");
    for index in 0..commits {
        git(&repository, &["commit", "--allow-empty", "--quiet", "-m", &format!("c{index}")]);
    }
    (root, repository)
}

fn row_y(window: &mut VisualTestContext, sha: &str) -> f32 {
    f32::from(support::bounds(window, commit_row_selector(sha)).expect("row bounds").center().y)
}

#[test]
fn bisect_bar_appearing_and_disappearing_keeps_the_graph_in_place() {
    let (root, repository) = fixture(COMMITS);
    let bad = git(&repository, &["rev-parse", "HEAD"]);
    let good = git(&repository, &["rev-parse", "HEAD~10"]);
    let anchor = git(&repository, &["rev-parse", "HEAD~5"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    repository_mount::wait_until(window, "history never settled", |window| {
        support::bounds(window, commit_row_selector(&anchor)).is_some()
            && dashboard
                .read_with(&*window, |dashboard, cx| dashboard.jobs().read(cx).active_count() == 0)
    });
    let before = row_y(window, &anchor);

    git(&repository, &["bisect", "start", &bad, &good]);
    repository_mount::wait_until(window, "bisect bar never appeared", |window| {
        support::bounds(window, BISECT_BAR_SELECTOR.to_owned()).is_some()
    });
    let during = row_y(window, &anchor);
    assert!(
        (during - before).abs() < SCROLL_TOLERANCE_PIXELS,
        "the graph moved when the bisect bar appeared: {before} -> {during}"
    );

    git(&repository, &["bisect", "reset"]);
    repository_mount::wait_until(window, "bisect bar never disappeared", |window| {
        support::bounds(window, BISECT_BAR_SELECTOR.to_owned()).is_none()
    });
    let after = row_y(window, &anchor);
    assert!(
        (after - before).abs() < SCROLL_TOLERANCE_PIXELS,
        "the graph moved when the bisect bar disappeared: {before} -> {after}"
    );
}

#[test]
fn stopping_a_bisect_with_a_dirty_worktree_asks_for_confirmation_before_removing_it() {
    let (root, repository) = fixture(COMMITS);
    let bad = git(&repository, &["rev-parse", "HEAD"]);
    let good = git(&repository, &["rev-parse", "HEAD~10"]);
    let repository_text = repository.to_str().expect("repository path").to_owned();
    let request = BisectRequest { good, bad, first_parent: false, paths: Vec::new() };
    let state = git_engine::start_bisect(&repository_text, &request, ENV).expect("start bisect");
    let worktree_path = Path::new(&state.worktree_path);
    std::fs::write(worktree_path.join("untracked.txt"), "dirty\n").expect("untracked file");

    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    repository_mount::wait_until(window, "bisect bar never appeared", |window| {
        support::bounds(window, BISECT_BAR_SELECTOR.to_owned()).is_some()
    });

    click_support::click(window, BISECT_STOP_BUTTON_ID.to_owned());
    repository_mount::wait_until(window, "stop confirmation never appeared", |window| {
        support::bounds(window, BISECT_STOP_CONFIRMATION.selector.to_owned()).is_some()
    });
    click_support::click(window, BISECT_STOP_CONFIRMATION.confirm_id.to_owned());

    for _ in 0..40 {
        support::redraw(window);
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert!(
        worktree_path.exists(),
        "a dirty bisect worktree must not be removed on the first confirmation"
    );
    assert!(
        support::bounds(window, BISECT_STOP_CONFIRMATION.selector.to_owned()).is_some(),
        "the dirty worktree must be confirmed again before removal"
    );

    click_support::click(window, BISECT_STOP_CONFIRMATION.confirm_id.to_owned());
    repository_mount::wait_until(window, "the dirty bisect worktree was never removed", |_| {
        !worktree_path.exists()
    });
}
