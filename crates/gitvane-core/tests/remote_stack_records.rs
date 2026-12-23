use gitvane_core::pull_requests::normalize_pull_request;
use gitvane_core::remote_stacks::remote_only_stacks;
use shared_types::pull_request_ipc::NormalizedPullRequest;
use shared_types::{StackDiscoveryState, StackListing};

const TRUNK: &str = "main";
const BRANCHES: [&str; 3] = ["feature-a", "feature-b", "feature-c"];

const OID: &str = "1111111111111111111111111111111111111111";

fn synced_record(number: i32, head: Option<&str>, base: &str) -> store::PullRequestRecord {
    store::PullRequestRecord {
        id: store::RecordId::generate().expect("id"),
        provider_repository_id: store::RecordId::generate().expect("repository id"),
        remote_pull_request_id: format!("remote-{number}"),
        number,
        title: format!("change {number}"),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(OID).expect("oid"),
        fetched_at: 0,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: store::PullRequestFacts {
            head_ref_name: head.map(str::to_owned),
            base_ref_name: Some(base.to_owned()),
            ..Default::default()
        },
        display: Default::default(),
    }
}

#[test]
fn synced_fork_record_never_chains_through_normalization() {
    let open: Vec<NormalizedPullRequest> = [
        synced_record(1, Some(BRANCHES[0]), TRUNK),
        synced_record(2, Some(BRANCHES[1]), BRANCHES[0]),
        synced_record(9, None, TRUNK),
        synced_record(10, Some("other"), TRUNK),
    ]
    .into_iter()
    .map(normalize_pull_request)
    .collect();

    let stacks = remote_only_stacks(
        &open,
        &StackListing {
            stacks: Vec::new(),
            candidates: Vec::new(),
            rejected: Vec::new(),
            discovery_state: StackDiscoveryState::Available,
        },
    )
    .expect("chain builds");

    assert_eq!(stacks.len(), 1);
    assert_eq!(stacks[0].branches.len(), 2);
}
