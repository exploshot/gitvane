use std::collections::HashSet;

use gitvane_core::repository_pull_requests::{NotLinkedReason, RepositoryPullRequests};
use gitvane_gpui::atoms::ClickHandler;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::SCROLLBAR_OVERLAY_SELECTOR;
use gitvane_gpui::model::{
    AccountViews, CiInsightsBody, PullRequestRowView, PullRequestStateFilter,
    RepositoryOfflineMarks, RepositoryPullRequestsBody, RepositoryPullRequestsModel, ReviewBucket,
    ReviewVerdict, SEARCH_WALK_MAX_PAGES, body_block, ci_unavailable_line, qualifier_names,
    sync_outcome, verdict_block,
};
use gitvane_gpui::organisms::pull_request_browser;
use gpui::{
    App, Context, IntoElement, Render, ScrollHandle, TestAppContext, Window, div, prelude::*,
};
use pull_request_support::{CI_LABEL, FULL_PATH, NOW, pull_request};
use shared_types::pr_query::{PrQuery, PrQueryRange, PrQueryReview, PrQueryState};
use shared_types::provider::ProviderReviewAction;
use shared_types::pull_request_ipc::{
    PrCacheFreshness, PrReviewDecision, PrSyncStatus, PrSyncSummary, PullRequestReviewerDisplay,
    PullRequestReviewerDisplayKind, PullRequestReviewerDisplayState,
};
use shared_types::saved_pr_view_ipc::{SavedPrViewDto, SavedPrViewOrigin};
use shared_types::team_membership::PrTeamMembershipStatus;
use shared_types::{
    CiCheckTrend, CiDurationPoint, CiInsights, CiInsightsReport, CiInsightsUnavailableReason,
    CiSlowJob, StaleRemoteUrl,
};

use crate::pull_request_support;
use crate::support;

const NUMBER_FIRST: i32 = 7;
const NUMBER_SECOND: i32 = 9;
const STALE_FROM: &str = "octo/old";
const BRANCH: &str = "main";
const VIEW_AUTHOR: &str = "octocat";
const OWN_VIEW: &str = "mine here";
const OTHER_VIEW: &str = "mine elsewhere";
const OTHER_REPOSITORY: &str = "someone/else";
const SECONDS_PER_DAY: i64 = 86_400;

const DAY_START: i64 = 1_704_067_200;

const MIN_SAVED_CASES: usize = 30;
const MIXED_VIEW: &str = "mixed fields";
const OTHER_ID_VIEW: &str = "other id";
const CHECK_NAME: &str = "unit";
const JOB_NAME: &str = "build";
const JOB_SECONDS: u64 = 95;
const OBSERVED_ATTEMPTS: u32 = 12;
const OBSERVED_HEADS: u32 = 4;
const FLAKE_PERCENT: u32 = 25;
const EXPECTED_ROWS: usize = 2;
const FIRST_KEY: u64 = 7;
const NEXT_PAGE_BASE: i32 = 100;
const PARENT_NUMBER: i32 = 500;
const PARENT_BRANCH: &str = "parent-branch";
const PARENT_AUTHOR: &str = "parent-author";
const REREQUESTED_REVIEWER: &str = "reviewer";
const BLOCKING_REVIEWER: &str = "blocker";
const REVIEW_REQUIRED_QUERY: &str = "review:required";
const REJECTED_NUMBERS: [i32; 2] = [0, -3];

fn next_not_linked(reason: NotLinkedReason) -> Option<NotLinkedReason> {
    match reason {
        NotLinkedReason::Unavailable => Some(NotLinkedReason::Superseded),
        NotLinkedReason::Superseded => Some(NotLinkedReason::RemoteSession),
        NotLinkedReason::RemoteSession => Some(NotLinkedReason::UnrecognizedRemotes),
        NotLinkedReason::UnrecognizedRemotes => Some(NotLinkedReason::UnconnectedHost),
        NotLinkedReason::UnconnectedHost => Some(NotLinkedReason::UnconnectedAccount),
        NotLinkedReason::UnconnectedAccount => Some(NotLinkedReason::UnverifiedCandidate),
        NotLinkedReason::UnverifiedCandidate => Some(NotLinkedReason::SignInRequired),
        NotLinkedReason::SignInRequired => Some(NotLinkedReason::CredentialStoreUnavailable),
        NotLinkedReason::CredentialStoreUnavailable => None,
    }
}

fn next_ci(reason: CiInsightsUnavailableReason) -> Option<CiInsightsUnavailableReason> {
    match reason {
        CiInsightsUnavailableReason::RepositoryUnavailable => {
            Some(CiInsightsUnavailableReason::RemoteSession)
        }
        CiInsightsUnavailableReason::RemoteSession => {
            Some(CiInsightsUnavailableReason::ProviderUnavailable)
        }
        CiInsightsUnavailableReason::ProviderUnavailable => {
            Some(CiInsightsUnavailableReason::NoCheckHistory)
        }
        CiInsightsUnavailableReason::NoCheckHistory => {
            Some(CiInsightsUnavailableReason::HistoryIncomplete)
        }
        CiInsightsUnavailableReason::HistoryIncomplete => None,
    }
}

fn chain<T: Copy>(first: T, next: fn(T) -> Option<T>) -> Vec<T> {
    let mut all = vec![first];
    while let Some(following) = next(all[all.len() - 1]) {
        all.push(following);
    }
    all
}

fn load(model: &mut RepositoryPullRequestsModel, loaded: &RepositoryPullRequests) {
    let generation = model.begin_load();
    model.apply_loaded(generation, loaded, NOW).expect("load applies");
}

fn linked(truncated: bool, stale: bool) -> RepositoryPullRequests {
    let mut listing = pull_request_support::linked_listing(vec![
        pull_request(NUMBER_FIRST, true),
        pull_request(NUMBER_SECOND, false),
    ]);
    listing.stale_remote_url = stale.then(|| StaleRemoteUrl {
        remote_full_path: STALE_FROM.to_owned(),
        current_full_path: FULL_PATH.to_owned(),
    });
    listing.page.truncated = truncated;
    RepositoryPullRequests::Linked(Box::new(listing))
}

fn report() -> CiInsights {
    CiInsights::Ready(CiInsightsReport {
        repository_id: "repo".to_owned(),
        branch: BRANCH.to_owned(),
        observed_attempts: OBSERVED_ATTEMPTS,
        checks: vec![CiCheckTrend {
            name: CHECK_NAME.to_owned(),
            observed_heads: OBSERVED_HEADS,
            flaky_heads: 1,
            flake_rate_percent: Some(FLAKE_PERCENT),
            duration_trend: vec![CiDurationPoint {
                head_oid: "head".to_owned(),
                completed_at_seconds: NOW,
                duration_seconds: JOB_SECONDS,
                conclusion: None,
                attempt: None,
            }],
            head_durations: Vec::new(),
            check_id: None,
            workflow: None,
        }],
        diagnostics: Vec::new(),
        slowest_jobs: vec![CiSlowJob {
            name: JOB_NAME.to_owned(),
            head_oid: "head".to_owned(),
            duration_seconds: JOB_SECONDS,
        }],
    })
}

#[test]
fn linked_rows_carry_reference_pills_and_notices() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(true, true));
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body expected");
    };
    assert_eq!(view.rows.len(), EXPECTED_ROWS);
    let stale = view.stale_remote.clone().expect("stale remote line");
    assert!(stale.contains(STALE_FROM) && stale.contains(FULL_PATH));
    let first = &view.rows[0];
    assert_eq!(first.reference, format!("{FULL_PATH} #{NUMBER_FIRST}"));
    assert_eq!(first.number, FIRST_KEY);
    assert!(first.pills.iter().any(|pill| pill.label == copy::PR_DRAFT));
    assert!(first.pills.iter().any(|pill| pill.label == CI_LABEL));
    assert!(!view.rows[1].pills.iter().any(|pill| pill.label == copy::PR_DRAFT));
    let keys: HashSet<_> = view.rows.iter().map(|row| row.key.clone()).collect();
    assert_eq!(keys.len(), EXPECTED_ROWS);
}

#[test]
fn not_linked_reasons_have_distinct_copy() {
    let reasons = chain(NotLinkedReason::Unavailable, next_not_linked);
    let lines: HashSet<_> = reasons
        .iter()
        .map(|reason| {
            let mut model = RepositoryPullRequestsModel::default();
            load(&mut model, &RepositoryPullRequests::NotLinked(*reason));
            let Some(RepositoryPullRequestsBody::Notice { detail, .. }) = model.body() else {
                panic!("notice body expected");
            };
            detail.clone().expect("reason detail")
        })
        .collect();
    assert!(!reasons.is_empty());
    assert_eq!(lines.len(), reasons.len());
}

fn offline_linked() -> RepositoryPullRequests {
    let RepositoryPullRequests::Linked(mut linked) = linked(false, false) else {
        panic!("linked fixture");
    };
    linked.page.freshness = PrCacheFreshness::Offline;
    RepositoryPullRequests::Linked(linked)
}

#[test]
fn a_load_that_lands_mid_sync_starts_one_more_sync_when_it_ends() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &offline_linked());
    assert!(model.begin_sync().is_some());
    load(&mut model, &offline_linked());
    assert!(model.begin_auto_sync().is_none());
    assert!(model.syncing());
    assert!(model.finish_sync().is_some());
    assert!(model.syncing());
    assert!(model.finish_sync().is_none());
    assert!(!model.syncing());
}

#[test]
fn a_sync_that_ends_without_a_pending_load_starts_nothing() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &offline_linked());
    assert!(model.begin_sync().is_some());
    assert!(model.finish_sync().is_none());
    assert!(!model.syncing());
}

#[test]
fn beginning_a_load_drops_the_stale_repository_at_once() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    assert!(model.begin_sync().is_some());
    model.finish_sync();
    model.begin_load();
    assert!(model.begin_sync().is_none());
    assert!(model.select(FIRST_KEY).is_none());
}

#[test]
fn selecting_a_row_requires_a_linked_repository() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Local(Vec::new()));
    assert!(model.select(FIRST_KEY).is_none());
    load(&mut model, &linked(false, false));
    let selected = model.select(FIRST_KEY);
    assert!(selected.is_some());
    assert_eq!(model.ci(), Some(&CiInsightsBody::Loading));
}

#[test]
fn ci_insights_render_sample_checks_and_slowest_jobs() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    let number = FIRST_KEY;
    let _ = model.select(number);
    model.apply_ci(number, CiInsightsBody::from_insights(&report()).expect("ci body"));
    let Some(CiInsightsBody::Ready(view)) = model.ci() else {
        panic!("ready ci body expected");
    };
    assert_eq!(model.ci(), Some(&CiInsightsBody::from_insights(&report()).expect("ci body")));
    assert_eq!(view.checks.len(), 1);
    assert_eq!(view.slow.len(), 1);
    model.apply_ci(number + 1, CiInsightsBody::from_insights(&report()).expect("ci body"));
    assert!(matches!(model.ci(), Some(CiInsightsBody::Ready(_))));
}

#[test]
fn ci_unavailable_reasons_have_distinct_copy() {
    let reasons = chain(CiInsightsUnavailableReason::RepositoryUnavailable, next_ci);
    let lines: HashSet<_> = reasons.iter().map(|reason| ci_unavailable_line(*reason)).collect();
    assert!(!reasons.is_empty());
    assert_eq!(lines.len(), reasons.len());
    assert!(reasons.iter().all(|reason| {
        CiInsightsBody::from_insights(&CiInsights::Unavailable { reason: *reason }).ok()
            == Some(CiInsightsBody::Unavailable)
    }));
}

#[test]
fn non_positive_provider_numbers_are_rejected() {
    let mut checked = 0;
    for number in REJECTED_NUMBERS {
        let mut loaded = linked(false, false);
        if let RepositoryPullRequests::Linked(linked) = &mut loaded {
            linked.page.items[0] = pull_request(number, false);
        }
        let mut model = RepositoryPullRequestsModel::default();
        let generation = model.begin_load();
        assert!(model.apply_loaded(generation, &loaded, NOW).is_err());
        assert!(model.body().is_none());
        checked += 1;
    }
    assert_eq!(checked, REJECTED_NUMBERS.len());
}

#[test]
fn a_superseded_load_cannot_overwrite_a_newer_one() {
    let mut model = RepositoryPullRequestsModel::default();
    let older = model.begin_load();
    let newer = model.begin_load();
    model.apply_loaded(newer, &RepositoryPullRequests::Local(Vec::new()), NOW).expect("newer");
    model.apply_loaded(older, &linked(false, false), NOW).expect("older ignored");
    assert!(matches!(model.body(), Some(RepositoryPullRequestsBody::Local(_))));
    model.fail_load(older);
    assert!(model.body().is_some());
}

#[test]
fn sync_outcomes_cover_every_summary_variant() {
    let synced = |status| PrSyncSummary::Synced {
        pages_walked: 1,
        status,
        provider_account_id: "account".to_owned(),
        team_membership: PrTeamMembershipStatus::Refreshed { teams: 0 },
        skipped: 0,
    };
    let cases = [
        (synced(PrSyncStatus::Complete), None, true),
        (synced(PrSyncStatus::Partial), Some(copy::REPO_PR_SYNC_PARTIAL), true),
        (synced(PrSyncStatus::Failed), Some(copy::REPO_PR_SYNC_FAILED_STATUS), true),
        (PrSyncSummary::Unsupported, Some(copy::REPO_PR_SYNC_UNSUPPORTED), false),
    ];
    let mut checked = 0;
    for (summary, notice, reload) in &cases {
        let outcome = sync_outcome(summary);
        assert_eq!((outcome.notice, outcome.reload), (*notice, *reload));
        checked += 1;
    }
    assert_eq!(checked, cases.len());
}

#[test]
fn closing_drops_a_load_that_was_started_before_and_its_failure() {
    let mut model = RepositoryPullRequestsModel::default();
    let generation = model.begin_load();
    model.close();
    model.apply_loaded(generation, &linked(true, true), NOW).expect("stale load is dropped");
    assert!(model.body().is_none());
    assert!(!model.fail_load(generation));
    assert!(model.body().is_none());
    let current = model.begin_load();
    assert!(model.fail_load(current));
    assert!(model.body().is_none());
}

#[test]
fn a_reload_keeps_the_loaded_rows_and_a_failed_reload_does_too() {
    let mut model = RepositoryPullRequestsModel::default();
    assert!(model.body().is_none());
    load(&mut model, &linked(false, false));
    let generation = model.begin_load();
    assert!(
        matches!(model.body(), Some(RepositoryPullRequestsBody::Linked(view)) if !view.rows.is_empty())
    );
    assert!(model.fail_load(generation));
    assert!(
        matches!(model.body(), Some(RepositoryPullRequestsBody::Linked(view)) if !view.rows.is_empty())
    );
}

#[test]
fn a_paged_reload_without_the_selected_row_keeps_the_selection_and_its_detail() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    assert!(model.select(FIRST_KEY).is_some());
    let RepositoryPullRequests::Linked(mut reloaded) = linked(false, false) else {
        unreachable!("linked fixture is linked");
    };
    reloaded.page.items = vec![pull_request(NUMBER_SECOND, false)];
    reloaded.page.returned = reloaded.page.items.len();
    reloaded.page.limit = u32::try_from(reloaded.page.returned).expect("one-row page");
    let generation = model.begin_reload();
    model
        .apply_loaded(generation, &RepositoryPullRequests::Linked(reloaded), NOW)
        .expect("reload applies");
    assert_eq!(model.selected_row().map(|row| row.number), Some(FIRST_KEY));
    assert_eq!(model.ci(), Some(&CiInsightsBody::Loading));
}

#[test]
fn changing_the_state_pill_shows_no_rows_until_loaded_and_restores_cached_rows() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    assert!(model.select(FIRST_KEY).is_some());
    assert!(!model.set_state_filter(PullRequestStateFilter::Open));
    assert!(matches!(model.body(), Some(RepositoryPullRequestsBody::Linked(_))));
    assert!(model.set_state_filter(PullRequestStateFilter::Closed));
    assert!(matches!(
        model.body(),
        Some(RepositoryPullRequestsBody::Linked(view)) if view.rows.is_empty() && view.loading
    ));
    assert!(model.selected_row().is_none());
    let generation = model.begin_reload();
    assert!(model.fail_load(generation));
    assert!(matches!(
        model.body(),
        Some(RepositoryPullRequestsBody::Linked(view)) if !view.loading
    ));
    assert!(model.set_state_filter(PullRequestStateFilter::Open));
    assert!(matches!(
        model.body(),
        Some(RepositoryPullRequestsBody::Linked(view)) if !view.rows.is_empty()
    ));
}

#[test]
fn load_more_rejects_a_page_that_is_not_the_next_one() {
    let mut model = RepositoryPullRequestsModel::default();
    let RepositoryPullRequests::Linked(mut full) = linked(false, false) else {
        panic!("linked fixture");
    };
    full.page.limit = EXPECTED_ROWS as u32;
    load(&mut model, &RepositoryPullRequests::Linked(full.clone()));
    let (generation, _, next) = model.begin_load_more().expect("more pages");
    assert_eq!(next, 1);
    let mut skipped = full.page.clone();
    skipped.page = 2;
    skipped.items = vec![pull_request(NUMBER_SECOND + 1, false)];
    model.apply_page(generation, &skipped, NOW).expect("page applies");
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    assert_eq!(view.rows.len(), EXPECTED_ROWS);
    assert!(!view.paging);
}

#[test]
fn a_search_walks_further_pages_up_to_the_budget() {
    let mut model = RepositoryPullRequestsModel::default();
    let RepositoryPullRequests::Linked(mut full) = linked(false, false) else {
        panic!("linked fixture");
    };
    full.page.limit = EXPECTED_ROWS as u32;
    load(&mut model, &RepositoryPullRequests::Linked(full.clone()));
    assert!(model.begin_search_walk().is_none());
    model.set_query("change".to_owned());
    let mut walked = 0_u32;
    while let Some((generation, _, page)) = model.begin_search_walk() {
        let mut next = full.page.clone();
        next.page = page;
        let base = NEXT_PAGE_BASE + i32::try_from(page).expect("page fits") * 10;
        next.items =
            (0..EXPECTED_ROWS as i32).map(|offset| pull_request(base + offset, false)).collect();
        model.apply_page(generation, &next, NOW).expect("page applies");
        walked += 1;
    }
    assert!(walked > 0);
    assert_eq!(walked, SEARCH_WALK_MAX_PAGES);
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    assert_eq!(view.rows.len(), EXPECTED_ROWS * (walked as usize + 1));
}

#[test]
fn verdicts_follow_pull_request_state_and_offered_actions() {
    let offered = [ProviderReviewAction::Comment, ProviderReviewAction::Approve];
    let verdicts = ReviewVerdict::ALL;
    assert!(verdicts.len() >= 3);
    let blocked: Vec<_> =
        verdicts.iter().map(|verdict| verdict_block(*verdict, true, Some(&offered))).collect();
    assert_eq!(blocked, vec![None, None, Some(copy::REVIEW_VERDICT_NOT_OFFERED)]);
    assert_eq!(
        verdict_block(ReviewVerdict::Approve, false, Some(&offered)),
        Some(copy::REVIEW_VERDICT_NOT_OPEN)
    );
    assert_eq!(verdict_block(ReviewVerdict::RequestChanges, true, None), None);
    assert_eq!(body_block(ReviewVerdict::Comment, "  "), Some(copy::REVIEW_COMMENT_BODY_REQUIRED));
    assert_eq!(body_block(ReviewVerdict::Approve, ""), None);
}

struct ListHost {
    scroll: ScrollHandle,
}

impl Render for ListHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let on_row = |_: &PullRequestRowView| -> ClickHandler {
            Box::new(|_: &gpui::ClickEvent, _: &mut Window, _: &mut App| {})
        };
        div().size_full().flex().flex_col().child(pull_request_browser(
            &[],
            None,
            false,
            &RepositoryOfflineMarks::default(),
            NOW,
            &self.scroll,
            &on_row,
        ))
    }
}

#[test]
fn the_pull_request_list_renders_inside_the_scrollbar_frame() {
    let mut cx = TestAppContext::single();
    let (_host, window) = cx.add_window_view(|_, _| ListHost { scroll: ScrollHandle::new() });
    support::redraw(window);
    let overlay = support::bounds(window, SCROLLBAR_OVERLAY_SELECTOR.to_owned());
    let overlay = overlay.expect("the list should carry a scrollbar overlay");
    assert!(overlay.size.height > gpui::px(0.0));
}

mod github_merge {
    use super::*;
    use gitvane_gpui::model::{
        PullRequestBarAction as Click, PullRequestBarEffect as Effect, PullRequestBarState,
        PullRequestCommand, PullRequestControl, PullRequestHead, ReviewVerdict, control_block,
    };
    use shared_errors::Error;
    use shared_types::provider::{
        ProviderKind, ProviderMergeMethod as Method, ProviderMergeMode as Mode,
        ProviderMergeOptions as Options, ProviderPullRequestAction as Action,
    };

    fn row() -> PullRequestRowView {
        let mut model = RepositoryPullRequestsModel::default();
        load(&mut model, &linked(false, false));
        model.select(FIRST_KEY).expect("linked selection");
        let mut row = model.selected_row().expect("selected PR").clone();
        row.provider_kind = Some(ProviderKind::GitHub);
        row.detail.draft = false;
        row.head = Some(PullRequestHead { oid: "abc".into(), branch: "topic".into() });
        row
    }

    fn set_mode(bar: &mut PullRequestBarState, row: &PullRequestRowView, mode: Mode) {
        let revision = bar.begin_merge_options(row, true).expect("request");
        let methods = match mode {
            Mode::Direct | Mode::EnableAuto => vec![Method::Squash],
            _ => vec![],
        };
        bar.finish_merge_options(revision, Ok(Options { mode, methods, admin_direct: false }));
    }

    #[test]
    fn open_pull_request_by_someone_else_offers_the_verdict_controls() {
        let mut row = row();
        row.detail.state = Some(PrQueryState::Open);
        row.viewer.authored = false;
        let mut bar = PullRequestBarState::default();
        assert!(PullRequestControl::Review.applies_to(&row));
        assert_eq!(
            control_block(PullRequestControl::Review, &row, &bar.view_for(&row, true)),
            None
        );
        assert!(matches!(
            bar.apply(Click::OpenVerdict(ReviewVerdict::RequestChanges), &row, true),
            Effect::None
        ));
        assert!(matches!(bar.apply(Click::SubmitVerdict, &row, true), Effect::Refused(_)));
        bar.apply(Click::OpenVerdict(ReviewVerdict::Approve), &row, true);
        let Effect::Run(PullRequestCommand::Review(command)) =
            bar.apply(Click::SubmitVerdict, &row, true)
        else {
            panic!("expected a review submission")
        };
        assert_eq!(command.submit.action, ProviderReviewAction::Approve);
        assert!(matches!(bar.apply(Click::SubmitVerdict, &row, true), Effect::Refused(_)));
        row.viewer.authored = true;
        assert!(!PullRequestControl::Review.applies_to(&row));
    }

    #[test]
    fn an_open_non_draft_pull_request_converts_to_draft_and_a_draft_refuses() {
        let mut row = row();
        row.detail.state = Some(PrQueryState::Open);
        let mut bar = PullRequestBarState::default();
        assert!(PullRequestControl::ConvertToDraft.applies_to(&row));
        let Effect::Run(PullRequestCommand::Action(request)) =
            bar.apply(Click::ConvertToDraft, &row, false)
        else {
            panic!("expected a convert to draft action")
        };
        assert_eq!(request.action, Action::ConvertToDraft);
        bar.finish(true);
        row.detail.draft = true;
        assert!(!PullRequestControl::ConvertToDraft.applies_to(&row));
        assert!(PullRequestControl::MarkReady.applies_to(&row));
        assert!(matches!(bar.apply(Click::ConvertToDraft, &row, false), Effect::Refused(_)));
    }

    #[test]
    fn only_the_confirmed_github_action_is_dispatched() {
        let mut row = row();
        row.detail.failed_checks = Some(1);
        for (mode, action, label) in [
            (Mode::Direct, Action::Merge { method: Method::Squash }, copy::PR_ACTION_BUTTON_SQUASH),
            (
                Mode::EnableAuto,
                Action::EnableAutoMerge { method: Some(Method::Squash) },
                copy::PR_AUTO_SQUASH,
            ),
            (Mode::EnableAutoQueue, Action::EnableAutoMerge { method: None }, copy::PR_AUTO_QUEUE),
            (Mode::DisableAuto, Action::DisableAutoMerge, copy::PR_DISABLE_AUTO),
            (Mode::Enqueue, Action::Enqueue, copy::PR_ENQUEUE),
            (Mode::Dequeue, Action::Dequeue, copy::PR_DEQUEUE),
        ] {
            let mut bar = PullRequestBarState::default();
            set_mode(&mut bar, &row, mode);
            let view = bar.view_for(&row, false);
            if matches!(mode, Mode::Direct | Mode::EnableAuto) {
                assert_eq!(view.merge_method, Method::Squash);
                assert!(matches!(
                    bar.apply(Click::Merge(Method::Rebase), &row, false),
                    Effect::Refused(_)
                ));
            }
            assert_eq!(view.merge_label(view.merge_method), label);
            assert!(matches!(
                bar.apply(Click::Merge(view.merge_method), &row, false),
                Effect::None
            ));
            assert_eq!(bar.confirmation(&row).expect("confirmation").confirm, label);
            let Effect::Run(PullRequestCommand::Action(request)) =
                bar.apply(Click::Confirm, &row, false)
            else {
                panic!("expected a confirmed action")
            };
            assert_eq!(request.expected_head, "abc");
            assert_eq!(request.action, action);
        }
    }

    #[test]
    fn unavailable_or_stale_options_never_fall_back_to_direct_merge() {
        let mut row = row();
        let mut bar = PullRequestBarState::default();
        let click = Click::Merge(Method::Squash);
        let old = bar.begin_merge_options(&row, false).unwrap();
        bar.reset();
        let current = bar.begin_merge_options(&row, false).unwrap();
        bar.finish_merge_options(
            old,
            Ok(Options { mode: Mode::Direct, methods: vec![Method::Squash], admin_direct: false }),
        );
        assert!(matches!(bar.apply(click.clone(), &row, true), Effect::Refused(_)));
        bar.finish_merge_options(
            current,
            Err(Error::Validation { reason: "merge options".to_owned() }),
        );
        assert!(matches!(bar.apply(click.clone(), &row, true), Effect::Refused(_)));
        set_mode(&mut bar, &row, Mode::Blocked);
        assert!(matches!(bar.apply(click.clone(), &row, true), Effect::Refused(_)));
        set_mode(&mut bar, &row, Mode::Direct);
        assert!(bar.begin_merge_options(&row, false).is_none());
        bar.finish(true);
        let refreshing = bar.begin_merge_options(&row, false).unwrap();
        assert!(matches!(bar.apply(click.clone(), &row, true), Effect::Refused(_)));
        bar.finish_merge_options(
            refreshing,
            Err(Error::Validation { reason: "merge options".to_owned() }),
        );
        set_mode(&mut bar, &row, Mode::EnableAuto);
        bar.apply(click.clone(), &row, true);
        set_mode(&mut bar, &row, Mode::Direct);
        assert!(matches!(bar.apply(Click::Confirm, &row, true), Effect::None));
        bar.apply(click, &row, true);
        row.head.as_mut().unwrap().oid = "def".into();
        assert!(bar.confirmation(&row).is_none());
        assert!(matches!(bar.apply(Click::Confirm, &row, true), Effect::Refused(_)));
    }

    #[test]
    fn merge_options_fetch_once_per_head_until_head_changes() {
        let mut row = row();
        let mut bar = PullRequestBarState::default();
        let first = bar.begin_merge_options(&row, false).unwrap();
        assert!(bar.begin_merge_options(&row, false).is_none());
        bar.finish_merge_options(
            first,
            Ok(Options { mode: Mode::Direct, methods: vec![Method::Squash], admin_direct: false }),
        );
        assert!(bar.begin_merge_options(&row, false).is_none());
        row.head.as_mut().unwrap().oid = "def".into();
        assert!(bar.begin_merge_options(&row, false).is_some());
        let blocked = bar.begin_merge_options(&row, false);
        assert!(blocked.is_none());
        set_mode(&mut bar, &row, Mode::Blocked);
        assert!(bar.begin_merge_options(&row, false).is_some());
        set_mode(&mut bar, &row, Mode::Direct);
        assert!(bar.begin_merge_options(&row, false).is_none());
        assert!(bar.begin_merge_options(&row, true).is_some());
    }

    #[test]
    fn gitlab_keeps_existing_direct_merge_and_check_guards() {
        let mut row = row();
        row.provider_kind = Some(ProviderKind::GitLab);
        let mut bar = PullRequestBarState::default();
        assert!(bar.begin_merge_options(&row, false).is_none());
        row.detail.failed_checks = Some(1);
        assert!(matches!(bar.apply(Click::Merge(Method::Squash), &row, false), Effect::Refused(_)));
        row.detail.failed_checks = Some(0);
        bar.apply(Click::Merge(Method::Squash), &row, false);
        assert!(matches!(bar.apply(Click::Confirm, &row, false), Effect::Run(_)));
    }
}

fn repository_view(name: &str, repository: &str) -> SavedPrViewDto {
    SavedPrViewDto {
        id: name.to_owned(),
        provider_account_id: "account".to_owned(),
        name: name.to_owned(),
        filter: PrQuery::And(vec![
            PrQuery::RepoPattern(repository.to_owned()),
            PrQuery::Author(VIEW_AUTHOR.to_owned()),
        ]),
        sort_order: 0,
        updated_at: NOW,
        origin: SavedPrViewOrigin::Custom,
    }
}

fn mixed_fields_view() -> SavedPrViewDto {
    SavedPrViewDto {
        filter: PrQuery::Or(vec![
            PrQuery::Author(VIEW_AUTHOR.to_owned()),
            PrQuery::Label(CHECK_NAME.to_owned()),
        ]),
        ..repository_view(MIXED_VIEW, FULL_PATH)
    }
}

#[test]
fn saved_views_resolve_the_repo_term_against_the_open_repository_without_messages() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    model.apply_account_views(Some(AccountViews {
        account_id: "account".to_owned(),
        views: vec![
            repository_view(OWN_VIEW, &FULL_PATH.to_uppercase()),
            repository_view(OTHER_VIEW, OTHER_REPOSITORY),
            mixed_fields_view(),
            SavedPrViewDto {
                filter: PrQuery::RepoIdEquals(OTHER_REPOSITORY.to_owned()),
                ..repository_view(OTHER_ID_VIEW, FULL_PATH)
            },
        ],
        last_sort_order: Some(0),
    }));
    let chips = model.view_chips();
    let own = chips.iter().find(|chip| chip.name == OWN_VIEW).expect("own view chip");
    assert_eq!(own.query, format!("author:{VIEW_AUTHOR}"));
    assert!(chips.iter().all(|chip| ![OTHER_VIEW, OTHER_ID_VIEW].contains(&chip.name.as_str())));
    let mixed = chips.iter().find(|chip| chip.name == MIXED_VIEW).expect("mixed view chip");
    assert_eq!(mixed.query, format!("author:{VIEW_AUTHOR} OR label:{CHECK_NAME}"));
}

fn saved_filter_for(query: &str) -> PrQuery {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    model.apply_account_views(Some(AccountViews {
        account_id: "account".to_owned(),
        views: Vec::new(),
        last_sort_order: None,
    }));
    model.set_query(query.to_owned());
    model.begin_view_naming().expect("saved view accepts the query");
    model.edit_view_name("drafts".to_owned());
    model.prepare_view_save().expect("prepared save").1.filter
}

fn saved_filter_if_accepted(query: &str) -> Option<PrQuery> {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    model.apply_account_views(Some(AccountViews {
        account_id: "account".to_owned(),
        views: Vec::new(),
        last_sort_order: None,
    }));
    model.set_query(query.to_owned());
    model.begin_view_naming().ok()?;
    model.edit_view_name("round trip".to_owned());
    model.prepare_view_save().ok().map(|(_, input)| input.filter)
}

fn day_range(day_start: i64) -> PrQueryRange {
    PrQueryRange { min: Some(day_start), max: Some(day_start + SECONDS_PER_DAY - 1) }
}

fn rendered_chip_query(filter: PrQuery) -> String {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    model.apply_account_views(Some(AccountViews {
        account_id: "account".to_owned(),
        views: vec![SavedPrViewDto { filter, ..repository_view(OWN_VIEW, FULL_PATH) }],
        last_sort_order: Some(0),
    }));
    model.view_chips().into_iter().find(|chip| chip.name == OWN_VIEW).expect("view chip").query
}

#[test]
fn saved_views_translate_draft_filters_and_render_them_back() {
    assert_eq!(saved_filter_for("is:draft"), PrQuery::IsDraft(true));
    assert_eq!(saved_filter_for("-is:draft"), PrQuery::Not(Box::new(PrQuery::IsDraft(true))));
    assert_eq!(rendered_chip_query(PrQuery::IsDraft(true)), "is:draft");
    assert_eq!(rendered_chip_query(PrQuery::Not(Box::new(PrQuery::IsDraft(true)))), "-is:draft");
    assert_eq!(rendered_chip_query(PrQuery::IsDraft(false)), "-is:draft");
}

#[test]

fn every_qualifier_saves_renders_and_parses_back_to_the_same_query() {
    let negated = |query| Some(PrQuery::Not(Box::new(query)));
    let text = |build: fn(String) -> PrQuery, value: &str| Some(build(value.to_owned()));
    let count = PrQueryRange { min: Some(5), max: None };
    let cases: Vec<(&str, Option<PrQuery>, bool)> = vec![
        ("is:draft", Some(PrQuery::IsDraft(true)), true),
        ("-is:draft", negated(PrQuery::IsDraft(true)), true),
        ("is:merged", Some(PrQuery::State(PrQueryState::Merged)), true),
        ("state:closed", Some(PrQuery::State(PrQueryState::Closed)), true),
        ("draft:yes", Some(PrQuery::IsDraft(true)), true),
        ("wip:no", negated(PrQuery::IsDraft(true)), true),
        ("no:assignee", Some(PrQuery::HasAssignee(false)), true),
        ("author:octocat", text(PrQuery::Author, "octocat"), true),
        ("assignee:octocat", text(PrQuery::Assignee, "octocat"), true),
        ("review-requested:octocat", text(PrQuery::ReviewRequested, "octocat"), true),
        ("team-review-requested:core", None, false),
        ("reviewed-by:octocat", text(PrQuery::ReviewedBy, "octocat"), true),
        ("approved-by:octocat", text(PrQuery::ApprovedBy, "octocat"), true),
        ("involves:octocat", text(PrQuery::Involves, "octocat"), true),
        ("label:unit", text(PrQuery::Label, "unit"), true),
        ("ci:success", text(PrQuery::CiStatus, "success"), true),
        ("status:success", text(PrQuery::CiStatus, "success"), true),
        ("review:approved", Some(PrQuery::Review(PrQueryReview::Approved)), true),
        ("base:main", text(PrQuery::BaseBranch, "main"), true),
        ("target-branch:main", text(PrQuery::BaseBranch, "main"), true),
        ("head:topic", text(PrQuery::HeadBranch, "topic"), true),
        ("source-branch:topic", text(PrQuery::HeadBranch, "topic"), true),
        ("stack:alpha", None, false),
        ("repo:elsewhere", text(PrQuery::RepoPattern, "elsewhere"), false),
        ("repo-id:other", text(PrQuery::RepoIdEquals, "other"), false),
        ("head-oid:abc123", text(PrQuery::HeadOidEquals, "abc123"), true),
        ("stacked-on:main", text(PrQuery::StackedOnMyBranches, "main"), true),
        ("sort:created", None, false),
        ("created:2024-01-01", Some(PrQuery::Created(day_range(DAY_START))), true),
        ("updated:2024-01-01", Some(PrQuery::Updated(day_range(DAY_START))), true),
        ("merged:2024-01-01", Some(PrQuery::Merged(day_range(DAY_START))), true),
        ("closed:2024-01-01", Some(PrQuery::Closed(day_range(DAY_START))), true),
        ("comments:>=5", Some(PrQuery::Comments(count)), true),
        ("mentions:octocat", None, false),
        ("commenter:octocat", None, false),
        ("my-reaction:eyes", None, false),
        ("milestone:v1", None, false),
        ("no:milestone", None, false),
        ("is:pr", Some(PrQuery::Anything), true),
        ("-is:pr", None, false),
        ("(author:octocat", None, false),
        ("author:octocat)", None, false),
        (
            "is:pr OR author:octocat",
            Some(PrQuery::Or(vec![PrQuery::Anything, PrQuery::Author("octocat".to_owned())])),
            true,
        ),
        (
            "author:a OR (label:b label:c)",
            Some(PrQuery::Or(vec![
                PrQuery::Author("a".to_owned()),
                PrQuery::And(vec![PrQuery::Label("b".to_owned()), PrQuery::Label("c".to_owned())]),
            ])),
            true,
        ),
        (
            "label:a,b",
            Some(PrQuery::Or(vec![PrQuery::Label("a".to_owned()), PrQuery::Label("b".to_owned())])),
            true,
        ),
    ];
    assert!(cases.len() >= qualifier_names().len());
    for name in qualifier_names() {
        let prefixes = [format!("{name}:"), format!("-{name}:"), format!("({name}:")];
        assert!(
            cases.iter().any(|(input, _, _)| prefixes.iter().any(|prefix| input.contains(prefix))),
            "no case exercises {name}"
        );
    }
    assert!(cases.iter().filter(|(_, expected, _)| expected.is_some()).count() >= MIN_SAVED_CASES);
    for (input, expected, renders) in cases {
        assert_eq!(saved_filter_if_accepted(input), expected, "{input}");
        let Some(filter) = expected.filter(|_| renders) else { continue };
        let rendered = rendered_chip_query(filter.clone());
        assert_eq!(saved_filter_if_accepted(&rendered), Some(filter), "{input} -> {rendered}");
    }
    let RepositoryPullRequests::Linked(mut listing) = linked(false, false) else {
        panic!("linked fixture");
    };
    listing.page.items[0].display.stack_name = Some("Alpha".to_owned());
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(listing));
    model.set_query("stack:Alpha".to_owned());
    assert_eq!(visible_numbers(&model), vec![FIRST_KEY]);
}

#[test]
fn stacked_on_resolves_a_parent_that_is_not_on_the_loaded_page() {
    let RepositoryPullRequests::Linked(mut listing) = linked(false, false) else {
        panic!("linked fixture");
    };
    let mut parent = pull_request(PARENT_NUMBER, false);
    parent.display.head_branch = Some(PARENT_BRANCH.to_owned());
    parent.author = Some(PARENT_AUTHOR.to_owned());
    listing.open_pull_requests = vec![parent];
    listing.page.items[0].display.base_branch = Some(PARENT_BRANCH.to_owned());
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(listing));
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    let row = view.row(FIRST_KEY).expect("stacked row");
    assert_eq!(row.facts.stacked_on, vec![PARENT_AUTHOR.to_owned()]);
}

#[test]
fn a_re_requested_review_after_changes_requested_is_review_required() {
    let RepositoryPullRequests::Linked(mut listing) = linked(false, false) else {
        panic!("linked fixture");
    };
    listing.page.items[0].review_decision = Some(PrReviewDecision::ChangesRequested);
    listing.page.items[0].display.reviewers = Some(vec![PullRequestReviewerDisplay {
        kind: Some(PullRequestReviewerDisplayKind::User),
        login: REREQUESTED_REVIEWER.to_owned(),
        avatar_url: None,
        state: Some(PullRequestReviewerDisplayState::Requested),
    }]);
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(listing));
    model.set_query(REVIEW_REQUIRED_QUERY.to_owned());
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    assert_eq!(view.row(FIRST_KEY).expect("re-requested row").facts.review, ReviewBucket::Required);
    assert_eq!(view.visible(model.filter()).len(), 1);

    let RepositoryPullRequests::Linked(mut blocked) = linked(false, false) else {
        panic!("linked fixture");
    };
    blocked.page.items[0].review_decision = Some(PrReviewDecision::ChangesRequested);
    blocked.page.items[0].display.reviewers = Some(vec![
        PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::User),
            login: BLOCKING_REVIEWER.to_owned(),
            avatar_url: None,
            state: Some(PullRequestReviewerDisplayState::ChangesRequested),
        },
        PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::User),
            login: REREQUESTED_REVIEWER.to_owned(),
            avatar_url: None,
            state: Some(PullRequestReviewerDisplayState::Requested),
        },
    ]);
    let mut blocked_model = RepositoryPullRequestsModel::default();
    load(&mut blocked_model, &RepositoryPullRequests::Linked(blocked));
    let Some(RepositoryPullRequestsBody::Linked(blocked_view)) = blocked_model.body() else {
        panic!("linked body");
    };
    assert_eq!(
        blocked_view.row(FIRST_KEY).expect("blocked row").facts.review,
        ReviewBucket::Changes
    );
}

#[test]
fn a_confirmed_approval_is_applied_to_the_loaded_row_at_once() {
    let RepositoryPullRequests::Linked(mut listing) = linked(false, false) else {
        panic!("linked fixture");
    };
    for item in &mut listing.page.items {
        item.review_decision = Some(PrReviewDecision::ReviewRequired);
    }
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(listing));
    model.apply_review_verdict(FIRST_KEY, ReviewVerdict::Approve);
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    let approved = view.row(FIRST_KEY).expect("approved row");
    assert_eq!(approved.facts.review, ReviewBucket::Approved);
    assert_eq!(
        approved.detail.decision.as_ref().map(|pill| pill.label.as_str()),
        Some(copy::PR_FACET_REVIEW_APPROVED)
    );
    assert!(approved.pills.iter().any(|pill| pill.label == copy::PR_FACET_REVIEW_APPROVED));
    assert_ne!(
        view.row(NUMBER_SECOND as u64).expect("other row").facts.review,
        ReviewBucket::Approved
    );
}

#[test]
fn a_collapsed_stack_shows_only_its_first_pull_request() {
    let RepositoryPullRequests::Linked(mut listing) = linked(false, false) else {
        panic!("linked fixture");
    };
    for item in &mut listing.page.items {
        item.display.stack_name = Some("stack".to_owned());
    }
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(listing));
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    let all = view.visible(model.filter());
    assert!(all.len() > 1);
    let key = all[0].stack_key().expect("stacked row");
    assert_eq!(view.shown(model.filter(), model.collapsed_stacks()).len(), all.len());
    let first = all[0].number;
    model.toggle_stack(key.clone());
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    let shown = view.shown(model.filter(), model.collapsed_stacks());
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].number, first);
    model.toggle_stack(key);
    assert!(model.collapsed_stacks().is_empty());
}

fn visible_numbers(model: &RepositoryPullRequestsModel) -> Vec<u64> {
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body");
    };
    view.visible(model.filter()).iter().map(|row| row.number).collect()
}

#[test]

fn merged_and_closed_filters_read_the_close_timestamp_of_the_row() {
    let RepositoryPullRequests::Linked(mut listing) = linked(false, false) else {
        panic!("linked fixture");
    };
    listing.page.items[0].state = PrQueryState::Merged;
    listing.page.items[0].display.closed_at = Some(DAY_START + 10);
    listing.page.items[1].state = PrQueryState::Closed;
    listing.page.items[1].display.closed_at = Some(DAY_START + 20);
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(listing));
    model.set_query("merged:2024-01-01".to_owned());
    assert_eq!(visible_numbers(&model), vec![FIRST_KEY]);
    model.set_query("closed:2024-01-01".to_owned());
    assert_eq!(visible_numbers(&model).len(), EXPECTED_ROWS);
    model.set_query("closed:2030-01-01".to_owned());
    assert!(visible_numbers(&model).is_empty());
}

#[test]

fn refused_searches_show_no_rows_and_carry_a_typed_error() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    model.set_query(String::new());
    assert_eq!(visible_numbers(&model).len(), EXPECTED_ROWS);
    for query in ["milestone:v1", "-is:pr", "(author:octo", "author:octo)"] {
        model.set_query(query.to_owned());
        assert!(model.filter().parsed.refusal().is_some(), "{query}");
        assert!(visible_numbers(&model).is_empty(), "{query}");
    }
    model.set_query("is:pr OR author:nobody".to_owned());
    assert!(model.filter().parsed.refusal().is_none());
    assert_eq!(visible_numbers(&model).len(), EXPECTED_ROWS);
}

#[test]
fn showing_the_pull_requests_subview_keeps_the_selected_pull_request_open() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    assert!(model.select(FIRST_KEY).is_some());
    let (generation, auto_sync) = model.begin_subview_load();
    assert!(!auto_sync);
    model.apply_loaded(generation, &linked(false, false), NOW).expect("reload applies");
    assert_eq!(model.selected_row().map(|row| row.number), Some(FIRST_KEY));
}

#[test]
fn showing_the_subview_without_a_selection_loads_fresh_and_syncs() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    let (_, auto_sync) = model.begin_subview_load();
    assert!(auto_sync);
}

#[test]
fn a_requested_selection_survives_the_load_that_deselects() {
    let mut model = RepositoryPullRequestsModel::default();
    assert!(model.request_selection(FIRST_KEY).is_none());
    load(&mut model, &linked(false, false));
    assert!(model.selected_row().is_none());
    assert_eq!(model.take_requested_selection().map(|(_, number)| number), Some(FIRST_KEY));
    assert_eq!(model.selected_row().map(|row| row.number), Some(FIRST_KEY));
    assert!(model.take_requested_selection().is_none());
}

#[test]
fn a_later_user_selection_supersedes_a_requested_selection() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    assert!(model.request_selection(FIRST_KEY).is_some());
    let second = u64::try_from(NUMBER_SECOND).expect("positive number");
    assert!(model.select(second).is_some());
    let generation = model.begin_reload();
    model.apply_loaded(generation, &linked(false, false), NOW).expect("reload applies");
    assert!(model.take_requested_selection().is_none());
    assert_eq!(model.selected_row().map(|row| row.number), Some(second));
}

#[test]
fn a_reload_that_no_longer_lists_the_selected_pull_request_clears_the_selection() {
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    assert!(model.select(FIRST_KEY).is_some());
    let mut shrunk = linked(false, false);
    let RepositoryPullRequests::Linked(content) = &mut shrunk else {
        panic!("linked expected");
    };
    content.page.items.retain(|item| item.number != NUMBER_FIRST);
    let generation = model.begin_reload();
    model.apply_loaded(generation, &shrunk, NOW).expect("reload applies");
    assert!(model.selected_row().is_none());
    assert!(visible_numbers(&model).len() < EXPECTED_ROWS);
}

#[test]
fn a_stack_layer_with_an_open_pull_request_resolves_it_and_opens_it_in_app() {
    use gitvane_core::remote_stacks::RemoteStackReadout;
    use gitvane_core::stack_panel::StackPanelData;
    use gitvane_gpui::model::StackModel;
    use shared_types::provider::{ProviderKind, ProviderRequestState};
    use shared_types::{
        STACK_SCHEMA_VERSION, Stack, StackDiscoveryState, StackId, StackListing, StackNode,
        StackProvenance, StackProviderBinding,
    };

    let binding = StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: "account".to_owned(),
        remote_repository_id: "repo".to_owned(),
        source_repository_id: None,
        change_request_number: FIRST_KEY,
        last_seen_head_oid: "head".to_owned(),
        target_branch: BRANCH.to_owned(),
        state: ProviderRequestState::Open,
    };
    let stack = Stack {
        id: StackId::new("stack".to_owned()),
        repository_identity: String::new(),
        trunk_branch: BRANCH.to_owned(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![
            StackNode {
                branch_name: "layer".to_owned(),
                tip_oid: "tip".to_owned(),
                provider_binding: Some(binding),
            },
            StackNode {
                branch_name: "bare".to_owned(),
                tip_oid: "tip".to_owned(),
                provider_binding: None,
            },
        ],
        edges: Vec::new(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let mut stacks = StackModel::default();
    stacks.set_data(
        StackPanelData {
            listing: StackListing {
                stacks: Vec::new(),
                candidates: Vec::new(),
                rejected: Vec::new(),
                discovery_state: StackDiscoveryState::Available,
            },
            operations: Vec::new(),
            recoverable_operations: Vec::new(),
            latest_operation: None,
            selected: Some(stack),
            summaries: Vec::new(),
            reconciliations: Vec::new(),
            restore_points: Vec::new(),
            remote: RemoteStackReadout::default(),
        },
        0,
    );
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &linked(false, false));
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body expected");
    };
    assert_eq!(view.rows.len(), EXPECTED_ROWS);
    assert_eq!(stacks.focused_pull_request_number(&view.rows), Some(FIRST_KEY));
    assert_eq!(stacks.pull_request_number(0), Ok(FIRST_KEY));
    assert!(stacks.pull_request_number(1).is_err());
}

struct LinkedLocalHost {
    model: RepositoryPullRequestsModel,
    scroll: ScrollHandle,
    height: f32,
}

impl Render for LinkedLocalHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        use gitvane_gpui::organisms::{
            RepositoryPullRequestsHandler, RepositoryPullRequestsView,
            repository_pull_requests_panel,
        };
        let handler: RepositoryPullRequestsHandler = std::rc::Rc::new(|_, _| {});
        div().flex().flex_col().w(gpui::px(640.0)).h(gpui::px(self.height)).child(
            repository_pull_requests_panel(
                &RepositoryPullRequestsView {
                    body: self.model.body(),
                    syncing: false,
                    selected: None,
                    marked: self.model.marked(),
                    collapsed_stacks: self.model.collapsed_stacks(),
                    local_form: self.model.local_form(),
                    filter: self.model.filter(),
                    shown: self.model.shown_rows(),
                    density: gitvane_gpui::model::PrDensity::Comfortable,
                    scroll: &self.scroll,
                    now_seconds: NOW,
                    offline: self.model.offline(),
                    branches: vec!["main", "feature"],
                },
                div(),
                &handler,
            ),
        )
    }
}

#[test]
fn linked_repository_keeps_local_pull_requests() {
    use gitvane_core::repository_pull_requests::LocalListing;
    use gitvane_gpui::element_ids::{
        REPO_PR_LOCAL_FORM_SELECTOR, REPO_PR_LOCAL_SELECTOR, local_pull_request_row_id,
    };
    let mut listing = pull_request_support::linked_listing(vec![pull_request(NUMBER_FIRST, false)]);
    listing.local = LocalListing::Listed(vec![git_engine::LocalPullRequest {
        id: git_engine::LocalPullRequestId::parse("local-review").expect("local id"),
        title: "Local change".into(),
        state: git_engine::LocalPullRequestState::Open,
        base_oid: "a".repeat(40),
        head_oid: "b".repeat(40),
        revision: 1,
        revision_oid: "c".repeat(40),
        merge_oid: None,
    }]);
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(Box::new(listing)));
    assert_eq!(model.visible_rows().len(), 1);
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(move |_, _| LinkedLocalHost {
        model,
        scroll: ScrollHandle::new(),
        height: 1600.0,
    });
    support::redraw(window);
    let local = support::bounds(window, REPO_PR_LOCAL_SELECTOR.into()).expect("local section");
    let form = support::bounds(window, REPO_PR_LOCAL_FORM_SELECTOR.into()).expect("local form");
    assert!((local.bottom() - form.bottom()).abs() <= gpui::px(1.0), "{local:?} {form:?}");
    assert!(support::bounds(window, local_pull_request_row_id(0).to_string()).is_some());
    for state in [PullRequestStateFilter::Closed, PullRequestStateFilter::Open] {
        host.update(window, |host, _| assert!(host.model.set_state_filter(state)));
        support::redraw(window);
        assert!(support::bounds(window, local_pull_request_row_id(0).to_string()).is_some());
    }
}

#[test]
fn empty_local_section_requires_an_unlinked_repository() {
    use gitvane_gpui::element_ids::{REPO_PR_LOCAL_FORM_SELECTOR, REPO_PR_LOCAL_SELECTOR};
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Local(Vec::new()));
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(move |_, _| LinkedLocalHost {
        model,
        scroll: ScrollHandle::new(),
        height: 400.0,
    });
    support::redraw(window);
    assert!(support::bounds(window, REPO_PR_LOCAL_SELECTOR.into()).is_some());
    assert!(support::bounds(window, REPO_PR_LOCAL_FORM_SELECTOR.into()).is_some());
    host.update(window, |host, _| load(&mut host.model, &linked(false, false)));
    support::redraw(window);
    assert!(support::bounds(window, REPO_PR_LOCAL_SELECTOR.into()).is_none());
    assert!(support::bounds(window, REPO_PR_LOCAL_FORM_SELECTOR.into()).is_none());
    host.update(window, |host, _| {
        assert_eq!(host.model.visible_rows().len(), EXPECTED_ROWS);
        assert!(host.scroll.bounds().size.height > gpui::px(0.0));
    });
}

#[test]
fn crowded_local_section_scrolls_to_create_without_hiding_remote_rows() {
    use gitvane_core::repository_pull_requests::LocalListing;
    use gitvane_gpui::element_ids::{REPO_PR_LOCAL_CREATE_ID, REPO_PR_LOCAL_SELECTOR};
    const LOCAL_COUNT: usize = 32;
    let mut listing = pull_request_support::linked_listing(vec![pull_request(NUMBER_FIRST, false)]);
    listing.local = LocalListing::Listed(
        (0..LOCAL_COUNT)
            .map(|index| git_engine::LocalPullRequest {
                id: git_engine::LocalPullRequestId::parse(&format!("local-{index}"))
                    .expect("local id"),
                title: format!("Local change {index}"),
                state: git_engine::LocalPullRequestState::Open,
                base_oid: "a".repeat(40),
                head_oid: "b".repeat(40),
                revision: 1,
                revision_oid: "c".repeat(40),
                merge_oid: None,
            })
            .collect(),
    );
    let mut model = RepositoryPullRequestsModel::default();
    load(&mut model, &RepositoryPullRequests::Linked(Box::new(listing)));
    model.local_form_mut().set_menu(Some(gitvane_gpui::model::LocalPullRequestField::Base));
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked body")
    };
    assert_eq!(view.local.as_ref().expect("local rows").len(), LOCAL_COUNT);
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(move |_, _| LinkedLocalHost {
        model,
        scroll: ScrollHandle::new(),
        height: 400.0,
    });
    support::redraw(window);
    let local = support::bounds(window, REPO_PR_LOCAL_SELECTOR.into()).expect("local section");
    assert!(local.size.height > gpui::px(0.0));
    assert!(local.size.height <= gpui::px(200.0));
    host.update(window, |host, _| {
        assert_eq!(host.model.visible_rows().len(), 1);
        assert!(host.scroll.bounds().size.height > gpui::px(0.0));
    });
    let create_before =
        support::bounds(window, REPO_PR_LOCAL_CREATE_ID.into()).expect("create action");
    assert!(create_before.bottom() > local.bottom());
    window.simulate_event(gpui::ScrollEvent {
        position: local.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-10000.0))),
        ..Default::default()
    });
    support::redraw(window);
    let create = support::bounds(window, REPO_PR_LOCAL_CREATE_ID.into()).expect("create action");
    assert!(create.top() >= local.top() && create.bottom() <= local.bottom());
}
