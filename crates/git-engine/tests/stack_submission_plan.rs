use crate::common;

use common::bare_remote::BareRemoteFixture;
use git_engine::{
    ChangeRequestKey, CommitAncestry, ObservedProviderState, ProviderRepositoryKey,
    StackProviderSyncPlan, StackProviderSyncStep, ValidatedStack, diff_against_observed,
    plan_stack_submission, plan_stack_subtree_submission, project_for_providers, validate_stack,
    verify_submission_preview_is_current,
};
use git2::Oid;
use shared_errors::{Error, StackRejection};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNode, StackProjectedBase,
    StackProjectedChain, StackProvenance, StackProviderBinding, StackProviderProjection,
    StackSubmissionAction, StackSubmissionObservedTip, StackSubmissionRemoteTip,
};

const STACK_ID: &str = "submission-plan";
const REPOSITORY_IDENTITY: &str = "repository";
const REMOTE: &str = "origin";
const OTHER_REMOTE: &str = "upstream";
const MAIN: &str = "main";
const A: &str = "stack/a";
const B: &str = "stack/b";
const C: &str = "stack/c";
const ACCOUNT: &str = "account";
const REPOSITORY: &str = "repository-1";
const STACK_NUMBER: u64 = 42;
const PR_A: u64 = 11;
const PR_B: u64 = 12;
const PR_C: u64 = 13;
const PR_UNBOUND: u64 = 99;
const STALE_FIXTURE: &str = "submission-plan-stale";
const ACTION_INTEGRITY_FIXTURE: &str = "submission-plan-action-integrity";
const MAIN_REF: &str = "refs/heads/main";
const HEADS_PREFIX: &str = "refs/heads/";
const REFLOG_MESSAGE: &str = "test";
const MOVED_MESSAGE: &str = "moved";

struct AllAncestry;

impl CommitAncestry for AllAncestry {
    fn is_ancestor(&self, _: &str, _: &str) -> Result<bool, Error> {
        Ok(true)
    }
}

fn oid(number: u8) -> String {
    format!("{:040x}", u128::from(number) + 1)
}

fn repository() -> ProviderRepositoryKey {
    ProviderRepositoryKey {
        provider: ProviderKind::GitHub,
        remote_repository_id: REPOSITORY.to_string(),
    }
}

fn key(number: u64) -> ChangeRequestKey {
    ChangeRequestKey { repository: repository(), number }
}

fn binding(number: u64) -> StackProviderBinding {
    StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: ACCOUNT.to_string(),
        remote_repository_id: REPOSITORY.to_string(),
        source_repository_id: None,
        change_request_number: number,
        last_seen_head_oid: oid(number as u8),
        target_branch: MAIN.to_string(),
        state: ProviderRequestState::Open,
    }
}

fn node(branch: &str, number: u64) -> StackNode {
    StackNode {
        branch_name: branch.to_string(),
        tip_oid: oid(number as u8),
        provider_binding: Some(binding(number)),
    }
}

fn candidate(identity: &str) -> Stack {
    Stack {
        id: StackId::new(STACK_ID.to_string()),
        repository_identity: identity.to_string(),
        trunk_branch: MAIN.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![node(A, PR_A), node(B, PR_B), node(C, PR_C)],
        edges: vec![
            StackEdge {
                child_branch: A.to_string(),
                parent_branch: MAIN.to_string(),
                fork_oid: oid(PR_A as u8),
                primary: true,
            },
            StackEdge {
                child_branch: B.to_string(),
                parent_branch: A.to_string(),
                fork_oid: oid(PR_A as u8),
                primary: true,
            },
            StackEdge {
                child_branch: C.to_string(),
                parent_branch: B.to_string(),
                fork_oid: oid(PR_B as u8),
                primary: true,
            },
        ],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}

fn validated(identity: &str) -> ValidatedStack {
    validate_stack(&candidate(identity), &AllAncestry).unwrap()
}

fn chain() -> StackProjectedChain {
    StackProjectedChain {
        bottom_to_top_branches: [A, B, C].into_iter().map(str::to_string).collect(),
    }
}

fn projection() -> StackProviderProjection {
    StackProviderProjection {
        stack_id: StackId::new(STACK_ID.to_string()),
        native_child_by_branch: std::collections::BTreeMap::from([(A.to_string(), B.to_string())]),
        native_chains: vec![chain()],
        base_chains: Vec::new(),
        change_request_bases: vec![StackProjectedBase {
            branch_name: B.to_string(),
            target_branch: A.to_string(),
        }],
        unprojected_edges: Vec::new(),
        rejected_overrides: Vec::new(),
    }
}

fn sync(steps: Vec<StackProviderSyncStep>) -> StackProviderSyncPlan {
    StackProviderSyncPlan { steps, native_fallbacks: Vec::new(), rejections: Vec::new() }
}

fn tips(entries: &[(&str, StackSubmissionRemoteTip)]) -> Vec<StackSubmissionObservedTip> {
    entries
        .iter()
        .map(|(branch, tip)| StackSubmissionObservedTip {
            branch_name: (*branch).to_string(),
            tip: tip.clone(),
        })
        .collect()
}

fn at(number: u8) -> StackSubmissionRemoteTip {
    StackSubmissionRemoteTip::AtOid { oid: oid(number) }
}

fn all_absent() -> Vec<StackSubmissionObservedTip> {
    tips(&[
        (A, StackSubmissionRemoteTip::Absent),
        (B, StackSubmissionRemoteTip::Absent),
        (C, StackSubmissionRemoteTip::Absent),
    ])
}

fn no_push() -> Vec<StackSubmissionObservedTip> {
    tips(&[(A, at(PR_A as u8)), (B, at(PR_B as u8)), (C, at(PR_C as u8))])
}

fn plan(
    steps: Vec<StackProviderSyncStep>,
    observations: Vec<StackSubmissionObservedTip>,
) -> shared_types::StackSubmissionPreview {
    plan_stack_submission(
        &validated(REPOSITORY_IDENTITY),
        &projection(),
        &sync(steps),
        REMOTE,
        &observations,
    )
    .unwrap()
}

#[test]
fn three_layer_plan_orders_lease_pushes_bottom_to_top_before_provider_steps() {
    let preview = plan(
        vec![StackProviderSyncStep::RetargetChangeRequestBase {
            change_request: key(PR_B),
            branch_name: B.to_string(),
            target_branch: A.to_string(),
        }],
        all_absent(),
    );
    assert_eq!(preview.layers_bottom_to_top.len(), 3);
    assert_eq!(preview.planned_actions.len(), 4);
    for (action, branch) in preview.planned_actions.iter().take(3).zip([A, B, C]) {
        assert!(
            matches!(action, StackSubmissionAction::LeasePush { layer, .. } if layer.branch_name == branch)
        );
    }
    assert!(matches!(preview.planned_actions[3], StackSubmissionAction::RetargetBase { .. }));
}

#[test]
fn plan_fences_each_layer_with_the_observed_remote_tip() {
    let preview = plan(Vec::new(), tips(&[(A, at(1)), (B, at(2)), (C, at(3))]));
    assert_eq!(preview.planned_actions.len(), 3);
    for (action, expected) in preview.planned_actions.iter().zip([at(1), at(2), at(3)]) {
        assert!(
            matches!(action, StackSubmissionAction::LeasePush { lease_fence, .. } if *lease_fence == expected)
        );
    }
}

#[test]
fn plan_fences_an_unpublished_layer_as_absent() {
    let preview = plan(
        Vec::new(),
        tips(&[(A, at(PR_A as u8)), (B, StackSubmissionRemoteTip::Absent), (C, at(PR_C as u8))]),
    );
    assert_eq!(preview.planned_actions.len(), 1);
    assert!(
        matches!(&preview.planned_actions[0], StackSubmissionAction::LeasePush { layer, lease_fence: StackSubmissionRemoteTip::Absent } if layer.branch_name == B)
    );
}

#[test]
fn plan_omits_a_layer_whose_remote_already_holds_the_local_tip() {
    let preview = plan(
        Vec::new(),
        tips(&[
            (A, at(PR_A as u8)),
            (B, StackSubmissionRemoteTip::Absent),
            (C, StackSubmissionRemoteTip::Absent),
        ]),
    );
    assert_eq!(preview.planned_actions.len(), 2);
    assert!(preview.planned_actions.iter().all(|action| matches!(action, StackSubmissionAction::LeasePush { layer, .. } if layer.branch_name != A)));
}

#[test]
fn plan_preserves_observed_tips_for_up_to_date_layers_without_lease_pushes() {
    let observations = no_push();
    let preview = plan(
        vec![StackProviderSyncStep::RetargetChangeRequestBase {
            change_request: key(PR_B),
            branch_name: B.to_string(),
            target_branch: A.to_string(),
        }],
        observations.clone(),
    );
    assert_eq!(preview.layers_bottom_to_top.len(), 3);
    assert_eq!(preview.observed_remote_tips, observations);
    assert_eq!(preview.planned_actions.len(), 1);
    assert!(matches!(preview.planned_actions[0], StackSubmissionAction::RetargetBase { .. }));
    for layer in &preview.layers_bottom_to_top {
        let observed = preview
            .observed_remote_tips
            .iter()
            .find(|observed| observed.branch_name == layer.branch_name)
            .expect("each preview layer retains its observed remote tip");
        assert_eq!(observed.tip, StackSubmissionRemoteTip::AtOid { oid: layer.tip_oid.clone() });
    }
}

#[test]
fn plan_maps_retarget_steps_to_the_layer_binding_and_projected_base() {
    let preview = plan(
        vec![StackProviderSyncStep::RetargetChangeRequestBase {
            change_request: key(PR_B),
            branch_name: B.to_string(),
            target_branch: A.to_string(),
        }],
        no_push(),
    );
    assert_eq!(preview.planned_actions.len(), 1);
    assert!(
        matches!(&preview.planned_actions[0], StackSubmissionAction::RetargetBase { branch_name, binding, projected_base } if branch_name == B && binding.change_request_number == PR_B && projected_base.target_branch == A)
    );
}

#[test]
fn plan_maps_native_stack_steps_in_sync_plan_order() {
    let steps = vec![
        StackProviderSyncStep::UnstackPullRequest {
            pull_request: key(PR_A),
            stack_number: STACK_NUMBER,
        },
        StackProviderSyncStep::AddToNativeStack {
            pull_request: key(PR_B),
            stack_number: STACK_NUMBER,
        },
        StackProviderSyncStep::CreateNativeStack {
            repository: repository(),
            pull_requests_bottom_to_top: vec![PR_A, PR_B, PR_C],
        },
    ];
    let preview = plan(steps, no_push());
    assert_eq!(preview.planned_actions.len(), 3);
    assert!(
        matches!(&preview.planned_actions[0], StackSubmissionAction::UnstackPullRequest { binding, .. } if binding.change_request_number == PR_A)
    );
    assert!(
        matches!(&preview.planned_actions[1], StackSubmissionAction::AddToNativeStack { binding, .. } if binding.change_request_number == PR_B)
    );
    assert!(
        matches!(&preview.planned_actions[2], StackSubmissionAction::CreateNativeStack { bindings, projected_chain } if bindings.len() == 3 && projected_chain.bottom_to_top_branches.len() == 3)
    );
}

#[test]
fn plan_refuses_when_the_sync_plan_carries_a_rejection() {
    let rejection =
        StackRejection::StackSubmissionUnboundChangeRequest { change_request_number: PR_UNBOUND };
    let mut sync = sync(Vec::new());
    sync.rejections.push(rejection.clone());
    let error = plan_stack_submission(
        &validated(REPOSITORY_IDENTITY),
        &projection(),
        &sync,
        REMOTE,
        &all_absent(),
    )
    .unwrap_err();
    assert!(matches!(error, Error::Stack { reason } if reason == rejection));
}

#[test]
fn plan_refuses_a_sync_step_for_an_unbound_change_request() {
    let steps = vec![StackProviderSyncStep::AddToNativeStack {
        pull_request: key(PR_UNBOUND),
        stack_number: STACK_NUMBER,
    }];
    let error = plan_stack_submission(
        &validated(REPOSITORY_IDENTITY),
        &projection(),
        &sync(steps),
        REMOTE,
        &no_push(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::Stack {
            reason: StackRejection::StackSubmissionUnboundChangeRequest {
                change_request_number: PR_UNBOUND
            }
        }
    ));
}

#[test]
fn plan_refuses_an_empty_submission() {
    let error = plan_stack_submission(
        &validated(REPOSITORY_IDENTITY),
        &projection(),
        &sync(Vec::new()),
        REMOTE,
        &no_push(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackSubmissionNothingToSubmit { .. } }
    ));
}

#[test]
fn plan_refuses_unstack_without_a_projected_chain() {
    let mut unprojected = projection();
    unprojected.native_chains.clear();
    let error = plan_stack_submission(
        &validated(REPOSITORY_IDENTITY),
        &unprojected,
        &sync(vec![StackProviderSyncStep::UnstackPullRequest {
            pull_request: key(PR_A),
            stack_number: STACK_NUMBER,
        }]),
        REMOTE,
        &no_push(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } }
    ));
}

#[test]
fn preview_refuses_tampered_trunk_extra_and_reordered_actions() {
    let fixture = BareRemoteFixture::new(ACTION_INTEGRITY_FIXTURE);
    let repo_path = fixture.local.workdir().unwrap().to_str().unwrap();
    let identity =
        git_engine::repository_identity(repo_path).unwrap().to_str().unwrap().to_string();
    let root = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let mut stack = candidate(&identity);
    for node in &mut stack.nodes {
        node.tip_oid = root.to_string();
        fixture
            .local
            .reference(&format!("{HEADS_PREFIX}{}", node.branch_name), root, true, REFLOG_MESSAGE)
            .unwrap();
    }
    let validated = validate_stack(&stack, &AllAncestry).unwrap();
    let preview =
        plan_stack_submission(&validated, &projection(), &sync(Vec::new()), REMOTE, &all_absent())
            .unwrap();
    assert_eq!(preview.planned_actions.len(), stack.nodes.len());
    assert!(
        verify_submission_preview_is_current(
            repo_path,
            &validated,
            &projection(),
            &sync(Vec::new()),
            &preview,
            REMOTE
        )
        .is_ok()
    );
    fixture.local.remote(OTHER_REMOTE, fixture.remote.path().to_str().unwrap()).unwrap();
    let mut wrong_remote = preview.clone();
    wrong_remote.remote_name = OTHER_REMOTE.to_string();
    assert!(matches!(
        verify_submission_preview_is_current(
            repo_path,
            &validated,
            &projection(),
            &sync(Vec::new()),
            &wrong_remote,
            REMOTE
        ),
        Err(Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } })
    ));
    let trunk = StackSubmissionAction::LeasePush {
        layer: shared_types::StackSubmissionLayer {
            branch_name: MAIN.to_string(),
            tip_oid: root.to_string(),
            provider_binding: None,
        },
        lease_fence: StackSubmissionRemoteTip::Absent,
    };
    let mut tampered = preview.clone();
    tampered.planned_actions[0] = trunk.clone();
    assert!(matches!(
        verify_submission_preview_is_current(
            repo_path,
            &validated,
            &projection(),
            &sync(Vec::new()),
            &tampered,
            REMOTE
        ),
        Err(Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } })
    ));
    let mut tampered = preview.clone();
    tampered.planned_actions.push(trunk);
    assert!(matches!(
        verify_submission_preview_is_current(
            repo_path,
            &validated,
            &projection(),
            &sync(Vec::new()),
            &tampered,
            REMOTE
        ),
        Err(Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } })
    ));
    let mut tampered = preview.clone();
    tampered.planned_actions.swap(0, 1);
    assert!(matches!(
        verify_submission_preview_is_current(
            repo_path,
            &validated,
            &projection(),
            &sync(Vec::new()),
            &tampered,
            REMOTE
        ),
        Err(Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } })
    ));
    let tampered = plan_stack_submission(
        &validated,
        &projection(),
        &sync(vec![StackProviderSyncStep::RetargetChangeRequestBase {
            change_request: key(PR_B),
            branch_name: B.to_string(),
            target_branch: A.to_string(),
        }]),
        REMOTE,
        &all_absent(),
    )
    .unwrap();
    assert!(matches!(
        verify_submission_preview_is_current(
            repo_path,
            &validated,
            &projection(),
            &sync(Vec::new()),
            &tampered,
            REMOTE
        ),
        Err(Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } })
    ));
}

#[test]
fn preview_is_stale_when_a_local_layer_tip_moved() {
    let fixture = BareRemoteFixture::new(STALE_FIXTURE);
    let repo_path = fixture.local.workdir().unwrap().to_str().unwrap();
    let identity =
        git_engine::repository_identity(repo_path).unwrap().to_string_lossy().to_string();
    let root = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let mut stack = candidate(&identity);
    for node in &mut stack.nodes {
        node.tip_oid = root.to_string();
        fixture
            .local
            .reference(&format!("{HEADS_PREFIX}{}", node.branch_name), root, true, REFLOG_MESSAGE)
            .unwrap();
    }
    let validated = validate_stack(&stack, &AllAncestry).unwrap();
    let preview =
        plan_stack_submission(&validated, &projection(), &sync(Vec::new()), REMOTE, &all_absent())
            .unwrap();
    assert!(
        verify_submission_preview_is_current(
            repo_path,
            &validated,
            &projection(),
            &sync(Vec::new()),
            &preview,
            REMOTE
        )
        .is_ok()
    );
    let tree = fixture.local.find_commit(root).unwrap().tree().unwrap();
    let signature = common::test_signature();
    let moved = fixture
        .local
        .commit(
            None,
            &signature,
            &signature,
            MOVED_MESSAGE,
            &tree,
            &[&fixture.local.find_commit(root).unwrap()],
        )
        .unwrap();
    assert_ne!(Oid::from_str(&stack.nodes[0].tip_oid).unwrap(), moved);
    fixture.local.reference(&format!("{HEADS_PREFIX}{A}"), moved, true, REFLOG_MESSAGE).unwrap();
    let error = verify_submission_preview_is_current(
        repo_path,
        &validated,
        &projection(),
        &sync(Vec::new()),
        &preview,
        REMOTE,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } }
    ));
}

#[test]
fn subtree_submission_preserves_parent_context_and_limits_layers_and_actions() {
    let stack = validated(REPOSITORY_IDENTITY);
    let preview = plan_stack_subtree_submission(
        &stack,
        &projection(),
        &sync(vec![StackProviderSyncStep::RetargetChangeRequestBase {
            change_request: key(PR_B),
            branch_name: B.to_string(),
            target_branch: A.to_string(),
        }]),
        REMOTE,
        &all_absent(),
        Some(B),
    )
    .unwrap();
    assert_eq!(stack.ordered_nodes().len(), 3);
    assert_eq!(preview.root_branch.as_deref(), Some(B));
    assert_eq!(
        preview
            .layers_bottom_to_top
            .iter()
            .map(|layer| layer.branch_name.as_str())
            .collect::<Vec<_>>(),
        vec![B, C]
    );
    assert_eq!(preview.planned_actions.len(), 3);
    assert_eq!(preview.provider_sync_steps.len(), 1);
    assert_eq!(preview.provider_projection, projection());
    assert!(
        matches!(&preview.planned_actions[0], StackSubmissionAction::LeasePush { layer, .. } if layer.branch_name == B)
    );
    assert!(
        matches!(&preview.planned_actions[1], StackSubmissionAction::LeasePush { layer, .. } if layer.branch_name == C)
    );
}

#[test]
fn subtree_submission_creates_only_selected_native_members_on_existing_parent_pr() {
    let preview = plan_stack_subtree_submission(
        &validated(REPOSITORY_IDENTITY),
        &projection(),
        &sync(vec![StackProviderSyncStep::CreateNativeStack {
            repository: repository(),
            pull_requests_bottom_to_top: vec![PR_A, PR_B, PR_C],
        }]),
        REMOTE,
        &all_absent(),
        Some(B),
    )
    .unwrap();
    assert_eq!(preview.layers_bottom_to_top.len(), 2);
    assert_eq!(preview.planned_actions.len(), 3);
    assert_eq!(
        preview.provider_sync_steps,
        vec![StackProviderSyncStep::CreateNativeStack {
            repository: repository(),
            pull_requests_bottom_to_top: vec![PR_B, PR_C],
        }]
    );
    assert!(
        matches!(&preview.planned_actions[2], StackSubmissionAction::CreateNativeStack { projected_chain, bindings }
        if projected_chain.bottom_to_top_branches == [B, C] && bindings.iter().map(|binding| binding.change_request_number).collect::<Vec<_>>() == [PR_B, PR_C])
    );
    assert_eq!(preview.provider_projection, projection());
}

#[test]
fn subtree_submission_reuses_an_existing_native_stack_without_adding_the_ancestor() {
    let step = StackProviderSyncStep::AddToNativeStack {
        pull_request: key(PR_B),
        stack_number: STACK_NUMBER,
    };
    let preview = plan_stack_subtree_submission(
        &validated(REPOSITORY_IDENTITY),
        &projection(),
        &sync(vec![step.clone()]),
        REMOTE,
        &no_push(),
        Some(B),
    )
    .unwrap();
    assert_eq!(preview.planned_actions.len(), 1);
    assert_eq!(preview.provider_sync_steps, vec![step]);
}

#[test]
fn subtree_submission_requires_a_published_base_when_ancestor_pr_is_closed() {
    let mut stack = candidate(REPOSITORY_IDENTITY);
    stack.nodes[0].provider_binding.as_mut().unwrap().state = ProviderRequestState::Closed;
    let stack = validate_stack(&stack, &AllAncestry).unwrap();
    let steps = vec![StackProviderSyncStep::CreateNativeStack {
        repository: repository(),
        pull_requests_bottom_to_top: vec![PR_A, PR_B, PR_C],
    }];
    let error = plan_stack_subtree_submission(
        &stack,
        &projection(),
        &sync(steps.clone()),
        REMOTE,
        &all_absent(),
        Some(B),
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::Stack { reason: StackRejection::StackSubmissionBaseUnavailable { branch_name } } if branch_name == A)
    );
    let preview = plan_stack_subtree_submission(
        &stack,
        &projection(),
        &sync(steps),
        REMOTE,
        &no_push(),
        Some(B),
    )
    .unwrap();
    assert_eq!(preview.planned_actions.len(), 1);
    assert!(
        matches!(&preview.planned_actions[0], StackSubmissionAction::CreateNativeStack { bindings, .. } if bindings.len() == 2)
    );
}

#[test]
fn subtree_submission_rejects_unknown_root() {
    assert!(matches!(
        plan_stack_subtree_submission(
            &validated(REPOSITORY_IDENTITY),
            &projection(),
            &sync(Vec::new()),
            REMOTE,
            &all_absent(),
            Some(MAIN),
        ),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn subtree_submission_excludes_a_fork_sibling() {
    let mut stack = candidate(REPOSITORY_IDENTITY);
    assert_eq!(stack.edges.len(), 3);
    stack.edges[2].parent_branch = A.to_string();
    let validated = validate_stack(&stack, &AllAncestry).unwrap();
    let preview = plan_stack_subtree_submission(
        &validated,
        &projection(),
        &sync(Vec::new()),
        REMOTE,
        &all_absent(),
        Some(B),
    )
    .unwrap();
    assert_eq!(preview.layers_bottom_to_top.len(), 1);
    assert_eq!(preview.layers_bottom_to_top[0].branch_name, B);
    assert_eq!(preview.planned_actions.len(), 1);
    assert!(
        matches!(&preview.planned_actions[0], StackSubmissionAction::LeasePush { layer, .. } if layer.branch_name == B)
    );
}

fn rejected_sibling_override_stack(identity: &str) -> Stack {
    let mut stack = candidate(identity);
    stack.edges[2].parent_branch = A.to_string();
    let mut child = node("stack/d", PR_UNBOUND);
    child.provider_binding = None;
    stack.edges.push(StackEdge {
        child_branch: child.branch_name.clone(),
        parent_branch: C.to_string(),
        fork_oid: oid(PR_C as u8),
        primary: true,
    });
    stack.native_chain_overrides.push(shared_types::StackNativeChainOverride {
        fork_branch: C.to_string(),
        native_child_branch: child.branch_name.clone(),
    });
    stack.nodes.push(child);
    stack
}

fn rejected_override_plan(
    stack: &ValidatedStack,
) -> (StackProviderProjection, StackProviderSyncPlan) {
    let projection = project_for_providers(stack);
    assert_eq!(projection.rejected_overrides.len(), 1);
    let sync = diff_against_observed(
        stack,
        &projection,
        &ObservedProviderState {
            change_requests: projection
                .change_request_bases
                .iter()
                .map(|base| {
                    let node = stack
                        .ordered_nodes()
                        .iter()
                        .find(|node| node.branch_name == base.branch_name)
                        .unwrap();
                    let binding = node.provider_binding.as_ref().unwrap();
                    git_engine::ObservedChangeRequest {
                        key: key(binding.change_request_number),
                        target_branch: base.target_branch.clone(),
                        from_fork: false,
                    }
                })
                .collect(),
            native_stack_repositories: vec![git_engine::ObservedNativeStackRepository {
                repository: repository(),
                support: git_engine::ObservedNativeStackSupport::Unavailable,
            }],
        },
    )
    .unwrap();
    assert_eq!(sync.rejections.len(), 1);
    (projection, sync)
}

#[test]
fn subtree_preview_ignores_invalid_sibling_override_but_rejects_inside_and_whole_stack() {
    let stack = validate_stack(&rejected_sibling_override_stack(REPOSITORY_IDENTITY), &AllAncestry)
        .unwrap();
    let (projection, sync) = rejected_override_plan(&stack);
    let observations: Vec<_> = stack
        .ordered_nodes()
        .iter()
        .map(|node| StackSubmissionObservedTip {
            branch_name: node.branch_name.clone(),
            tip: StackSubmissionRemoteTip::Absent,
        })
        .collect();
    let preview =
        plan_stack_subtree_submission(&stack, &projection, &sync, REMOTE, &observations, Some(B))
            .unwrap();
    assert_eq!(preview.layers_bottom_to_top.len(), 1);
    assert_eq!(preview.layers_bottom_to_top[0].branch_name, B);
    assert_eq!(preview.planned_actions.len(), 1);
    assert!(
        matches!(&preview.planned_actions[0], StackSubmissionAction::LeasePush { layer, .. } if layer.branch_name == B)
    );
    assert!(preview.provider_sync_steps.is_empty());
    for scope in [Some(C), None] {
        assert!(matches!(
            plan_stack_subtree_submission(&stack, &projection, &sync, REMOTE, &observations, scope),
            Err(Error::Stack { reason: StackRejection::NativeChainOverrideIneligible { fork_branch, .. } }) if fork_branch == C
        ));
    }
}

#[test]
fn subtree_confirmation_ignores_invalid_sibling_override_but_rejects_inside_and_whole_stack() {
    let fixture = BareRemoteFixture::new("submission-subtree-override");
    let repo_path = fixture.local.workdir().unwrap().to_str().unwrap();
    let identity =
        git_engine::repository_identity(repo_path).unwrap().to_str().unwrap().to_string();
    let root = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let mut candidate = rejected_sibling_override_stack(&identity);
    for node in &mut candidate.nodes {
        node.tip_oid = root.to_string();
        if let Some(binding) = &mut node.provider_binding {
            binding.last_seen_head_oid = root.to_string();
        }
        fixture
            .local
            .reference(&format!("{HEADS_PREFIX}{}", node.branch_name), root, true, REFLOG_MESSAGE)
            .unwrap();
    }
    let stack = validate_stack(&candidate, &AllAncestry).unwrap();
    let (projection, current_sync) = rejected_override_plan(&stack);
    let observations: Vec<_> = stack
        .ordered_nodes()
        .iter()
        .map(|node| StackSubmissionObservedTip {
            branch_name: node.branch_name.clone(),
            tip: StackSubmissionRemoteTip::Absent,
        })
        .collect();
    let mut unchecked_sync = current_sync.clone();
    unchecked_sync.rejections.clear();
    for scope in [Some(B), Some(C), None] {
        let preview = plan_stack_subtree_submission(
            &stack,
            &projection,
            &unchecked_sync,
            REMOTE,
            &observations,
            scope,
        )
        .unwrap();
        let result = verify_submission_preview_is_current(
            repo_path,
            &stack,
            &projection,
            &current_sync,
            &preview,
            REMOTE,
        );
        if scope == Some(B) {
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(preview.planned_actions.len(), 1);
            assert!(
                matches!(&preview.planned_actions[0], StackSubmissionAction::LeasePush { layer, .. } if layer.branch_name == B)
            );
        } else {
            assert!(matches!(
                result,
                Err(Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } })
            ));
        }
    }
}
