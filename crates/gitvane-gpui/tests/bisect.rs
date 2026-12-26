use std::path::Path;

use gitvane_gpui::element_ids::{
    BISECT_AUTOMATIC_BUTTON_ID, BISECT_BAR_SELECTOR, BISECT_GOOD_INPUT_ID, BISECT_PREVIEW_SELECTOR,
    BISECT_RESULT_CLOSE_ID, BISECT_RESULT_SELECTOR, BISECT_RUN_ACCESS_HOST_ID,
    BISECT_RUN_COMMAND_INPUT_ID, BISECT_RUN_CONFIRM_ID, BISECT_RUN_RUN_ID, BISECT_START_ID,
    BISECT_STOP_BUTTON_ID, BISECT_STOP_CONFIRMATION, CONTEXT_MENU_SELECTOR, CONTEXT_SLUG_BISECT,
    GRAPH_LIST_SELECTOR, HISTORY_ACTIONS_ID, HISTORY_BISECT_MENU_ID, PALETTE_FILTER_ID,
    STATE_MENU_ID, commit_bisect_mark_selector, commit_row_selector, context_item_id,
    palette_row_selector,
};
use gitvane_gpui::model::{
    BisectRunLocation, BisectRunModel, BisectRunStage, CommitPullRequestsOutcome,
};
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::shortcuts::OpenCommandPalette;
use gpui::{
    Modifiers, MouseButton, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px,
};
use shared_types::RepositoryAgentChoice;
use shared_types::bisect::{BisectOrigin, BisectPhase, BisectRequest, BisectState, BisectVerdict};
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

fn wait_for_row(window: &mut VisualTestContext, sha: &str) {
    let selector = commit_row_selector(sha);
    repository_mount::wait_until(window, "a commit row never rendered", |window| {
        support::bounds(window, selector.clone()).is_some()
    });
}

fn select_compare_range(window: &mut VisualTestContext, newer: &str, older: &str) {
    wait_for_row(window, newer);
    click_support::click(window, commit_row_selector(newer));
    support::redraw(window);
    wait_for_row(window, older);
    let center =
        support::bounds(window, commit_row_selector(older)).expect("older commit row").center();
    window.simulate_click(center, Modifiers { shift: true, ..Modifiers::none() });
    support::redraw(window);
}

fn start_the_open_preview(window: &mut VisualTestContext) {
    repository_mount::wait_until(window, "the bisect preview never opened", |window| {
        support::bounds(window, BISECT_PREVIEW_SELECTOR.to_owned()).is_some()
    });
    repository_mount::wait_until(window, "the bisect never started", |window| {
        if support::bounds(window, BISECT_START_ID.to_owned()).is_some() {
            click_support::click(window, BISECT_START_ID.to_owned());
        }
        support::bounds(window, BISECT_BAR_SELECTOR.to_owned()).is_some()
    });
}

fn assert_bisect_endpoints(repository: &Path, bad: &str, good: &str) {
    let path = repository.to_str().expect("repository path");
    let states = git_engine::read_bisect_states(path, ENV, &|| Ok(())).expect("bisect states");
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].bad, [bad]);
    assert_eq!(states[0].good, [good]);
}

#[test]
fn starting_a_bisect_from_the_commit_menu_prefills_the_bad_commit() {
    let (root, repository) = fixture(COMMITS);
    let bad = git(&repository, &["rev-parse", "HEAD"]);
    let good = git(&repository, &["rev-parse", "HEAD~4"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());

    wait_for_row(window, &bad);
    let center = support::bounds(window, commit_row_selector(&bad)).expect("bad row").center();
    window.simulate_mouse_down(center, MouseButton::Right, Modifiers::none());
    support::redraw(window);
    repository_mount::wait_until(window, "the context menu never opened", |window| {
        support::bounds(window, CONTEXT_MENU_SELECTOR.to_owned()).is_some()
    });
    click_support::click(window, context_item_id(CONTEXT_SLUG_BISECT).to_string());

    repository_mount::wait_until(window, "the bisect preview never opened", |window| {
        support::bounds(window, BISECT_PREVIEW_SELECTOR.to_owned()).is_some()
    });
    click_support::click(window, BISECT_GOOD_INPUT_ID.to_owned());
    window.simulate_input(&good);
    support::redraw(window);
    repository_mount::wait_until(window, "the bisect never started", |window| {
        if support::bounds(window, BISECT_START_ID.to_owned()).is_some() {
            click_support::click(window, BISECT_START_ID.to_owned());
        }
        support::bounds(window, BISECT_BAR_SELECTOR.to_owned()).is_some()
    });

    assert_bisect_endpoints(&repository, &bad, &good);
}

#[test]
fn starting_a_bisect_from_two_compared_commits_prefills_both_endpoints() {
    let (root, repository) = fixture(COMMITS);
    let newer = git(&repository, &["rev-parse", "HEAD"]);
    let older = git(&repository, &["rev-parse", "HEAD~4"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());

    select_compare_range(window, &newer, &older);
    click_support::click(window, HISTORY_ACTIONS_ID.to_owned());
    repository_mount::wait_until(window, "the history menu never opened", |window| {
        support::bounds(window, HISTORY_BISECT_MENU_ID.to_owned()).is_some()
    });
    click_support::click(window, HISTORY_BISECT_MENU_ID.to_owned());

    start_the_open_preview(window);
    assert_bisect_endpoints(&repository, &newer, &older);
}

#[test]
fn starting_a_bisect_from_the_command_palette_prefills_both_endpoints() {
    let (root, repository) = fixture(COMMITS);
    let newer = git(&repository, &["rev-parse", "HEAD"]);
    let older = git(&repository, &["rev-parse", "HEAD~4"]);
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());

    select_compare_range(window, &newer, &older);
    window.dispatch_action(OpenCommandPalette);
    support::redraw(window);
    click_support::click(window, PALETTE_FILTER_ID.to_owned());
    window.simulate_input("Bisect");
    support::redraw(window);
    let row = palette_row_selector("action-bisect");
    repository_mount::wait_until(window, "the bisect palette row never appeared", |window| {
        support::bounds(window, row.clone()).is_some()
    });
    click_support::click(window, row);

    start_the_open_preview(window);
    assert_bisect_endpoints(&repository, &newer, &older);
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
    click_support::click(window, STATE_MENU_ID.to_owned());
    assert!(support::bounds(window, BISECT_STOP_BUTTON_ID.to_owned()).is_some());
    assert!(
        support::bounds(window, BISECT_AUTOMATIC_BUTTON_ID.to_owned()).is_none(),
        "a bisect started outside GitVane cannot run automatically"
    );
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

fn first_bisect_commit(repository: &Path, bad: &str, good: &str) -> String {
    let text = git(repository, &["rev-list", "--bisect-vars", bad, "--not", good]);
    text.lines()
        .find_map(|line| {
            line.strip_prefix("bisect_rev=").map(|value| value.trim_matches('\'').to_owned())
        })
        .expect("bisect_rev in rev-list --bisect-vars output")
}

#[test]
fn testing_marks_the_remaining_range_but_not_a_commit_outside_it_and_clears_on_stop() {
    let (root, repository) = fixture(COMMITS);
    let bad = git(&repository, &["rev-parse", "HEAD"]);
    let good = git(&repository, &["rev-parse", "HEAD~20"]);
    let outside = git(&repository, &["rev-parse", "HEAD~25"]);
    git(&repository, &["bisect", "start", &bad, &good]);
    let current = first_bisect_commit(&repository, &bad, &good);
    let possible = (1..20)
        .map(|offset| git(&repository, &["rev-parse", &format!("HEAD~{offset}")]))
        .find(|sha| sha != &current)
        .expect("a commit other than the midpoint");

    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());

    wait_for_row(window, &outside);
    repository_mount::wait_until(window, "the possible mark never appeared", |window| {
        support::bounds(window, commit_bisect_mark_selector(&possible)).is_some()
    });
    assert!(
        support::bounds(window, commit_bisect_mark_selector(&outside)).is_none(),
        "a commit outside the good/bad range must not carry a bisect mark"
    );

    git(&repository, &["bisect", "reset"]);
    repository_mount::wait_until(window, "the possible mark never cleared", |window| {
        support::bounds(window, commit_bisect_mark_selector(&possible)).is_none()
    });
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

    click_support::click(window, STATE_MENU_ID.to_owned());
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
    let repository_text = repository.to_str().expect("repository path").to_owned();
    let request = BisectRequest { good, bad, first_parent: false, paths: Vec::new() };
    git_engine::start_bisect(&repository_text, &request, ENV).expect("start bisect");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());

    repository_mount::wait_until(window, "bisect bar never appeared", |window| {
        support::bounds(window, BISECT_BAR_SELECTOR.to_owned()).is_some()
    });

    click_support::click(window, STATE_MENU_ID.to_owned());
    click_support::click(window, BISECT_AUTOMATIC_BUTTON_ID.to_owned());
    repository_mount::wait_until(window, "the access choice was never offered", |window| {
        support::bounds(window, BISECT_RUN_ACCESS_HOST_ID.to_owned()).is_some()
    });
    click_support::click(window, BISECT_RUN_ACCESS_HOST_ID.to_owned());
    support::redraw(window);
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
fn a_changed_repository_choice_refuses_the_location_shown_in_the_form() {
    let (root, repository) = fixture(2);
    let request = BisectRequest {
        good: git(&repository, &["rev-parse", "HEAD~2"]),
        bad: git(&repository, &["rev-parse", "HEAD"]),
        first_parent: false,
        paths: Vec::new(),
    };
    let path = repository.to_str().expect("repository path");
    let state = git_engine::start_bisect(path, &request, ENV).expect("start bisect");
    let tokio = Runtime::new().expect("tokio runtime");
    let (store, session, canonical) = repository_mount::open_store_session(&tokio, root.path());
    let common = session.stack_identity(&canonical).expect("common directory");
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), session);
    for (shown, changed, location) in [
        (
            RepositoryAgentChoice::OnThisComputer,
            RepositoryAgentChoice::InMicroVm,
            BisectRunLocation::Host,
        ),
        (
            RepositoryAgentChoice::InMicroVm,
            RepositoryAgentChoice::OnThisComputer,
            BisectRunLocation::MicroVm,
        ),
    ] {
        workspace_runtime::agent_runs::set_repository_choice(&store, &common, shown)
            .expect("initial choice");
        let mut model = BisectRunModel::default();
        let generation = model.open(state.worktree_path.clone());
        let choice = tokio
            .block_on(runtime.repository_agent_choice(canonical.clone()))
            .expect("load the choice for the form");
        model.resolve_access(generation, Ok(choice));
        assert_eq!(model.stage(), Some(&BisectRunStage::Ready(location)));
        workspace_runtime::agent_runs::set_repository_choice(&store, &common, changed)
            .expect("changed choice");
        let (events, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let (_cancel, run) = runtime.run_bisect_automatic(
            canonical.clone(),
            state.clone(),
            model.location().expect("shown location"),
            "exit 1".to_owned(),
            30,
            events,
        );
        let error =
            tokio.block_on(run).expect_err("a changed location must refuse before execution");
        assert!(matches!(error, shared_errors::Error::Validation { reason }
            if reason.contains("run location changed")));
        assert!(receiver.try_recv().is_err(), "no step may start in a different location");
    }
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
fn continuing_after_a_pause_uses_the_returned_state_and_keeps_counting() {
    let (_root, repository) = fixture(12);
    let path = repository.to_str().expect("repository path");
    let initial = git_engine::start_bisect(
        path,
        &BisectRequest {
            good: git(&repository, &["rev-parse", "HEAD~12"]),
            bad: git(&repository, &["rev-parse", "HEAD"]),
            first_parent: false,
            paths: Vec::new(),
        },
        ENV,
    )
    .expect("start bisect");
    let mut other = initial.clone();
    other.worktree_path.push_str("-other");
    let visible = [other, initial.clone()];
    let mut model = BisectRunModel::default();
    let generation = model.open(initial.worktree_path.clone());
    model.resolve_access(generation, Ok(Some(RepositoryAgentChoice::OnThisComputer)));
    assert_eq!(model.state_for_run(&visible), Some(&initial));
    let started_outside = BisectState { origin: BisectOrigin::Other, ..initial.clone() };
    assert_eq!(model.state_for_run(&[started_outside]), None);
    let (sender, _receiver) = tokio::sync::watch::channel(false);
    model.begin_running(sender);
    let returned = git_engine::step_bisect(
        path,
        &initial.worktree_path,
        initial.current.as_deref().expect("first commit"),
        BisectVerdict::Good,
        ENV,
    )
    .expect("first answer");
    assert_eq!(returned.phase, BisectPhase::Testing);
    assert_ne!(returned.current, initial.current);
    model.record_step_finished("first output");
    let refused = returned.current.clone().expect("later commit");
    model.pause(returned.clone(), refused.clone());
    let (confirmed, _generation) = model.begin_continue().expect("paused run");
    assert_eq!(confirmed, refused);
    assert!(model.begin_continue().is_none(), "a second confirm must not start a second run");
    let continued = model.state_for_run(&visible).expect("same worktree still exists").clone();
    assert_eq!(continued, returned);
    let (sender, _receiver) = tokio::sync::watch::channel(false);
    model.begin_running(sender);
    assert_eq!(model.progress.tested, 1);
    let next = git_engine::step_bisect(
        path,
        &continued.worktree_path,
        continued.current.as_deref().expect("next commit"),
        BisectVerdict::Good,
        ENV,
    )
    .expect("the returned state can continue without a stale-commit error");
    model.record_step_finished("second output");
    assert_eq!(model.progress.tested, 2);
    assert_ne!(next.current, returned.current);
    assert!(model.state_for_run(&visible[..1]).is_none(), "a missing bisect cannot continue");
}

#[test]
fn a_form_closed_while_the_choice_is_saved_stays_closed() {
    let mut model = BisectRunModel::default();
    let generation = model.open("/repo/.bisect-worktree".to_owned());
    model.resolve_access(generation, Ok(None));
    model.pick_access(RepositoryAgentChoice::OnThisComputer);
    let (_choice, saving) = model.begin_access_save().expect("picked choice");
    assert!(model.begin_access_save().is_none());
    model.close();
    assert!(!model.awaits(saving));
    model.open("/repo/.other-worktree".to_owned());
    assert!(!model.awaits(saving), "a save of the closed form must not answer the new one");
}

struct ResultProbe {
    found_commit: String,
    pull_requests: Option<CommitPullRequestsOutcome>,
    tested_scroll: gpui::ScrollHandle,
    candidate_scroll: gpui::ScrollHandle,
    focus: gpui::FocusHandle,
}

impl ResultProbe {
    fn new(
        found_commit: String,
        pull_requests: Option<CommitPullRequestsOutcome>,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        Self {
            found_commit,
            pull_requests,
            tested_scroll: gpui::ScrollHandle::default(),
            candidate_scroll: gpui::ScrollHandle::default(),
            focus: cx.focus_handle(),
        }
    }
}

impl gpui::Render for ResultProbe {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        let result =
            gitvane_gpui::model::BisectResultView::Found { commit: self.found_commit.clone() };
        let handler: gitvane_gpui::atoms::ActionHandler<gitvane_gpui::model::BisectResultAction> =
            std::rc::Rc::new(|_, _| {});
        gitvane_gpui::organisms::bisect_result_modal(
            &gitvane_gpui::organisms::BisectResultProps {
                marks: &[],
                result: &result,
                result_commit: None,
                commit_name: &|sha: &str| sha.to_owned(),
                pull_requests: self.pull_requests.as_ref(),
                revert_target: None,
                revert_confirm: None,
                tested_scroll: &self.tested_scroll,
                candidate_scroll: &self.candidate_scroll,
                focus: &self.focus,
            },
            &handler,
        )
    }
}

fn fake_pull_request() -> CommitPullRequestsOutcome {
    CommitPullRequestsOutcome::Found(vec![
        providers::contract::commit_pull_requests::CommitPullRequest {
            number: 42,
            title: "Fix the regression".to_owned(),
            state: providers::contract::dto::ChangeRequestState::Open,
            web_url: "https://example.test/pr/42".to_owned(),
            merged: false,
            base_branch: "main".to_owned(),
        },
    ])
}

#[test]
fn a_found_commits_pull_request_arriving_does_not_move_the_results_close_button() {
    let mut cx = TestAppContext::single();
    let (_loading, window_loading) =
        cx.add_window_view(|_, cx| ResultProbe::new("deadbeef".to_owned(), None, cx));
    let before = support::bounds(window_loading, BISECT_RESULT_CLOSE_ID.to_owned())
        .expect("close button never rendered while the pull request is loading");

    let (_arrived, window_arrived) = cx.add_window_view(|_, cx| {
        ResultProbe::new("deadbeef".to_owned(), Some(fake_pull_request()), cx)
    });
    let after = support::bounds(window_arrived, BISECT_RESULT_CLOSE_ID.to_owned())
        .expect("close button never rendered once the pull request arrived");

    assert_eq!(before, after, "the close button moved when the pull request result arrived");
}

fn possible_range_state() -> BisectState {
    BisectState {
        worktree_path: "/repo".to_owned(),
        origin: BisectOrigin::Own,
        phase: BisectPhase::Testing,
        terms: shared_types::bisect::BisectTerms::default(),
        current: None,
        good: vec!["good".to_owned()],
        bad: vec!["bad".to_owned()],
        skipped: Vec::new(),
        marks: Vec::new(),
        candidates: Vec::new(),
        more_candidates: false,
        steps_left: None,
        first_parent: false,
        paths: Some(Vec::new()),
    }
}

#[test]
fn a_capped_possible_range_is_silent_and_not_requested_again_until_the_range_changes() {
    use gitvane_gpui::model::BisectPossibleRange;
    use shared_errors::{BisectRejection, Error};

    let mut model = BisectPossibleRange::default();
    let mut state = possible_range_state();
    let (first, _) = model.refresh(Some(&state)).expect("initial request");
    assert!(model.resolve(first, Ok(vec!["possible".to_owned()])).is_none());
    assert_eq!(model.possible().len(), 1);
    state.good.push("another good".to_owned());
    let (capped, _) = model.refresh(Some(&state)).expect("changed range");
    let error = Error::Bisect { reason: BisectRejection::TooManyPossibleCommits };
    assert!(model.resolve(capped, Err(error)).is_none());
    assert_eq!(model.possible().len(), 0);
    assert!(model.refresh(Some(&state)).is_none());
    state.good.push("next good".to_owned());
    assert!(model.refresh(Some(&state)).is_some());
}

#[test]
fn a_failed_possible_range_is_reported_once_and_retried_on_refresh() {
    use gitvane_gpui::model::BisectPossibleRange;
    use shared_errors::Error;

    let mut model = BisectPossibleRange::default();
    let state = possible_range_state();
    let (first, _) = model.refresh(Some(&state)).expect("initial request");
    assert!(model.resolve(first, Ok(vec!["possible".to_owned()])).is_none());
    assert_eq!(model.possible().len(), 1);
    let mut changed = state.clone();
    changed.good.push("another good".to_owned());
    let (failed, _) = model.refresh(Some(&changed)).expect("changed range");
    let failure = || Error::Validation { reason: "unreadable repository".to_owned() };
    assert!(matches!(model.resolve(failed, Err(failure())), Some(Error::Validation { .. })));
    assert_eq!(model.possible().len(), 0);
    assert!(model.resolve(failed, Err(failure())).is_none());
    let (retry, _) = model.refresh(Some(&changed)).expect("retry on next refresh");
    assert!(model.resolve(failed, Ok(vec!["stale".to_owned()])).is_none());
    assert!(model.resolve(retry, Ok(vec!["retried".to_owned()])).is_none());
    assert_eq!(model.possible().len(), 1);
    assert!(model.possible().contains("retried"));
    assert!(model.refresh(Some(&changed)).is_none());
}
