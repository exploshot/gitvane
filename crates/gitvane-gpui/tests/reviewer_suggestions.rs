use gitvane_core::repository_pull_requests::{
    LinkedPullRequests, LocalListing, RepositoryPullRequests,
};
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    PullRequestBarAction, PullRequestBarEffect, PullRequestBarState, PullRequestCommand,
    PullRequestHead, PullRequestRowView, RepositoryPullRequestsBody, RepositoryPullRequestsModel,
    ReviewTarget, ReviewerPool, ReviewerSearchOutcome,
};
use pull_request_support::{NOW, pull_request, repository};
use shared_types::provider::{ProviderPullRequestAction, ProviderReviewerCandidate};
use shared_types::pull_request_ipc::{
    PrCacheFreshness, PrPageResponse, PullRequestReviewerDisplay, PullRequestReviewerDisplayKind,
};

mod pull_request_support;

const CURRENT: i32 = 7;
const PAST: i32 = 8;
const PAST_REVIEWER: &str = "alice";
const COLLABORATOR: &str = "alvin";
const STRANGER: &str = "mallory";
const QUERY: &str = "al";
const HEAD: &str = "head";
const LISTED_ROWS: usize = 2;

fn listed_rows() -> Vec<PullRequestRowView> {
    let current = pull_request(CURRENT, false);
    let mut past = pull_request(PAST, false);
    past.display.reviewers = Some(vec![PullRequestReviewerDisplay {
        kind: Some(PullRequestReviewerDisplayKind::User),
        login: PAST_REVIEWER.to_owned(),
        avatar_url: None,
        state: None,
    }]);
    let listing = RepositoryPullRequests::Linked(Box::new(LinkedPullRequests {
        repository: repository(),
        stale_remote_url: None,
        page: PrPageResponse {
            items: vec![current, past],
            page: 0,
            limit: 50,
            returned: LISTED_ROWS,
            truncated: false,
            freshness: PrCacheFreshness::Fresh { fetched_at: NOW },
            provider_account_id: "account".to_owned(),
            needs_fact_refresh: false,
        },
        open_pull_requests: Vec::new(),
        local: LocalListing::Listed(Vec::new()),
    }));
    let mut model = RepositoryPullRequestsModel::default();
    let generation = model.begin_load();
    model.apply_loaded(generation, &listing, NOW).expect("listing applies");
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked listing");
    };
    view.rows.clone()
}

#[test]
fn reviewer_typeahead_ranks_past_reviewers_first_and_refuses_unknown_logins() {
    let rows = listed_rows();
    assert_eq!(rows.len(), LISTED_ROWS);
    let mut current =
        rows.iter().find(|row| row.number == CURRENT as u64).expect("current").clone();
    current.head = Some(PullRequestHead { branch: "feature".to_owned(), oid: HEAD.to_owned() });
    let mut bar = PullRequestBarState::default();

    let effect =
        bar.apply(PullRequestBarAction::EditReviewerDraft(QUERY.to_owned()), &current, true);
    assert!(matches!(effect, PullRequestBarEffect::SearchReviewers(ref query) if query == QUERY));
    let revision = bar.begin_reviewer_search(ReviewerPool::of(&rows, &current));
    let candidates = vec![
        ProviderReviewerCandidate { login: COLLABORATOR.to_owned(), name: None },
        ProviderReviewerCandidate { login: PAST_REVIEWER.to_owned(), name: None },
    ];
    assert!(matches!(
        bar.finish_reviewer_search(revision, Ok(candidates)),
        ReviewerSearchOutcome::Settled
    ));
    let logins: Vec<String> = bar
        .view(true)
        .reviewer_suggestions
        .into_iter()
        .map(|suggestion| suggestion.login)
        .collect();
    assert_eq!(logins, [PAST_REVIEWER, COLLABORATOR]);

    let searching =
        bar.apply(PullRequestBarAction::EditReviewerDraft(STRANGER.to_owned()), &current, true);
    assert!(matches!(searching, PullRequestBarEffect::SearchReviewers(_)));
    let revision = bar.begin_reviewer_search(ReviewerPool::of(&rows, &current));
    let queued = bar.apply(PullRequestBarAction::AddReviewer, &current, true);
    assert!(matches!(queued, PullRequestBarEffect::None));
    let ReviewerSearchOutcome::Resolved(login) =
        bar.finish_reviewer_search(revision, Ok(Vec::new()))
    else {
        panic!("queued login resolves after the search");
    };
    assert_eq!(login, STRANGER);
    let refused = bar.apply(PullRequestBarAction::PickReviewer(login), &current, true);
    assert!(
        matches!(refused, PullRequestBarEffect::Refused(reason) if reason == copy::PR_REVIEWER_UNKNOWN)
    );

    bar.apply(PullRequestBarAction::EditReviewerDraft(QUERY.to_owned()), &current, true);
    let revision = bar.begin_reviewer_search(ReviewerPool::of(&rows, &current));
    assert!(matches!(
        bar.finish_reviewer_search(revision, Ok(Vec::new())),
        ReviewerSearchOutcome::Settled
    ));
    let picked =
        bar.apply(PullRequestBarAction::PickReviewer(PAST_REVIEWER.to_owned()), &current, true);
    let PullRequestBarEffect::Run(PullRequestCommand::Action(request)) = picked else {
        panic!("picked reviewer runs an action");
    };
    assert_eq!(
        request.action,
        ProviderPullRequestAction::RequestReviewers { reviewers: vec![PAST_REVIEWER.to_owned()] }
    );

    bar.apply(PullRequestBarAction::EditReviewerDraft(QUERY.to_owned()), &current, true);
    let stale = bar.begin_reviewer_search(ReviewerPool::of(&rows, &current));
    bar.reset();
    bar.apply(PullRequestBarAction::EditReviewerDraft(QUERY.to_owned()), &current, true);
    bar.begin_reviewer_search(ReviewerPool::of(&rows, &current));
    let late = vec![ProviderReviewerCandidate { login: COLLABORATOR.to_owned(), name: None }];
    assert!(matches!(
        bar.finish_reviewer_search(stale, Ok(late)),
        ReviewerSearchOutcome::Superseded
    ));
    let remaining: Vec<String> = bar
        .view(true)
        .reviewer_suggestions
        .into_iter()
        .map(|suggestion| suggestion.login)
        .collect();
    assert_eq!(remaining, [PAST_REVIEWER]);
}

#[test]
fn review_without_repository_tab_suggests_past_reviewers_from_its_list() {
    let rows = listed_rows();
    let current = rows.iter().find(|row| row.number == CURRENT as u64).expect("current").clone();
    let target = ReviewTarget::from_row(&current).in_list(&rows);
    let mut bar = PullRequestBarState::default();
    bar.apply(PullRequestBarAction::EditReviewerDraft(QUERY.to_owned()), &current, true);
    let pool = ReviewerPool::of(target.listed_rows().chain([&current]), &current);
    let revision = bar.begin_reviewer_search(pool);
    bar.finish_reviewer_search(revision, Ok(Vec::new()));
    let logins: Vec<String> = bar
        .view(true)
        .reviewer_suggestions
        .into_iter()
        .map(|suggestion| suggestion.login)
        .collect();
    assert_eq!(logins, [PAST_REVIEWER]);
}
