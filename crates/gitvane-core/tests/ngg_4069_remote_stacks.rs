use gitvane_core::remote_stacks::remote_only_stacks;
use shared_types::pr_query::PrQueryState;
use shared_types::pull_request_ipc::{NormalizedPullRequest, PullRequestDisplay};
use shared_types::{StackDiscoveryState, StackListing};

const TRUNK: &str = "main";
const BRANCHES: [&str; 3] = ["feature-a", "feature-b", "feature-c"];

fn pull_request(number: i32, head: &str, base: &str) -> NormalizedPullRequest {
    NormalizedPullRequest {
        id: format!("pr-{number}"),
        provider_repository_id: "repository".to_owned(),
        remote_pull_request_id: format!("remote-{number}"),
        number,
        title: format!("change {number}"),
        state: PrQueryState::Open,
        head_oid: format!("{number:040}"),
        fetched_at: 0,
        base_oid: None,
        author: Some("teammate".to_owned()),
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        display: PullRequestDisplay {
            head_branch: Some(head.to_owned()),
            base_branch: Some(base.to_owned()),
            ..PullRequestDisplay::default()
        },
    }
}

#[test]
fn synced_chain_without_local_metadata_is_one_remote_stack() {
    let open = vec![
        pull_request(3, BRANCHES[2], BRANCHES[1]),
        pull_request(1, BRANCHES[0], TRUNK),
        pull_request(2, BRANCHES[1], BRANCHES[0]),
    ];
    let listing = StackListing {
        stacks: Vec::new(),
        candidates: Vec::new(),
        rejected: Vec::new(),
        discovery_state: StackDiscoveryState::Available,
    };

    let stacks = remote_only_stacks(&open, &listing).expect("chain builds");

    assert_eq!(stacks.len(), 1);
    assert_eq!(stacks[0].trunk_branch, TRUNK);
    let names: Vec<&str> =
        stacks[0].branches.iter().map(|branch| branch.branch_name.as_str()).collect();
    assert_eq!(names, BRANCHES);
}

#[test]
fn fork_pull_request_without_head_branch_never_chains() {
    let mut fork = pull_request(9, "ignored", TRUNK);
    fork.display.head_branch = None;
    let open = vec![
        pull_request(1, BRANCHES[0], TRUNK),
        pull_request(2, BRANCHES[1], BRANCHES[0]),
        fork,
        pull_request(10, "other", TRUNK),
    ];

    let stacks = remote_only_stacks(&open, &StackListing::default()).expect("chain builds");

    assert_eq!(stacks.len(), 1);
    let names: Vec<&str> =
        stacks[0].branches.iter().map(|branch| branch.branch_name.as_str()).collect();
    assert_eq!(names, &BRANCHES[..2]);
}
