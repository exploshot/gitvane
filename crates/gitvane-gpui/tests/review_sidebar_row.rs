use gitvane_core::repository_pull_requests::{
    LinkedPullRequests, LocalListing, RepositoryPullRequests,
};
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    ProviderReviewModel, PullRequestBarView, PullRequestControl, PullRequestRowView,
    RepositoryPullRequestsBody, RepositoryPullRequestsModel, ReviewTarget, control_block,
};
use pull_request_support::{NOW, pull_request, repository};
use shared_types::provider::{
    ProviderChangeRequest, ProviderCheck, ProviderCheckPage, ProviderCommentPage, ProviderFilePage,
    ProviderRequestState, ProviderReviewDetail,
};
use shared_types::pull_request_ipc::{
    PrCacheFreshness, PrPageResponse, PullRequestReviewerDisplay, PullRequestReviewerDisplayKind,
};

mod pull_request_support;

const NUMBER: i32 = 7;
const FAILED_CHECKS: i64 = 2;
const ASSIGNEE: &str = "assignee";
const NEXT_CURSOR: &str = "next-checks-page";

fn listed_row() -> PullRequestRowView {
    let mut failing = pull_request(NUMBER, false);
    failing.display.ci_failure_count = Some(FAILED_CHECKS);
    failing.display.assignees = Some(vec![PullRequestReviewerDisplay {
        kind: Some(PullRequestReviewerDisplayKind::User),
        login: ASSIGNEE.to_owned(),
        avatar_url: None,
        state: None,
    }]);
    let listing = RepositoryPullRequests::Linked(Box::new(LinkedPullRequests {
        repository: repository(),
        stale_remote_url: None,
        page: PrPageResponse {
            items: vec![failing],
            page: 0,
            limit: 50,
            returned: 1,
            truncated: false,
            freshness: PrCacheFreshness::Fresh { fetched_at: NOW },
            provider_account_id: "account".to_owned(),
            needs_fact_refresh: false,
        },
        local: LocalListing::Listed(Vec::new()),
    }));
    let mut model = RepositoryPullRequestsModel::default();
    let generation = model.begin_load();
    model.apply_loaded(generation, &listing, NOW).expect("listing applies");
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked listing");
    };
    view.row(NUMBER as u64).expect("listed row").clone()
}

fn failed_check(index: i64) -> ProviderCheck {
    ProviderCheck {
        id: format!("check-{index}"),
        name: format!("job-{index}"),
        workflow: None,
        job_id: Some(format!("job-{index}")),
        status: "completed".to_owned(),
        conclusion: Some("failure".to_owned()),
        head_oid: "head".to_owned(),
        web_url: None,
        started_at: None,
        completed_at: None,
        run_id: None,
        run_number: None,
        attempt: None,
        failure_excerpt: None,
    }
}

fn review_detail(row: &PullRequestRowView) -> ProviderReviewDetail {
    ProviderReviewDetail {
        request: ProviderChangeRequest {
            id: "pr".to_owned(),
            number: row.number,
            title: row.title.clone(),
            body: String::new(),
            state: ProviderRequestState::Open,
            draft: false,
            author: "octo".to_owned(),
            source_branch: "feature".to_owned(),
            target_branch: "main".to_owned(),
            head_oid: "head".to_owned(),
            base_oid: None,
            changed_files: None,
            commit_count: None,
            from_fork: false,
            web_url: "https://example.test/pull/7".to_owned(),
            updated_at: String::new(),
        },
        files: ProviderFilePage { items: Vec::new(), next_cursor: None },
        comments: ProviderCommentPage {
            items: Vec::new(),
            pending_review: None,
            next_cursor: None,
        },
        checks: ProviderCheckPage {
            items: (0..FAILED_CHECKS).map(failed_check).collect(),
            next_cursor: None,
            diagnostics: Vec::new(),
        },
        statuses: ProviderCheckPage {
            items: Vec::new(),
            next_cursor: None,
            diagnostics: Vec::new(),
        },
        actions: Vec::new(),
        diagnostics: Vec::new(),
    }
}

#[test]
fn open_review_sidebar_row_matches_the_listed_row() {
    let listed = listed_row();
    let unlisted = ReviewTarget { source: None, ..ReviewTarget::from_row(&listed) };
    let bar = PullRequestBarView::default();
    for (target, listed_facts) in [(ReviewTarget::from_row(&listed), true), (unlisted, false)] {
        let mut review = ProviderReviewModel::new(target);
        let generation = review.begin();
        review.apply(generation, review_detail(&listed)).expect("review applies");
        let sidebar = review.pull_request_row().expect("sidebar row");
        assert_eq!(sidebar.detail.failed_checks, Some(FAILED_CHECKS));
        assert!(sidebar.detail.checks.is_some());
        assert_eq!(
            control_block(PullRequestControl::Merge, &sidebar, &bar),
            Some(copy::PR_ACTION_CHECKS_FAILING)
        );
        assert!(PullRequestControl::RerunChecks.applies_to(&sidebar));
        if listed_facts {
            assert_eq!(sidebar.detail.assignees, listed.detail.assignees);
            assert_eq!(sidebar.detail.decision, listed.detail.decision);
            assert_eq!(sidebar.pills, listed.pills);
            assert_eq!(sidebar.facts, listed.facts);
        }
    }
    let mut partial = ProviderReviewModel::new(ReviewTarget::from_row(&listed));
    let generation = partial.begin();
    let mut detail = review_detail(&listed);
    detail.checks = ProviderCheckPage {
        items: Vec::new(),
        next_cursor: Some(NEXT_CURSOR.to_owned()),
        diagnostics: Vec::new(),
    };
    partial.apply(generation, detail).expect("review applies");
    let sidebar = partial.pull_request_row().expect("sidebar row");
    assert_eq!(sidebar.detail.failed_checks, listed.detail.failed_checks);
    assert_eq!(
        control_block(PullRequestControl::Merge, &sidebar, &bar),
        Some(copy::PR_ACTION_CHECKS_FAILING)
    );
}
