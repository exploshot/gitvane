use gitvane_core::pull_requests::normalize_pull_request;
use gitvane_core::remote_stacks::{StackMember, pull_request_stacks, remote_only_stacks};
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

#[test]
fn a_middle_layer_knows_its_place_the_fork_above_it_and_ignores_a_foreign_fork() {
    let mut lowest = synced_record(1, Some("layer-1"), TRUNK);
    lowest.state = store::PullRequestState::Merged;
    let all: Vec<NormalizedPullRequest> = [
        lowest,
        synced_record(2, Some("layer-2"), "layer-1"),
        synced_record(3, Some("layer-3"), "layer-2"),
        synced_record(4, Some("layer-4"), "layer-3"),
        synced_record(5, Some("side"), "layer-3"),
        synced_record(9, None, "layer-2"),
        synced_record(10, Some("unrelated"), TRUNK),
        synced_record(11, Some("another"), TRUNK),
    ]
    .into_iter()
    .map(normalize_pull_request)
    .collect();
    let numbers = |members: &[StackMember]| -> Vec<u64> {
        members.iter().map(|member| member.number).collect()
    };

    let above_the_fork = pull_request_stacks(&all, 4).expect("stack reads");
    let below_the_fork = pull_request_stacks(&all, 2).expect("stack reads");

    assert_eq!(above_the_fork.len(), 1);
    assert_eq!(numbers(&above_the_fork[0].path), [2, 3, 4]);
    assert_eq!(numbers(&above_the_fork[0].others), [5]);
    assert_eq!(below_the_fork.len(), 2);
    assert!(pull_request_stacks(&all, 9).expect("stack reads").is_empty());
}

#[test]
fn a_merged_integration_branch_pull_request_is_never_a_layer() {
    let mut integration = synced_record(10, Some("release/1.0"), TRUNK);
    integration.state = store::PullRequestState::Merged;
    let all: Vec<NormalizedPullRequest> =
        [integration, synced_record(20, Some("hotfix"), "release/1.0")]
            .into_iter()
            .map(normalize_pull_request)
            .collect();

    assert!(pull_request_stacks(&all, 20).expect("stack reads").is_empty());
}
