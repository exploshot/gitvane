use shared_types::multiplan::{
    Multiplan, MultiplanBucket, MultiplanBuildWindow, MultiplanCiStatus, MultiplanDependency,
    MultiplanDependencyKind, MultiplanGroup, MultiplanPr, MultiplanPrLiveState, MultiplanPrSource,
    MultiplanPrStatus, MultiplanRepository, MultiplanRepositoryState, MultiplanSize,
    MultiplanSnapshot, ProviderPrIdentity,
};
use shared_types::{PrReviewDecision, PullRequestMergeability};
use workspace_runtime::multiplan::analyse_multiplan;

fn live_state(
    review_decision: Option<PrReviewDecision>,
    mergeable: Option<PullRequestMergeability>,
) -> MultiplanPrLiveState {
    MultiplanPrLiveState { review_decision, mergeable }
}

fn pr(id: &str, status: MultiplanPrStatus, live: Option<MultiplanPrLiveState>) -> MultiplanPr {
    MultiplanPr {
        id: id.to_owned(),
        multiplan_id: "multiplan".to_owned(),
        key: id.to_owned(),
        source: MultiplanPrSource::Provider {
            identity: ProviderPrIdentity {
                provider_account_id: "provider".to_owned(),
                repository_remote_id: "remote".to_owned(),
                remote_pull_request_id: id.to_owned(),
            },
        },
        repository_id: "repository".to_owned(),
        repository: MultiplanRepository::unresolved("repository"),
        repository_state: MultiplanRepositoryState::Available,
        group_id: "group".to_owned(),
        title: id.to_owned(),
        stack_id: None,
        stack_position: None,
        status,
        ci: MultiplanCiStatus::Green,
        live_state: live,
        content_hash: "hash".to_owned(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: MultiplanSize::M,
        estimated_minutes: None,
        updated_at_ms: 0,
    }
}

fn snapshot(prs: Vec<MultiplanPr>, dependencies: Vec<MultiplanDependency>) -> MultiplanSnapshot {
    MultiplanSnapshot {
        multiplan: Multiplan {
            id: "multiplan".to_owned(),
            title: "Multiplan".to_owned(),
            revision: 1,
            content_hash: "hash".to_owned(),
            repository_ids: vec!["repository".to_owned()],
            agent_questions_enabled: false,
            goal: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        groups: vec![MultiplanGroup {
            id: "group".to_owned(),
            multiplan_id: "multiplan".to_owned(),
            label: "Group".to_owned(),
            order: 0,
        }],
        prs,
        dependencies,
        questions: Vec::new(),
        decisions: Vec::new(),
        approvals: Vec::new(),
        read_marks: Vec::new(),
        build_window: Some(MultiplanBuildWindow {
            multiplan_id: "multiplan".to_owned(),
            zone: "Europe/Berlin".to_owned(),
            local_start: "23:00".to_owned(),
            local_end: None,
            days: vec![0],
            enabled: true,
        }),
    }
}

fn stacked(mut pr: MultiplanPr, position: i64) -> MultiplanPr {
    pr.stack_id = Some("stack".to_owned());
    pr.stack_position = Some(position);
    pr
}

fn stack_edge() -> MultiplanDependency {
    MultiplanDependency {
        id: "parent-child".to_owned(),
        multiplan_id: "multiplan".to_owned(),
        from_pr_id: "parent".to_owned(),
        to_pr_id: "child".to_owned(),
        kind: MultiplanDependencyKind::Stack,
        evidence: None,
    }
}

fn bucket_of(snapshot: &MultiplanSnapshot, pr_id: &str) -> Option<MultiplanBucket> {
    analyse_multiplan(snapshot, None)
        .expect("analysis")
        .board
        .iter()
        .find(|group| group.pr_ids.iter().any(|id| id == pr_id))
        .map(|group| group.bucket)
}

#[test]
fn changes_requested_blocks_readiness() {
    let blocked = live_state(Some(PrReviewDecision::ChangesRequested), None);
    let approved = live_state(Some(PrReviewDecision::Approved), None);
    let with_blocked =
        snapshot(vec![pr("a", MultiplanPrStatus::NotStarted, Some(blocked))], vec![]);
    let with_approved =
        snapshot(vec![pr("a", MultiplanPrStatus::NotStarted, Some(approved))], vec![]);
    let blocked_bucket = bucket_of(&with_blocked, "a");
    let approved_bucket = bucket_of(&with_approved, "a");
    assert_eq!(blocked_bucket, Some(MultiplanBucket::Waiting));
    assert!(approved_bucket.is_some());
    assert_ne!(approved_bucket, Some(MultiplanBucket::Waiting));
}

#[test]
fn conflicting_pull_request_blocks_readiness() {
    let conflicting = live_state(None, Some(PullRequestMergeability::Conflicting));
    let snapshot =
        snapshot(vec![pr("a", MultiplanPrStatus::NotStarted, Some(conflicting))], vec![]);
    assert_eq!(bucket_of(&snapshot, "a"), Some(MultiplanBucket::Waiting));
}

#[test]
fn merged_dependency_unblocks_dependant() {
    let open_parent = snapshot(
        vec![
            stacked(pr("parent", MultiplanPrStatus::NotStarted, None), 0),
            stacked(pr("child", MultiplanPrStatus::NotStarted, None), 1),
        ],
        vec![stack_edge()],
    );
    let merged_parent = snapshot(
        vec![
            stacked(pr("parent", MultiplanPrStatus::Merged, None), 0),
            stacked(pr("child", MultiplanPrStatus::NotStarted, None), 1),
        ],
        vec![stack_edge()],
    );
    assert_eq!(bucket_of(&open_parent, "child"), Some(MultiplanBucket::Waiting));
    let unblocked = bucket_of(&merged_parent, "child");
    assert!(unblocked.is_some());
    assert_ne!(unblocked, Some(MultiplanBucket::Waiting));
    assert_eq!(bucket_of(&merged_parent, "parent"), None);
}

fn merge_first_edge() -> MultiplanDependency {
    MultiplanDependency { kind: MultiplanDependencyKind::MergeFirst, ..stack_edge() }
}

#[test]
fn closed_predecessor_blocks_dependant() {
    let stack_members = snapshot(
        vec![
            stacked(pr("parent", MultiplanPrStatus::Closed, None), 0),
            stacked(pr("child", MultiplanPrStatus::NotStarted, None), 1),
        ],
        vec![stack_edge()],
    );
    let independent = snapshot(
        vec![
            pr("parent", MultiplanPrStatus::Closed, None),
            pr("child", MultiplanPrStatus::NotStarted, None),
        ],
        vec![merge_first_edge()],
    );
    for closed in [stack_members, independent] {
        assert_eq!(bucket_of(&closed, "child"), Some(MultiplanBucket::Waiting));
        assert_eq!(bucket_of(&closed, "parent"), None);
    }
}

#[test]
fn merge_first_edge_waits_for_the_predecessor_and_rejects_same_stack_edges() {
    let open = snapshot(
        vec![
            pr("parent", MultiplanPrStatus::NotStarted, None),
            pr("child", MultiplanPrStatus::NotStarted, None),
        ],
        vec![merge_first_edge()],
    );
    assert_eq!(bucket_of(&open, "child"), Some(MultiplanBucket::Waiting));
    let merged = snapshot(
        vec![
            pr("parent", MultiplanPrStatus::Merged, None),
            pr("child", MultiplanPrStatus::NotStarted, None),
        ],
        vec![merge_first_edge()],
    );
    assert_ne!(bucket_of(&merged, "child"), Some(MultiplanBucket::Waiting));
    let mut parent = pr("parent", MultiplanPrStatus::NotStarted, None);
    let mut child = pr("child", MultiplanPrStatus::NotStarted, None);
    parent.stack_id = Some("stack".to_owned());
    parent.stack_position = Some(0);
    child.stack_id = Some("stack".to_owned());
    child.stack_position = Some(1);
    let same_stack = snapshot(vec![parent, child], vec![merge_first_edge()]);
    assert!(matches!(
        analyse_multiplan(&same_stack, None),
        Err(shared_errors::Error::Multiplan {
            reason: shared_errors::MultiplanRejection::MergeFirstWithinStack { .. }
        })
    ));
}
