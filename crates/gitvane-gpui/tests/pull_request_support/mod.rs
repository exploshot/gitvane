use gitvane_core::repository_pull_requests::{
    LinkedPullRequests, LocalListing, RepositoryPullRequests,
};
use gitvane_gpui::model::{
    PullRequestRowView, RepositoryPullRequestsBody, RepositoryPullRequestsModel,
};
use shared_types::PrQueryState;
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrReviewDecision, PullRequestDisplay};
use shared_types::pull_request_ipc::{PrCacheFreshness, PrPageResponse};

pub const NOW: i64 = 1_000_000;
pub const FULL_PATH: &str = "octo/widgets";
pub const CI_LABEL: &str = "passing";
const UPDATED_SECONDS_AGO: i64 = 7_200;
const CONNECTION: &str = "connection";

pub fn repository() -> ProviderRepository {
    ProviderRepository {
        connection_id: CONNECTION.to_owned(),
        remote_id: "remote".to_owned(),
        full_path: FULL_PATH.to_owned(),
        web_url: "https://example.test/octo/widgets".to_owned(),
        can_write: true,
    }
}

pub fn pull_request(number: i32, draft: bool) -> NormalizedPullRequest {
    NormalizedPullRequest {
        id: format!("pr-{number}"),
        provider_repository_id: "repo".to_owned(),
        remote_pull_request_id: format!("remote-{number}"),
        number,
        title: format!("Change {number}"),
        state: PrQueryState::Open,
        head_oid: "head".to_owned(),
        fetched_at: NOW,
        base_oid: None,
        author: Some("octo".to_owned()),
        labels: None,
        review_decision: Some(PrReviewDecision::Approved),
        provider_updated_at: Some(NOW - UPDATED_SECONDS_AGO),
        display: PullRequestDisplay {
            draft: Some(draft),
            ci_rollup: Some(CI_LABEL.to_owned()),
            ..PullRequestDisplay::default()
        },
    }
}

pub fn linked_listing(items: Vec<NormalizedPullRequest>) -> LinkedPullRequests {
    assert!(!items.is_empty());
    LinkedPullRequests {
        repository: repository(),
        stale_remote_url: None,
        page: PrPageResponse {
            returned: items.len(),
            items,
            page: 0,
            limit: 50,
            has_more: false,
            truncated: false,
            freshness: PrCacheFreshness::Fresh { fetched_at: NOW },
            provider_account_id: "account".to_owned(),
            needs_fact_refresh: false,
        },
        open_pull_requests: Vec::new(),
        local: LocalListing::Listed(Vec::new()),
    }
}

pub fn listed_rows(items: Vec<NormalizedPullRequest>) -> Vec<PullRequestRowView> {
    let returned = items.len();
    let listing = RepositoryPullRequests::Linked(Box::new(linked_listing(items)));
    let mut model = RepositoryPullRequestsModel::default();
    let generation = model.begin_load();
    model.apply_loaded(generation, &listing, NOW).expect("listing applies");
    let Some(RepositoryPullRequestsBody::Linked(view)) = model.body() else {
        panic!("linked listing");
    };
    assert_eq!(view.rows.len(), returned);
    view.rows.clone()
}
