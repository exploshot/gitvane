use gitvane_core::remote_stacks::{CachedOpenPullRequests, bind_cached_pull_requests};
use shared_types::provider::ProviderKind;
use shared_types::{STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNode, StackProvenance};

const TRUNK: &str = "main";
const BRANCHES: [&str; 3] = ["feature-a", "feature-b", "feature-c"];
const OID: &str = "1111111111111111111111111111111111111111";
const REMOTE_REPOSITORY: &str = "remote-repository-1";

fn record(
    number: i32,
    head: &str,
    base: &str,
    repository: &store::RecordId,
) -> store::PullRequestRecord {
    store::PullRequestRecord {
        id: store::RecordId::generate().unwrap(),
        provider_repository_id: repository.clone(),
        remote_pull_request_id: format!("remote-{number}"),
        number,
        title: format!("change {number}"),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(OID).unwrap(),
        fetched_at: 0,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: store::PullRequestFacts {
            head_ref_name: Some(head.to_owned()),
            base_ref_name: Some(base.to_owned()),
            ..Default::default()
        },
        display: Default::default(),
    }
}

fn detected_stack() -> Stack {
    let parents = [TRUNK, BRANCHES[0], BRANCHES[1]];
    Stack {
        id: StackId::new("detected".to_owned()),
        repository_identity: "identity".to_owned(),
        trunk_branch: TRUNK.to_owned(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: BRANCHES
            .iter()
            .map(|branch| StackNode {
                branch_name: (*branch).to_owned(),
                tip_oid: OID.to_owned(),
                provider_binding: None,
            })
            .collect(),
        edges: BRANCHES
            .iter()
            .zip(parents)
            .map(|(child, parent)| StackEdge {
                child_branch: (*child).to_owned(),
                parent_branch: parent.to_owned(),
                fork_oid: OID.to_owned(),
                primary: true,
            })
            .collect(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}

#[test]
fn detected_stack_members_resolve_their_cached_open_pull_requests() {
    let repository_id = store::RecordId::generate().unwrap();
    let account = store::RecordId::generate().unwrap();
    let parents = [TRUNK, BRANCHES[0], BRANCHES[1]];
    let open: Vec<_> = BRANCHES
        .iter()
        .zip(parents)
        .enumerate()
        .map(|(index, (head, base))| record(index as i32 + 1, head, base, &repository_id))
        .collect();
    let cached = CachedOpenPullRequests::Ready {
        remote_name: "origin".to_owned(),
        provider: ProviderKind::GitHub,
        repository: store::ProviderRepositoryRecord {
            id: repository_id,
            provider_account_id: account.clone(),
            remote_repository_id: REMOTE_REPOSITORY.to_owned(),
            display_name: "repo".to_owned(),
            full_path: "owner/repo".to_owned(),
        },
        open,
        gap: None,
    };
    let mut stack = detected_stack();
    assert!(stack.nodes.iter().all(|node| node.provider_binding.is_none()));

    bind_cached_pull_requests(&mut stack, &cached);

    let bound: Vec<_> = stack
        .nodes
        .iter()
        .map(|node| node.provider_binding.as_ref().map(|binding| binding.change_request_number))
        .collect();
    assert_eq!(bound, vec![Some(1), Some(2), Some(3)]);
    assert!(stack.nodes.iter().all(|node| {
        node.provider_binding.as_ref().is_some_and(|binding| {
            binding.account_id == account.as_str()
                && binding.remote_repository_id == REMOTE_REPOSITORY
        })
    }));
}
