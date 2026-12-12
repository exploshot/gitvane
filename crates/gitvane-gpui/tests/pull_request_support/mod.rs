use shared_types::PrQueryState;
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrReviewDecision, PullRequestDisplay};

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
