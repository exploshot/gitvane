use std::path::Path;

use gitvane_gpui::element_ids::{
    BISECT_AUTOMATIC_BUTTON_ID, BISECT_BAR_SELECTOR, BISECT_RESULT_SELECTOR,
    BISECT_RUN_ACCESS_HOST_ID, BISECT_RUN_COMMAND_INPUT_ID, BISECT_RUN_CONFIRM_ID,
    BISECT_RUN_RUN_ID, BISECT_STOP_BUTTON_ID, BISECT_STOP_CONFIRMATION, GRAPH_LIST_SELECTOR,
    commit_row_selector,
};
use gitvane_gpui::model::{BisectRunLocation, BisectRunModel, BisectRunStage};
use gpui::{ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px};
use shared_types::RepositoryAgentChoice;
use shared_types::bisect::BisectRequest;
use tokio::runtime::Runtime;

use crate::click_support;
use crate::git_fixture::git;
use crate::repository_mount;
use crate::support;

const ENV: git_engine::GitEnvironmentPolicy = git_engine::GitEnvironmentPolicy::ScrubInherited;
const COMMITS: usize = 120;
const SCROLLED_PIXELS: f32 = 1400.0;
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
    let good = git(&repository, &["rev-parse", "HEAD~80"]);
    let head_row = commit_row_selector(&bad);
    let anchor = git(&repository, &["rev-parse", "HEAD~58"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    repository_mount::wait_until(window, "history never settled", |window| {
        support::bounds(window, head_row.clone()).is_some()
            && dashboard
                .read_with(&*window, |dashboard, cx| dashboard.jobs().read(cx).active_count() == 0)
    });
    let list = support::bounds(window, GRAPH_LIST_SELECTOR.to_owned()).expect("graph list");
    window.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-SCROLLED_PIXELS))),
        ..ScrollEvent::default()
    });
    support::redraw(window);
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

#[test]
fn an_automatic_run_from_the_bar_reaches_the_result_modal() {
    let (root, repository) = fixture(2);
    let bad = git(&repository, &["rev-parse", "HEAD"]);
    let good = git(&repository, &["rev-parse", "HEAD~2"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());

    git(&repository, &["bisect", "start", &bad, &good]);
    repository_mount::wait_until(window, "bisect bar never appeared", |window| {
        support::bounds(window, BISECT_BAR_SELECTOR.to_owned()).is_some()
    });

    click_support::click(window, BISECT_AUTOMATIC_BUTTON_ID.to_owned());
    repository_mount::wait_until(window, "the access choice was never offered", |window| {
        support::bounds(window, BISECT_RUN_ACCESS_HOST_ID.to_owned()).is_some()
    });
    click_support::click(window, BISECT_RUN_ACCESS_HOST_ID.to_owned());
    click_support::click(window, BISECT_RUN_CONFIRM_ID.to_owned());
    repository_mount::wait_until(window, "the run form never appeared", |window| {
        support::bounds(window, BISECT_RUN_COMMAND_INPUT_ID.to_owned()).is_some()
    });

    click_support::click(window, BISECT_RUN_COMMAND_INPUT_ID.to_owned());
    window.simulate_input("exit 1");
    support::redraw(window);
    click_support::click(window, BISECT_RUN_RUN_ID.to_owned());

    repository_mount::wait_until(window, "the automatic run never reached a result", |window| {
        support::bounds(window, BISECT_RESULT_SELECTOR.to_owned()).is_some()
    });
}

#[test]
fn opening_the_run_form_resets_it_and_starts_resolving_access() {
    let mut model = BisectRunModel::default();
    assert!(!model.is_open());
    let generation = model.open("/repo/.bisect-worktree".to_owned());
    assert!(model.is_open());
    assert_eq!(model.worktree_path(), "/repo/.bisect-worktree");
    assert_eq!(model.stage(), Some(&BisectRunStage::Resolving));
    assert!(model.command.is_empty());
    assert!(model.picked_access().is_none());

    model.resolve_access(generation, Ok(None));
    assert_eq!(model.stage(), Some(&BisectRunStage::AskAccess));
}

#[test]
fn resolving_an_existing_choice_goes_straight_to_the_form() {
    let mut model = BisectRunModel::default();
    let generation = model.open("/repo/.bisect-worktree".to_owned());
    model.resolve_access(generation, Ok(Some(RepositoryAgentChoice::OnThisComputer)));
    assert_eq!(model.stage(), Some(&BisectRunStage::Ready(BisectRunLocation::Host)));
}

#[test]
fn resolving_not_allowed_or_an_error_blocks_the_run() {
    let mut model = BisectRunModel::default();
    let generation = model.open("/repo/.bisect-worktree".to_owned());
    model.resolve_access(generation, Ok(Some(RepositoryAgentChoice::NotAllowed)));
    assert!(matches!(model.stage(), Some(BisectRunStage::Blocked(_))));

    let generation = model.open("/repo/.bisect-worktree".to_owned());
    model.resolve_access(generation, Err("remote repository"));
    assert_eq!(model.stage(), Some(&BisectRunStage::Blocked("remote repository")));
}

#[test]
fn a_stale_resolution_generation_is_ignored() {
    let mut model = BisectRunModel::default();
    let first = model.open("/repo/.bisect-worktree".to_owned());
    let second = model.begin_resolve();
    model.resolve_access(first, Ok(Some(RepositoryAgentChoice::OnThisComputer)));
    assert_eq!(
        model.stage(),
        Some(&BisectRunStage::Resolving),
        "a stale generation must not change the stage"
    );
    model.resolve_access(second, Ok(None));
    assert_eq!(model.stage(), Some(&BisectRunStage::AskAccess));
}

#[test]
fn starting_needs_a_non_empty_command_and_a_valid_time_limit() {
    let mut model = BisectRunModel::default();
    model.open("/repo/.bisect-worktree".to_owned());
    assert!(!model.can_start(), "an empty command must not be startable");
    model.set_command("  ".to_owned());
    assert!(!model.can_start());
    model.set_command("exit 0".to_owned());
    assert!(model.can_start(), "a freshly opened form already has a valid default time limit");
    model.set_timeout_secs_text("not a number".to_owned());
    assert!(!model.can_start());
    model.set_timeout_secs_text("0".to_owned());
    assert!(!model.can_start(), "zero seconds is not a valid time limit");
    model.set_timeout_secs_text("30".to_owned());
    assert!(model.can_start());
}

#[test]
fn pausing_and_confirming_returns_to_running() {
    let mut model = BisectRunModel::default();
    let (sender, _receiver) = tokio::sync::watch::channel(false);
    model.begin_running(sender);
    assert_eq!(model.stage(), Some(&BisectRunStage::Running));
    model.pause("deadbeef".to_owned());
    assert_eq!(model.stage(), Some(&BisectRunStage::Paused { commit_oid: "deadbeef".to_owned() }));
    model.retry_after_pause();
    assert_eq!(model.stage(), Some(&BisectRunStage::Running));
}
