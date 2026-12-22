use gitvane_core::pull_requests::process_cache_snapshot;
use gitvane_core::repository_pull_requests::{LinkPlan, plan_link};
use shared_types::pr_query::PrQueryState;
use shared_types::{ForwardRepositoryLinkResolution, LinkedProviderRepository};
use store::{
    CommitOid, PullRequestCacheSnapshot, PullRequestRecord, PullRequestState, PullRequestSyncScope,
    RecordId,
};

const ACCOUNT: &str = "account";
const HOST: &str = "example.test";
const FIRST_PATH: &str = "octo/widgets";
const REMOTE_ID: &str = "remote";
const HEAD_OID: &str = "1111111111111111111111111111111111111111";
const PAGE_LIMIT: u32 = 2;

fn repository(full_path: &str) -> LinkedProviderRepository {
    LinkedProviderRepository {
        provider_account_id: ACCOUNT.to_owned(),
        host: HOST.to_owned(),
        full_path: full_path.to_owned(),
    }
}

#[test]
fn linked_resolutions_connect_with_their_remote_id() {
    let cases = [
        (ForwardRepositoryLinkResolution::Resolved { repository: repository(FIRST_PATH) }, None),
        (
            ForwardRepositoryLinkResolution::AlreadyLinkedElsewhere {
                repository: repository(FIRST_PATH),
            },
            None,
        ),
        (
            ForwardRepositoryLinkResolution::ProviderRepositoryAlreadyLinked {
                repository: repository(FIRST_PATH),
            },
            None,
        ),
        (
            ForwardRepositoryLinkResolution::Unverified {
                repository: repository(FIRST_PATH),
                linked_remote_id: Some(REMOTE_ID.to_owned()),
            },
            Some(REMOTE_ID.to_owned()),
        ),
    ];
    let population = cases.len();
    let mut checked = 0;
    for (resolution, linked_remote_id) in cases {
        assert_eq!(
            plan_link(resolution),
            LinkPlan::Connect { repository: repository(FIRST_PATH), linked_remote_id }
        );
        checked += 1;
    }
    assert!(population > 0);
    assert_eq!(checked, population);
}

fn cached(number: i32, state: PullRequestState, repository: &RecordId) -> PullRequestRecord {
    PullRequestRecord {
        id: RecordId::generate().expect("pull request id"),
        provider_repository_id: repository.clone(),
        remote_pull_request_id: format!("request-{number}"),
        number,
        title: format!("Pull request {number}"),
        state,
        head_oid: CommitOid::parse(HEAD_OID).expect("head oid"),
        fetched_at: 0,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
        display: Default::default(),
    }
}

fn first_open_page_has_more(states: &[PullRequestState]) -> bool {
    let repository = RecordId::generate().expect("repository id");
    let items = (1..).zip(states).map(|(number, state)| cached(number, *state, &repository));
    let snapshot = PullRequestCacheSnapshot {
        items: items.collect(),
        scope: PullRequestSyncScope {
            provider_account_id: RecordId::generate().expect("account id"),
            provider_repository_id: repository.clone(),
        },
        state: None,
        next_cursor: None,
        needs_fact_refresh: false,
    };
    let open = Some(PrQueryState::Open);
    let page = process_cache_snapshot(snapshot, open, 0, PAGE_LIMIT, 0, ACCOUNT.to_owned())
        .expect("first page");
    assert_eq!(page.items.len(), PAGE_LIMIT as usize);
    page.has_more
}

#[test]
fn a_full_page_offers_more_only_when_another_matching_pull_request_is_cached() {
    let (open, merged) = (PullRequestState::Open, PullRequestState::Merged);
    assert!(!first_open_page_has_more(&[open, open, merged]));
    assert!(first_open_page_has_more(&[open, open, merged, open]));
}
