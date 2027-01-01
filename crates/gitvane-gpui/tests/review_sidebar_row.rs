use gitvane_gpui::atoms::BadgeTone;
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    LabelView, ProviderReviewModel, PullRequestBarAction, PullRequestBarEffect,
    PullRequestBarState, PullRequestBarView, PullRequestCommand, PullRequestControl,
    PullRequestHead, PullRequestRowView, ReviewTarget, StatusEffect, control_block,
};
use pull_request_support::pull_request;
use shared_types::check_outcome::FORK_PIPELINE_NOT_COUNTED;
use shared_types::provider::{
    ProviderCheck, ProviderCheckDiagnostic, ProviderCheckPage, ProviderPullRequestAction,
    ProviderReviewDetail, ProviderReviewStatus,
};
use shared_types::pull_request_ipc::{PullRequestReviewerDisplay, PullRequestReviewerDisplayKind};

use crate::pull_request_support;

const NUMBER: i32 = 7;
const FAILED_CHECKS: i64 = 2;
const ASSIGNEE: &str = "assignee";
const HEAD: &str = "head";
const NEXT_CURSOR: &str = "next-checks-page";

fn listed_row() -> PullRequestRowView {
    let mut failing = pull_request(NUMBER, false);
    failing.display.ci_rollup = Some("failure".to_owned());
    failing.display.ci_failure_count = Some(FAILED_CHECKS);
    failing.display.assignees = Some(vec![PullRequestReviewerDisplay {
        kind: Some(PullRequestReviewerDisplayKind::User),
        login: ASSIGNEE.to_owned(),
        avatar_url: None,
        state: None,
    }]);
    pull_request_support::listed_rows(vec![failing]).into_iter().next().expect("listed row")
}

fn failed_check(index: i64) -> ProviderCheck {
    ProviderCheck {
        id: format!("check-{index}"),
        name: format!("job-{index}"),
        workflow: None,
        job_id: Some(format!("job-{index}")),
        status: "completed".to_owned(),
        conclusion: Some("failure".to_owned()),
        head_oid: HEAD.to_owned(),
        web_url: None,
        started_at: None,
        completed_at: None,
        run_id: None,
        run_number: None,
        attempt: None,
        failure_excerpt: None,
        superseded: false,
    }
}

fn review_detail(row: &PullRequestRowView) -> ProviderReviewDetail {
    let mut detail = crate::review_verdict_before_status::files_stage();
    detail.request.id = "pr".to_owned();
    detail.request.number = row.number;
    detail.request.title = row.title.clone();
    detail.request.author = "octo".to_owned();
    detail.request.head_oid = HEAD.to_owned();
    detail.request.web_url = "https://example.test/pull/7".to_owned();
    detail
}

fn check_page(items: Vec<ProviderCheck>, next_cursor: Option<String>) -> ProviderCheckPage {
    ProviderCheckPage { items, next_cursor, diagnostics: Vec::new() }
}

fn status(checks: ProviderCheckPage) -> ProviderReviewStatus {
    ProviderReviewStatus {
        head_oid: HEAD.to_owned(),
        checks,
        statuses: check_page(Vec::new(), None),
        actions: Vec::new(),
        diagnostics: Vec::new(),
    }
}

fn opened(
    target: ReviewTarget,
    listed: &PullRequestRowView,
    checks: ProviderCheckPage,
) -> ProviderReviewModel {
    let mut review = ProviderReviewModel::new(target);
    let generation = review.begin();
    review.apply(generation, review_detail(listed)).expect("review applies");
    assert_eq!(review.apply_status(generation, status(checks)), StatusEffect::Applied);
    review
}

#[test]
fn open_review_sidebar_row_matches_the_listed_row() {
    let listed = listed_row();
    let unlisted = ReviewTarget { source: None, ..ReviewTarget::from_row(&listed) };
    let bar = PullRequestBarView::default();
    for (target, listed_facts) in [(ReviewTarget::from_row(&listed), true), (unlisted, false)] {
        let failed = check_page((0..FAILED_CHECKS).map(failed_check).collect(), None);
        let review = opened(target, &listed, failed);
        let sidebar = review.pull_request_row().expect("sidebar row");
        assert_eq!(sidebar.detail.unsuccessful_checks, Some(FAILED_CHECKS));
        assert!(sidebar.detail.checks.is_some());
        assert_eq!(
            control_block(PullRequestControl::Merge, sidebar, &bar),
            Some(copy::PR_ACTION_CHECKS_FAILING.as_str())
        );
        assert!(PullRequestControl::RerunChecks.applies_to(sidebar));
        if listed_facts {
            assert_eq!(sidebar.detail.assignees, listed.detail.assignees);
            assert_eq!(sidebar.detail.decision, listed.detail.decision);
            assert_eq!(sidebar.pills, listed.pills);
            assert_eq!(sidebar.facts, listed.facts);
        }
    }
    let partial = opened(
        ReviewTarget::from_row(&listed),
        &listed,
        check_page(Vec::new(), Some(NEXT_CURSOR.to_owned())),
    );
    let sidebar = partial.pull_request_row().expect("sidebar row");
    assert_eq!(sidebar.detail.unsuccessful_checks, Some(FAILED_CHECKS));
    assert_eq!(
        control_block(PullRequestControl::Merge, sidebar, &bar),
        Some(copy::PR_ACTION_CHECKS_FAILING.as_str())
    );
    let unlisted = ReviewTarget { source: None, ..ReviewTarget::from_row(&listed) };
    let unknown = opened(unlisted, &listed, check_page(Vec::new(), Some(NEXT_CURSOR.to_owned())));
    assert_eq!(
        control_block(PullRequestControl::Merge, unknown.pull_request_row().expect("row"), &bar),
        Some(copy::PR_ACTION_CHECKS_UNKNOWN.as_str())
    );
    let mut fork = pull_request(NUMBER, false);
    fork.display.head_branch = Some("topic".to_owned());
    fork.display.ci_rollup = Some(FORK_PIPELINE_NOT_COUNTED.to_owned());
    let listed = pull_request_support::listed_rows(vec![fork]).into_iter().next().expect("row");
    let mut checks = check_page(Vec::new(), None);
    checks.diagnostics.push(ProviderCheckDiagnostic {
        run_id: "52".to_owned(),
        message: FORK_PIPELINE_NOT_COUNTED.to_owned(),
    });
    let unlisted = ReviewTarget { source: None, ..ReviewTarget::from_row(&listed) };
    let review = opened(unlisted, &listed, checks);
    assert_eq!(review.checks_empty(), copy::PR_ACTION_CHECKS_FORK.as_str());
    for row in [&listed, review.pull_request_row().expect("sidebar row")] {
        assert_eq!(row.detail.ci.as_ref().expect("badge").tone, BadgeTone::Neutral);
        assert_eq!(
            control_block(PullRequestControl::Merge, row, &bar),
            Some(copy::PR_ACTION_CHECKS_FORK.as_str())
        );
    }
    let counted = opened(
        ReviewTarget::from_row(&listed),
        &listed,
        check_page(
            vec![ProviderCheck { conclusion: Some("success".to_owned()), ..failed_check(0) }],
            None,
        ),
    );
    let sidebar = counted.pull_request_row().expect("sidebar row");
    assert_eq!(control_block(PullRequestControl::Merge, sidebar, &bar), None);
}

#[test]
fn a_stale_check_beside_a_passed_one_keeps_the_review_pending() {
    let concluded = |index, conclusion: &str| ProviderCheck {
        conclusion: Some(conclusion.to_owned()),
        ..failed_check(index)
    };
    let listed = listed_row();
    let checks = check_page(vec![concluded(0, "success"), concluded(1, "stale")], None);
    let review = opened(ReviewTarget::from_row(&listed), &listed, checks);
    let ci = review.pull_request_row().and_then(|row| row.detail.ci.as_ref()).expect("check state");
    assert_eq!(ci.pill.label, copy::PR_CHECKS_RUNNING.as_str());
    assert_eq!(ci.counts.map(|counts| (counts.passed, counts.pending)), Some((1, 1)));
}

#[test]
fn a_review_opened_from_a_link_shows_the_loaded_people() {
    let listed = listed_row();
    let target = ReviewTarget { source: None, ..ReviewTarget::from_row(&listed) };
    let mut detail = review_detail(&listed);
    detail.request.display = serde_json::from_value(serde_json::json!({
        "authorAvatarUrl": "https://avatars.example.test/octo",
        "labels": [{ "name": "bug", "color": null }],
        "reviewers": [{ "kind": "user", "login": "reviewer", "avatarUrl": null, "state": null }]
    }))
    .expect("display");
    let mut review = ProviderReviewModel::new(target);
    let generation = review.begin();
    review.apply(generation, detail).expect("review applies");

    let row = review.pull_request_row().expect("sidebar row");

    assert!(row.author_picture.is_some());
    assert_eq!(row.detail.labels.as_deref().map(<[_]>::len), Some(1));
    assert_eq!(row.detail.reviewers.as_deref().map(<[_]>::len), Some(1));
}

#[test]
fn a_superseded_failure_is_not_counted() {
    let listed = listed_row();
    let older = ProviderCheck { superseded: true, ..failed_check(0) };
    let newer = ProviderCheck { conclusion: Some("success".to_owned()), ..failed_check(1) };
    let checks = check_page(vec![older, newer], None);
    let review = opened(ReviewTarget::from_row(&listed), &listed, checks);
    let row = review.pull_request_row().expect("sidebar row");
    assert_eq!(row.detail.unsuccessful_checks, Some(0));
}

#[test]
fn a_listed_failure_gives_way_to_the_loaded_checks() {
    let listed = listed_row();
    let target = ReviewTarget::from_row(&listed);
    assert!(listed.pills.iter().any(|pill| pill.label == copy::COMMON_CHECKS_FAILED.as_str()));
    let passed = ProviderCheck { conclusion: Some("success".to_owned()), ..failed_check(0) };
    let review = opened(target.clone(), &listed, check_page(vec![passed], None));
    let row = review.pull_request_row().expect("sidebar row");
    assert!(row.pills.iter().any(|pill| pill.label == copy::PR_CHECKS_PASSED.as_str()));
    assert!(row.pills.iter().all(|pill| pill.label != copy::COMMON_CHECKS_FAILED.as_str()));

    let failing = opened(target, &listed, check_page(vec![failed_check(0)], None));
    let ci = failing.pull_request_row().and_then(|row| row.detail.ci.as_ref()).expect("checks");
    assert!(ci.card.rows.iter().any(|row| row.value == "job-0"));
}

#[test]
fn adding_a_label_runs_set_labels_with_the_full_set() {
    let mut row = listed_row();
    row.head = Some(PullRequestHead {
        branch: Some("feature".to_owned()),
        oid: HEAD.to_owned(),
        from_fork: false,
    });
    row.detail.labels = Some(vec![LabelView { name: "bug".to_owned(), color: None }]);
    let mut bar = PullRequestBarState::default();
    bar.apply(PullRequestBarAction::EditLabelDraft(" ui ".to_owned()), &row, true);
    let effect = bar.apply(PullRequestBarAction::AddLabel, &row, true);
    let PullRequestBarEffect::Run(PullRequestCommand::Action(request)) = effect else {
        panic!("add label runs an action");
    };
    assert_eq!(
        request.action,
        ProviderPullRequestAction::SetLabels { labels: vec!["bug".to_owned(), "ui".to_owned()] }
    );
}

#[test]
fn removing_a_reviewer_runs_the_remove_reviewers_action() {
    let mut row = listed_row();
    row.head = Some(PullRequestHead {
        branch: Some("feature".to_owned()),
        oid: HEAD.to_owned(),
        from_fork: false,
    });
    let mut bar = PullRequestBarState::default();
    let effect = bar.apply(PullRequestBarAction::RemoveReviewer(ASSIGNEE.to_owned()), &row, true);
    let PullRequestBarEffect::Run(PullRequestCommand::Action(request)) = effect else {
        panic!("remove reviewer runs an action");
    };
    assert_eq!(
        request.action,
        ProviderPullRequestAction::RemoveReviewers { reviewers: vec![ASSIGNEE.to_owned()] }
    );
    assert_eq!(request.expected_head, HEAD);
}
