use gitvane_core::repository_pull_requests::{
    LinkedPullRequests, LocalListing, RepositoryPullRequests,
};
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    PullRequestBarAction, PullRequestBarEffect, PullRequestBarState, PullRequestCommand,
    PullRequestRowView, RepositoryPullRequestsBody, RepositoryPullRequestsModel, ReviewTarget,
};
use pull_request_support::{NOW, pull_request, repository};
use shared_types::provider::ProviderIssueCommentRequest;
use shared_types::pull_request_ipc::{PrCacheFreshness, PrPageResponse};

mod pull_request_support;

const NUMBER: i32 = 7;
const DRAFT: &str = "  looks good  ";
const TRIMMED: &str = "looks good";

fn listed_row() -> PullRequestRowView {
    let listing = RepositoryPullRequests::Linked(Box::new(LinkedPullRequests {
        repository: repository(),
        stale_remote_url: None,
        page: PrPageResponse {
            items: vec![pull_request(NUMBER, false)],
            page: 0,
            limit: 50,
            returned: 1,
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
    view.row(NUMBER as u64).expect("listed row").clone()
}

fn posted(bar: &mut PullRequestBarState, row: &PullRequestRowView) -> ProviderIssueCommentRequest {
    bar.apply(PullRequestBarAction::EditCommentDraft(DRAFT.to_owned()), row, true);
    let effect = bar.apply(PullRequestBarAction::PostComment, row, true);
    let PullRequestBarEffect::Run(PullRequestCommand::Comment(request)) = effect else {
        panic!("posting a comment runs a comment command");
    };
    request
}

#[test]
fn posting_a_comment_dispatches_for_the_selected_pull_request() {
    let row = listed_row();
    let mut bar = PullRequestBarState::default();
    let request = posted(&mut bar, &row);
    assert_eq!(request.number, row.number);
    assert_eq!(request.body, TRIMMED);
    assert_eq!(
        format!("{:?}", request.repository),
        format!("{:?}", ReviewTarget::from_row(&row).repository().expect("repository"))
    );
    assert!(bar.view_for(&row, true).busy);
    assert!(matches!(
        bar.apply(PullRequestBarAction::PostComment, &row, true),
        PullRequestBarEffect::Refused(reason) if reason == copy::PR_ACTION_BUSY
    ));
    assert!(bar.finish(true));
    assert!(bar.view_for(&row, true).comment_draft.is_empty());
}

#[test]
fn an_unconfirmed_post_keeps_the_draft() {
    let row = listed_row();
    let mut bar = PullRequestBarState::default();
    posted(&mut bar, &row);
    assert!(!bar.finish(false));
    assert_eq!(bar.view_for(&row, true).comment_draft, DRAFT);
}

#[test]
fn the_draft_belongs_to_one_pull_request() {
    let row = listed_row();
    let other =
        PullRequestRowView { key: "other".to_owned(), number: row.number + 1, ..row.clone() };
    let mut bar = PullRequestBarState::default();
    bar.apply(PullRequestBarAction::EditCommentDraft(DRAFT.to_owned()), &row, true);
    assert!(bar.view_for(&other, true).comment_draft.is_empty());
    assert!(matches!(
        bar.apply(PullRequestBarAction::PostComment, &other, true),
        PullRequestBarEffect::Refused(reason) if reason == copy::PR_COMMENT_EMPTY
    ));
    assert_eq!(bar.view_for(&row, true).comment_draft, DRAFT);
}

#[test]
fn posting_a_comment_dispatches_for_the_selected_pull_request() {
    let row = listed_row();
    let mut bar = PullRequestBarState::default();
    bar.apply(PullRequestBarAction::EditCommentDraft(DRAFT.to_owned()), &row, true);
    let effect = bar.apply(PullRequestBarAction::PostComment, &row, true);
    let PullRequestBarEffect::Run(PullRequestCommand::Comment(request)) = effect else {
        panic!("posting a comment runs a comment command");
    };
    assert_eq!(request.number, row.number);
    assert_eq!(request.body, TRIMMED);
    assert!(bar.view(true).busy);
    assert!(bar.finish(true));
    assert!(bar.view(true).comment_draft.is_empty());
}

#[test]
fn an_empty_comment_does_not_dispatch() {
    let row = listed_row();
    let mut bar = PullRequestBarState::default();
    bar.apply(PullRequestBarAction::EditCommentDraft("   ".to_owned()), &row, true);
    let effect = bar.apply(PullRequestBarAction::PostComment, &row, true);
    assert!(
        matches!(effect, PullRequestBarEffect::Refused(reason) if reason == copy::PR_COMMENT_EMPTY)
    );
    assert!(!bar.view(true).busy);
}
