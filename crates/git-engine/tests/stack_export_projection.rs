use std::collections::BTreeMap;

use git_engine::{
    ChangeRequestKey, CommitAncestry, NativeStackFallbackReason, ObservedChangeRequest,
    ObservedNativeStack, ObservedNativeStackMember, ObservedNativeStackRepository,
    ObservedNativeStackSupport, ObservedProviderState, ProviderRepositoryKey,
    STACK_EXPORT_MAX_OBSERVED_ITEMS, StackProviderSyncPlan, StackProviderSyncStep,
    diff_against_observed, project_for_providers, validate_stack,
};
use shared_errors::{Error, StackRejection};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNativeChainOverride, StackNode,
    StackOverrideRejectionReason, StackProjectedChain, StackProvenance, StackProviderBinding,
    StackProviderProjection, StackUnprojectedReason,
};

const STACK_ID: &str = "stack-export-projection";
const REPOSITORY_IDENTITY: &str = "directory:1:1";
const TRUNK: &str = "main";
const BRANCH_A: &str = "stack/a";
const BRANCH_B: &str = "stack/b";
const BRANCH_C: &str = "stack/c";
const BRANCH_D: &str = "stack/d";
const BRANCH_E: &str = "stack/e";
const BRANCH_F: &str = "stack/f";
const BRANCH_B2: &str = "stack/b2";
const BRANCH_B3: &str = "stack/b3";

const ACCOUNT_ID: &str = "account-1";
const REPO_ONE: &str = "remote-1";
const REPO_TWO: &str = "remote-2";

const TRUNK_SEED: u8 = 0;
const A_SEED: u8 = 1;
const B_SEED: u8 = 2;
const C_SEED: u8 = 3;
const D_SEED: u8 = 4;
const E_SEED: u8 = 5;
const F_SEED: u8 = 6;
const B2_SEED: u8 = 7;
const B3_SEED: u8 = 8;

const PR_A: u64 = 1;
const PR_B: u64 = 2;
const PR_C: u64 = 3;
const PR_D: u64 = 4;
const PR_FAN_B: u64 = 5;
const PR_FAN_B2: u64 = 6;
const PR_FAN_B3: u64 = 7;
const PR_FOREIGN_LOW: u64 = 90;
const PR_FOREIGN_HIGH: u64 = 91;
const OBSERVED_STACK_NUMBER: u64 = 42;
const SECOND_OBSERVED_STACK_NUMBER: u64 = 43;
const FOREIGN_STACK_NUMBER: u64 = 77;
const CREATED_STACK_NUMBER_START: u64 = 1000;
const CONVERGENCE_CYCLES: usize = 5;

struct AllAncestry;

impl CommitAncestry for AllAncestry {
    fn is_ancestor(&self, _candidate_oid: &str, _descendant_oid: &str) -> Result<bool, Error> {
        Ok(true)
    }
}

fn oid(seed: u8) -> String {
    format!("{:040x}", u128::from(seed) + 1)
}

fn node(branch_name: &str, tip_seed: u8) -> StackNode {
    StackNode {
        branch_name: branch_name.to_string(),
        tip_oid: oid(tip_seed),
        provider_binding: None,
    }
}

fn bound_node(
    branch_name: &str,
    tip_seed: u8,
    provider: ProviderKind,
    remote_repository_id: &str,
    change_request_number: u64,
    state: ProviderRequestState,
) -> StackNode {
    StackNode {
        branch_name: branch_name.to_string(),
        tip_oid: oid(tip_seed),
        provider_binding: Some(StackProviderBinding {
            provider,
            account_id: ACCOUNT_ID.to_string(),
            remote_repository_id: remote_repository_id.to_string(),
            source_repository_id: None,
            change_request_number,
            last_seen_head_oid: oid(tip_seed),
            target_branch: TRUNK.to_string(),
            state,
        }),
    }
}

fn open_github(
    branch_name: &str,
    tip_seed: u8,
    remote_repository_id: &str,
    number: u64,
) -> StackNode {
    bound_node(
        branch_name,
        tip_seed,
        ProviderKind::GitHub,
        remote_repository_id,
        number,
        ProviderRequestState::Open,
    )
}

fn edge(child: &str, parent: &str, fork_seed: u8, primary: bool) -> StackEdge {
    StackEdge {
        child_branch: child.to_string(),
        parent_branch: parent.to_string(),
        fork_oid: oid(fork_seed),
        primary,
    }
}

fn stack(nodes: Vec<StackNode>, edges: Vec<StackEdge>) -> Stack {
    Stack {
        id: StackId::new(STACK_ID.to_string()),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: TRUNK.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes,
        edges,
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}

fn with_override(mut candidate: Stack, fork_branch: &str, native_child_branch: &str) -> Stack {
    candidate.native_chain_overrides.push(StackNativeChainOverride {
        fork_branch: fork_branch.to_string(),
        native_child_branch: native_child_branch.to_string(),
    });
    candidate
}

fn project(candidate: &Stack) -> StackProviderProjection {
    let validated = validate_stack(candidate, &AllAncestry).expect("stack must validate");
    project_for_providers(&validated)
}

fn diff(
    candidate: &Stack,
    observed: &ObservedProviderState,
) -> (StackProviderProjection, Result<StackProviderSyncPlan, Error>) {
    let validated = validate_stack(candidate, &AllAncestry).expect("stack must validate");
    let projection = project_for_providers(&validated);
    let plan = diff_against_observed(&validated, &projection, observed);
    (projection, plan)
}

fn chain(branches: &[&str]) -> StackProjectedChain {
    StackProjectedChain {
        bottom_to_top_branches: branches.iter().map(|branch| branch.to_string()).collect(),
    }
}

fn chain_containing<'a>(
    chains: &'a [StackProjectedChain],
    branch_name: &str,
) -> &'a StackProjectedChain {
    chains
        .iter()
        .find(|entry| entry.bottom_to_top_branches.iter().any(|branch| branch == branch_name))
        .expect("branch must appear in a chain")
}

fn repository(remote_repository_id: &str) -> ProviderRepositoryKey {
    ProviderRepositoryKey {
        provider: ProviderKind::GitHub,
        remote_repository_id: remote_repository_id.to_string(),
    }
}

fn pull_request(remote_repository_id: &str, number: u64) -> ChangeRequestKey {
    ChangeRequestKey { repository: repository(remote_repository_id), number }
}

fn observed_targets(candidate: &Stack, targets: &[(&str, &str)]) -> Vec<ObservedChangeRequest> {
    candidate
        .nodes
        .iter()
        .filter_map(|entry| {
            entry.provider_binding.as_ref().map(|binding| ObservedChangeRequest {
                key: ChangeRequestKey {
                    repository: ProviderRepositoryKey {
                        provider: binding.provider,
                        remote_repository_id: binding.remote_repository_id.clone(),
                    },
                    number: binding.change_request_number,
                },
                target_branch: targets
                    .iter()
                    .find(|(branch, _)| *branch == entry.branch_name)
                    .map(|(_, target)| target.to_string())
                    .expect("fixture must name every observed target"),
                from_fork: false,
            })
        })
        .collect()
}

fn open_stack(number: u64, members: &[u64]) -> ObservedNativeStack {
    ObservedNativeStack {
        number,
        members_bottom_to_top: members
            .iter()
            .map(|&member| ObservedNativeStackMember {
                number: member,
                state: ProviderRequestState::Open,
            })
            .collect(),
    }
}

fn available(
    remote_repository_id: &str,
    stacks: Vec<ObservedNativeStack>,
) -> ObservedNativeStackRepository {
    ObservedNativeStackRepository {
        repository: repository(remote_repository_id),
        support: ObservedNativeStackSupport::Available { stacks },
    }
}

fn stacks_of<'a>(
    observed: &'a mut ObservedProviderState,
    key: &ProviderRepositoryKey,
) -> &'a mut Vec<ObservedNativeStack> {
    let entry = observed
        .native_stack_repositories
        .iter_mut()
        .find(|entry| entry.repository == *key)
        .expect("repository must be observed");
    match &mut entry.support {
        ObservedNativeStackSupport::Available { stacks } => stacks,
        ObservedNativeStackSupport::Unavailable => {
            panic!("steps must never target an unavailable repository")
        }
    }
}

fn apply_steps(
    observed: &mut ObservedProviderState,
    steps: &[StackProviderSyncStep],
    next_stack_number: &mut u64,
) {
    for step in steps {
        match step {
            StackProviderSyncStep::UnstackPullRequest { pull_request, stack_number } => {
                let stacks = stacks_of(observed, &pull_request.repository);
                let target = stacks
                    .iter_mut()
                    .find(|entry| entry.number == *stack_number)
                    .expect("unstack must name an observed stack");
                let before = target.members_bottom_to_top.len();
                target.members_bottom_to_top.retain(|member| member.number != pull_request.number);
                assert_eq!(
                    target.members_bottom_to_top.len() + 1,
                    before,
                    "unstack must remove exactly one member"
                );
                stacks.retain(|entry| !entry.members_bottom_to_top.is_empty());
            }
            StackProviderSyncStep::RetargetChangeRequestBase {
                change_request,
                target_branch,
                ..
            } => {
                observed
                    .change_requests
                    .iter_mut()
                    .find(|entry| entry.key == *change_request)
                    .expect("retarget must name an observed change request")
                    .target_branch = target_branch.clone();
            }
            StackProviderSyncStep::AddToNativeStack { pull_request, stack_number } => {
                let stacks = stacks_of(observed, &pull_request.repository);
                let already_stacked = stacks
                    .iter()
                    .flat_map(|entry| &entry.members_bottom_to_top)
                    .any(|member| member.number == pull_request.number);
                assert!(!already_stacked, "a pull request must be unstacked before it is added");
                stacks
                    .iter_mut()
                    .find(|entry| entry.number == *stack_number)
                    .expect("add must name an observed stack")
                    .members_bottom_to_top
                    .push(ObservedNativeStackMember {
                        number: pull_request.number,
                        state: ProviderRequestState::Open,
                    });
            }
            StackProviderSyncStep::CreateNativeStack {
                repository: key,
                pull_requests_bottom_to_top,
            } => {
                stacks_of(observed, key)
                    .push(open_stack(*next_stack_number, pull_requests_bottom_to_top));
                *next_stack_number += 1;
            }
        }
    }
}

fn converge(candidate: &Stack, mut observed: ObservedProviderState) -> ObservedProviderState {
    let validated = validate_stack(candidate, &AllAncestry).expect("stack must validate");
    let first_projection = project_for_providers(&validated);
    let mut next_stack_number = CREATED_STACK_NUMBER_START;
    let mut cycles_run = 0;
    for cycle in 1..=CONVERGENCE_CYCLES {
        let projection = project_for_providers(&validated);
        assert_eq!(projection, first_projection, "cycle {cycle} projection must be stable");
        let plan =
            diff_against_observed(&validated, &projection, &observed).expect("diff must succeed");
        assert_eq!(plan.native_fallbacks, Vec::new(), "cycle {cycle} must not fall back");
        if cycle == 1 {
            assert!(!plan.steps.is_empty(), "the first cycle must have work to converge");
        } else {
            assert_eq!(plan.steps, Vec::new(), "cycle {cycle} must be a fixed point");
        }
        apply_steps(&mut observed, &plan.steps, &mut next_stack_number);
        cycles_run += 1;
    }
    assert_eq!(cycles_run, CONVERGENCE_CYCLES);
    observed
}

fn native_members(
    observed: &ObservedProviderState,
    remote_repository_id: &str,
) -> Vec<(u64, Vec<u64>)> {
    observed
        .native_stack_repositories
        .iter()
        .filter(|entry| entry.repository == repository(remote_repository_id))
        .flat_map(|entry| match &entry.support {
            ObservedNativeStackSupport::Available { stacks } => stacks.clone(),
            ObservedNativeStackSupport::Unavailable => Vec::new(),
        })
        .map(|entry| {
            (entry.number, entry.members_bottom_to_top.iter().map(|member| member.number).collect())
        })
        .collect()
}

fn linear_stack() -> Stack {
    stack(
        vec![
            open_github(BRANCH_A, A_SEED, REPO_ONE, PR_A),
            open_github(BRANCH_B, B_SEED, REPO_ONE, PR_B),
        ],
        vec![edge(BRANCH_A, TRUNK, TRUNK_SEED, true), edge(BRANCH_B, BRANCH_A, A_SEED, true)],
    )
}

fn fork_stack() -> Stack {
    stack(
        vec![
            open_github(BRANCH_A, A_SEED, REPO_ONE, PR_A),
            open_github(BRANCH_B, B_SEED, REPO_ONE, PR_FAN_B),
            open_github(BRANCH_C, C_SEED, REPO_ONE, PR_C),
        ],
        vec![
            edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_B, BRANCH_A, A_SEED, true),
            edge(BRANCH_C, BRANCH_A, A_SEED, true),
        ],
    )
}

fn diamond_stack() -> Stack {
    stack(
        vec![
            open_github(BRANCH_A, A_SEED, REPO_ONE, PR_A),
            open_github(BRANCH_B, B_SEED, REPO_ONE, PR_B),
            open_github(BRANCH_C, C_SEED, REPO_ONE, PR_C),
            open_github(BRANCH_D, D_SEED, REPO_ONE, PR_D),
        ],
        vec![
            edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_B, BRANCH_A, A_SEED, true),
            edge(BRANCH_C, BRANCH_A, A_SEED, true),
            edge(BRANCH_D, BRANCH_B, B_SEED, true),
            edge(BRANCH_D, BRANCH_C, C_SEED, false),
        ],
    )
}

fn fan_out_stack() -> Stack {
    stack(
        vec![
            open_github(BRANCH_A, A_SEED, REPO_ONE, PR_A),
            open_github(BRANCH_B, B_SEED, REPO_ONE, PR_FAN_B),
            open_github(BRANCH_C, C_SEED, REPO_ONE, PR_C),
            open_github(BRANCH_B2, B2_SEED, REPO_ONE, PR_FAN_B2),
            open_github(BRANCH_B3, B3_SEED, REPO_ONE, PR_FAN_B3),
        ],
        vec![
            edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_B, BRANCH_A, A_SEED, true),
            edge(BRANCH_C, BRANCH_A, A_SEED, true),
            edge(BRANCH_B2, BRANCH_B, B_SEED, true),
            edge(BRANCH_B3, BRANCH_B2, B2_SEED, true),
        ],
    )
}

fn two_repository_stack() -> Stack {
    stack(
        vec![
            open_github(BRANCH_A, A_SEED, REPO_ONE, PR_A),
            open_github(BRANCH_B, B_SEED, REPO_ONE, PR_B),
            open_github(BRANCH_E, E_SEED, REPO_TWO, PR_A),
            open_github(BRANCH_F, F_SEED, REPO_TWO, PR_B),
        ],
        vec![
            edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_B, BRANCH_A, A_SEED, true),
            edge(BRANCH_E, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_F, BRANCH_E, E_SEED, true),
        ],
    )
}

fn linear_observed_targets(candidate: &Stack) -> Vec<ObservedChangeRequest> {
    observed_targets(candidate, &[(BRANCH_A, TRUNK), (BRANCH_B, BRANCH_A)])
}

#[test]
fn linear_chain_projects_single_native_chain() {
    let candidate = linear_stack();
    assert_eq!(candidate.edges.len(), 2, "fixture must declare both edges");
    let projection = project(&candidate);

    assert_eq!(projection.native_chains, vec![chain(&[BRANCH_A, BRANCH_B])]);
    assert_eq!(projection.base_chains, Vec::new());
    assert_eq!(projection.change_request_bases.len(), 2);
    assert_eq!(projection.unprojected_edges, Vec::new());
    assert_eq!(projection.rejected_overrides, Vec::new());
}

#[test]
fn fork_uses_lowest_open_pr_number_by_default() {
    let candidate = fork_stack();
    assert_eq!(candidate.edges.len(), 3);
    assert_eq!(candidate.edges[1].child_branch, BRANCH_B);
    const { assert!(PR_FAN_B > PR_C) };
    let projection = project(&candidate);

    assert_eq!(
        projection.native_child_by_branch,
        BTreeMap::from([(BRANCH_A.to_string(), BRANCH_C.to_string())])
    );
    assert_eq!(projection.native_chains, vec![chain(&[BRANCH_A, BRANCH_C])]);
    assert_eq!(projection.base_chains, vec![chain(&[BRANCH_B])]);
    assert_eq!(projection.unprojected_edges.len(), 1);
    assert_eq!(projection.unprojected_edges[0].child_branch, BRANCH_B);
    assert_eq!(projection.unprojected_edges[0].reason, StackUnprojectedReason::FanOutSibling);
}

#[test]
fn singleton_native_candidate_has_no_continuation() {
    let candidate = stack(
        vec![open_github(BRANCH_A, A_SEED, REPO_ONE, PR_A)],
        vec![edge(BRANCH_A, TRUNK, TRUNK_SEED, true)],
    );
    assert_eq!(candidate.nodes.len(), 1);
    let projection = project(&candidate);
    assert!(projection.native_chains.is_empty());
    assert!(projection.native_child_by_branch.is_empty());
}

#[test]
fn fork_override_wins_over_lowest_pr_number() {
    let projection = project(&with_override(fork_stack(), BRANCH_A, BRANCH_B));
    assert_eq!(
        projection.native_child_by_branch,
        BTreeMap::from([(BRANCH_A.to_string(), BRANCH_B.to_string())])
    );

    assert_eq!(projection.native_chains, vec![chain(&[BRANCH_A, BRANCH_B])]);
    assert_eq!(projection.base_chains, vec![chain(&[BRANCH_C])]);
    assert_eq!(projection.rejected_overrides, Vec::new());
}

#[test]
fn stale_override_on_a_closed_child_is_rejected_in_projection_and_plan() {
    let mut candidate = with_override(fork_stack(), BRANCH_A, BRANCH_C);
    candidate
        .nodes
        .iter_mut()
        .find(|entry| entry.branch_name == BRANCH_C)
        .and_then(|entry| entry.provider_binding.as_mut())
        .expect("fixture must bind the overridden child")
        .state = ProviderRequestState::Closed;
    let observed = ObservedProviderState {
        change_requests: observed_targets(
            &candidate,
            &[(BRANCH_A, TRUNK), (BRANCH_B, BRANCH_A), (BRANCH_C, BRANCH_A)],
        ),
        native_stack_repositories: vec![available(REPO_ONE, Vec::new())],
    };

    let (projection, plan) = diff(&candidate, &observed);
    let plan = plan.expect("a stale override must not fail the diff");

    assert_eq!(projection.native_chains, vec![chain(&[BRANCH_A, BRANCH_B])]);
    assert_eq!(projection.rejected_overrides.len(), 1);
    assert_eq!(
        projection.rejected_overrides[0].reason,
        StackOverrideRejectionReason::ChangeRequestNotOpen
    );
    assert_eq!(
        plan.rejections,
        vec![StackRejection::NativeChainOverrideIneligible {
            fork_branch: BRANCH_A.to_string(),
            native_child_branch: BRANCH_C.to_string(),
        }]
    );
}

#[test]
fn override_on_a_gitlab_child_is_rejected_as_provider_without_native_stacks() {
    let candidate = with_override(
        stack(
            vec![
                open_github(BRANCH_A, A_SEED, REPO_ONE, PR_A),
                open_github(BRANCH_B, B_SEED, REPO_ONE, PR_B),
                bound_node(
                    BRANCH_C,
                    C_SEED,
                    ProviderKind::GitLab,
                    REPO_ONE,
                    PR_C,
                    ProviderRequestState::Open,
                ),
            ],
            vec![
                edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
                edge(BRANCH_B, BRANCH_A, A_SEED, true),
                edge(BRANCH_C, BRANCH_A, A_SEED, true),
            ],
        ),
        BRANCH_A,
        BRANCH_C,
    );
    let projection = project(&candidate);

    assert_eq!(projection.native_chains, vec![chain(&[BRANCH_A, BRANCH_B])]);
    assert_eq!(projection.rejected_overrides.len(), 1);
    assert_eq!(
        projection.rejected_overrides[0].reason,
        StackOverrideRejectionReason::ProviderWithoutNativeStacks
    );
}

#[test]
fn losing_fork_descendants_are_base_chained_not_native() {
    let projection = project(&fan_out_stack());

    assert_eq!(projection.native_chains, vec![chain(&[BRANCH_A, BRANCH_C])]);
    assert_eq!(projection.base_chains, vec![chain(&[BRANCH_B, BRANCH_B2, BRANCH_B3])]);
    let native_names: Vec<&str> = projection
        .native_chains
        .iter()
        .flat_map(|entry| entry.bottom_to_top_branches.iter().map(String::as_str))
        .collect();
    assert_eq!(native_names.len(), 2);
    assert!(!native_names.contains(&BRANCH_B2), "a losing sibling's child must not be native");
    assert!(!native_names.contains(&BRANCH_B3), "a losing sibling's grandchild must not be native");
}

#[test]
fn cross_repository_child_gets_no_base_and_is_not_a_sibling_loss() {
    let candidate = stack(
        vec![
            open_github(BRANCH_A, A_SEED, REPO_ONE, PR_A),
            open_github(BRANCH_E, E_SEED, REPO_ONE, PR_B),
            open_github(BRANCH_F, F_SEED, REPO_TWO, PR_C),
        ],
        vec![
            edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_E, BRANCH_A, A_SEED, true),
            edge(BRANCH_F, BRANCH_A, A_SEED, true),
        ],
    );
    let projection = project(&candidate);

    assert_eq!(
        chain_containing(&projection.native_chains, BRANCH_E),
        &chain(&[BRANCH_A, BRANCH_E])
    );
    assert_eq!(projection.unprojected_edges.len(), 1);
    assert_eq!(projection.unprojected_edges[0].child_branch, BRANCH_F);
    assert_eq!(projection.unprojected_edges[0].reason, StackUnprojectedReason::CrossRepository);
    assert_eq!(projection.change_request_bases.len(), 2);
    assert!(projection.change_request_bases.iter().all(|base| base.branch_name != BRANCH_F));
}

#[test]
fn known_fork_origin_projects_cross_repository_base_without_native_stack() {
    let mut parent = open_github(BRANCH_A, A_SEED, REPO_ONE, PR_A);
    parent.provider_binding.as_mut().expect("parent binding").source_repository_id =
        Some(REPO_TWO.to_string());
    let candidate = stack(
        vec![parent, open_github(BRANCH_F, F_SEED, REPO_TWO, PR_C)],
        vec![edge(BRANCH_A, TRUNK, TRUNK_SEED, true), edge(BRANCH_F, BRANCH_A, A_SEED, true)],
    );
    let projection = project(&candidate);

    assert_eq!(candidate.nodes.len(), 2);
    assert_eq!(projection.change_request_bases.len(), 2);
    assert!(
        projection
            .change_request_bases
            .iter()
            .any(|base| { base.branch_name == BRANCH_F && base.target_branch == BRANCH_A })
    );
    assert!(projection.unprojected_edges.is_empty());
    assert!(projection.native_chains.is_empty());
    assert_eq!(projection.base_chains, vec![chain(&[BRANCH_A, BRANCH_F])]);

    let observed = ObservedProviderState {
        change_requests: observed_targets(&candidate, &[(BRANCH_A, TRUNK), (BRANCH_F, TRUNK)]),
        native_stack_repositories: Vec::new(),
    };
    let (_, plan) = diff(&candidate, &observed);
    let plan = plan.expect("known fork origin must project a retarget");
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(
        plan.steps[0],
        StackProviderSyncStep::RetargetChangeRequestBase {
            change_request: pull_request(REPO_TWO, PR_C),
            branch_name: BRANCH_F.to_string(),
            target_branch: BRANCH_A.to_string(),
        }
    );
}

#[test]
fn trunk_fan_out_across_repositories_projects_one_native_chain_per_repository() {
    let projection = project(&two_repository_stack());

    assert_eq!(
        projection.native_chains,
        vec![chain(&[BRANCH_A, BRANCH_B]), chain(&[BRANCH_E, BRANCH_F])]
    );
    assert_eq!(projection.unprojected_edges, Vec::new());
}

#[test]
fn join_secondary_parent_is_reported_unprojected() {
    let candidate = stack(
        vec![
            open_github(BRANCH_A, A_SEED, REPO_ONE, PR_A),
            open_github(BRANCH_B, B_SEED, REPO_ONE, PR_B),
            open_github(BRANCH_C, C_SEED, REPO_ONE, PR_C),
            node(BRANCH_D, D_SEED),
        ],
        vec![
            edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_B, BRANCH_A, A_SEED, true),
            edge(BRANCH_C, BRANCH_A, A_SEED, true),
            edge(BRANCH_D, BRANCH_B, B_SEED, true),
            edge(BRANCH_D, BRANCH_C, C_SEED, false),
        ],
    );
    assert_eq!(candidate.nodes.len(), 4, "fixture must declare the join node");
    let projection = project(&candidate);

    let join_edge = projection
        .unprojected_edges
        .iter()
        .find(|entry| entry.child_branch == BRANCH_D && entry.parent_branch == BRANCH_C)
        .expect("the join's secondary parent must be reported unprojected");
    assert_eq!(join_edge.reason, StackUnprojectedReason::SecondaryParent);
    assert_eq!(projection.native_chains, vec![chain(&[BRANCH_A, BRANCH_B])]);
}

#[test]
fn gitlab_chain_falls_back_to_base_chaining_without_native_capability() {
    let candidate = stack(
        vec![
            bound_node(
                BRANCH_A,
                A_SEED,
                ProviderKind::GitLab,
                REPO_ONE,
                PR_A,
                ProviderRequestState::Open,
            ),
            bound_node(
                BRANCH_B,
                B_SEED,
                ProviderKind::GitLab,
                REPO_ONE,
                PR_B,
                ProviderRequestState::Open,
            ),
        ],
        vec![edge(BRANCH_A, TRUNK, TRUNK_SEED, true), edge(BRANCH_B, BRANCH_A, A_SEED, true)],
    );
    let observed = ObservedProviderState {
        change_requests: observed_targets(&candidate, &[(BRANCH_A, TRUNK), (BRANCH_B, TRUNK)]),
        native_stack_repositories: Vec::new(),
    };

    let (projection, plan) = diff(&candidate, &observed);
    let plan = plan.expect("a provider without native stacks must fall back, not fail");

    assert_eq!(projection.native_chains, Vec::new());
    assert_eq!(projection.base_chains, vec![chain(&[BRANCH_A, BRANCH_B])]);
    assert_eq!(
        plan.steps,
        vec![StackProviderSyncStep::RetargetChangeRequestBase {
            change_request: ChangeRequestKey {
                repository: ProviderRepositoryKey {
                    provider: ProviderKind::GitLab,
                    remote_repository_id: REPO_ONE.to_string(),
                },
                number: PR_B,
            },
            branch_name: BRANCH_B.to_string(),
            target_branch: BRANCH_A.to_string(),
        }]
    );
}

#[test]
fn unavailable_native_stacks_fall_back_to_retargets() {
    let candidate = linear_stack();
    let observed = ObservedProviderState {
        change_requests: observed_targets(&candidate, &[(BRANCH_A, TRUNK), (BRANCH_B, TRUNK)]),
        native_stack_repositories: vec![ObservedNativeStackRepository {
            repository: repository(REPO_ONE),
            support: ObservedNativeStackSupport::Unavailable,
        }],
    };

    let (_, plan) = diff(&candidate, &observed);
    let plan = plan.expect("unavailable native stacks must fall back, not fail");

    assert_eq!(plan.native_fallbacks.len(), 1);
    assert_eq!(plan.native_fallbacks[0].reason, NativeStackFallbackReason::NativeStacksUnavailable);
    assert_eq!(plan.native_fallbacks[0].bottom_to_top_branches, vec![BRANCH_A, BRANCH_B]);
    assert_eq!(
        plan.steps,
        vec![StackProviderSyncStep::RetargetChangeRequestBase {
            change_request: pull_request(REPO_ONE, PR_B),
            branch_name: BRANCH_B.to_string(),
            target_branch: BRANCH_A.to_string(),
        }]
    );
}

#[test]
fn fork_origin_pull_request_falls_back_to_retargets() {
    let candidate = linear_stack();
    let mut change_requests = linear_observed_targets(&candidate);
    change_requests
        .iter_mut()
        .find(|entry| entry.key.number == PR_B)
        .expect("fixture must observe the fork-origin pull request")
        .from_fork = true;
    let observed = ObservedProviderState {
        change_requests,
        native_stack_repositories: vec![available(REPO_ONE, Vec::new())],
    };

    let (_, plan) = diff(&candidate, &observed);
    let plan = plan.expect("a fork-origin pull request must fall back, not fail");

    assert_eq!(plan.steps, Vec::new());
    assert_eq!(plan.native_fallbacks.len(), 1);
    assert_eq!(
        plan.native_fallbacks[0].reason,
        NativeStackFallbackReason::ForkOriginPullRequest { pull_request_number: PR_B }
    );
}

#[test]
fn diff_is_idempotent_when_provider_state_matches_projection() {
    let candidate = linear_stack();
    let observed = ObservedProviderState {
        change_requests: linear_observed_targets(&candidate),
        native_stack_repositories: vec![available(
            REPO_ONE,
            vec![open_stack(OBSERVED_STACK_NUMBER, &[PR_A, PR_B])],
        )],
    };
    assert_eq!(observed.change_requests.len(), 2);

    let (_, plan) = diff(&candidate, &observed);
    let plan = plan.expect("diff must succeed");

    assert_eq!(plan.steps, Vec::new());
    assert_eq!(plan.native_fallbacks, Vec::new());
    assert_eq!(plan.rejections, Vec::new());
}

#[test]
fn diff_creates_native_stack_when_none_observed() {
    let candidate = linear_stack();
    let observed = ObservedProviderState {
        change_requests: linear_observed_targets(&candidate),
        native_stack_repositories: vec![available(REPO_ONE, Vec::new())],
    };

    let (_, plan) = diff(&candidate, &observed);

    assert_eq!(
        plan.expect("diff must succeed").steps,
        vec![StackProviderSyncStep::CreateNativeStack {
            repository: repository(REPO_ONE),
            pull_requests_bottom_to_top: vec![PR_A, PR_B],
        }]
    );
}

#[test]
fn diff_adds_to_partially_stacked_native_stack() {
    let candidate = linear_stack();
    let observed = ObservedProviderState {
        change_requests: linear_observed_targets(&candidate),
        native_stack_repositories: vec![available(
            REPO_ONE,
            vec![open_stack(OBSERVED_STACK_NUMBER, &[PR_A])],
        )],
    };

    let (_, plan) = diff(&candidate, &observed);

    assert_eq!(
        plan.expect("diff must succeed").steps,
        vec![StackProviderSyncStep::AddToNativeStack {
            pull_request: pull_request(REPO_ONE, PR_B),
            stack_number: OBSERVED_STACK_NUMBER,
        }]
    );
}

#[test]
fn merged_bottom_keeps_the_remaining_native_stack_without_steps() {
    let candidate = stack(
        vec![
            bound_node(
                BRANCH_A,
                A_SEED,
                ProviderKind::GitHub,
                REPO_ONE,
                PR_A,
                ProviderRequestState::Merged,
            ),
            open_github(BRANCH_B, B_SEED, REPO_ONE, PR_B),
            open_github(BRANCH_C, C_SEED, REPO_ONE, PR_C),
        ],
        vec![
            edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_B, BRANCH_A, A_SEED, true),
            edge(BRANCH_C, BRANCH_B, B_SEED, true),
        ],
    );
    let mut observed_stack = open_stack(OBSERVED_STACK_NUMBER, &[PR_A, PR_B, PR_C]);
    observed_stack
        .members_bottom_to_top
        .iter_mut()
        .find(|member| member.number == PR_A)
        .expect("fixture must observe the merged bottom")
        .state = ProviderRequestState::Merged;
    let observed = ObservedProviderState {
        change_requests: observed_targets(
            &candidate,
            &[(BRANCH_A, TRUNK), (BRANCH_B, BRANCH_A), (BRANCH_C, BRANCH_B)],
        ),
        native_stack_repositories: vec![available(REPO_ONE, vec![observed_stack])],
    };

    let (projection, plan) = diff(&candidate, &observed);

    assert_eq!(projection.native_chains, vec![chain(&[BRANCH_B, BRANCH_C])]);
    assert_eq!(plan.expect("diff must succeed").steps, Vec::new());
}

#[test]
fn leftover_stack_is_unstacked_while_the_kept_and_foreign_stacks_survive() {
    let candidate = stack(
        vec![
            open_github(BRANCH_A, A_SEED, REPO_ONE, PR_A),
            open_github(BRANCH_B, B_SEED, REPO_ONE, PR_B),
            open_github(BRANCH_C, C_SEED, REPO_ONE, PR_C),
            open_github(BRANCH_D, D_SEED, REPO_ONE, PR_D),
        ],
        vec![
            edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_B, BRANCH_A, A_SEED, true),
            edge(BRANCH_C, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_D, BRANCH_C, C_SEED, true),
        ],
    );
    let observed = ObservedProviderState {
        change_requests: observed_targets(
            &candidate,
            &[(BRANCH_A, TRUNK), (BRANCH_B, BRANCH_A), (BRANCH_C, TRUNK), (BRANCH_D, BRANCH_C)],
        ),
        native_stack_repositories: vec![available(
            REPO_ONE,
            vec![
                open_stack(OBSERVED_STACK_NUMBER, &[PR_C, PR_D]),
                open_stack(SECOND_OBSERVED_STACK_NUMBER, &[PR_A, PR_B]),
                open_stack(FOREIGN_STACK_NUMBER, &[PR_FOREIGN_LOW, PR_FOREIGN_HIGH]),
            ],
        )],
    };

    let (_, plan) = diff(&candidate, &observed);

    assert_eq!(
        plan.expect("diff must succeed").steps,
        vec![
            StackProviderSyncStep::UnstackPullRequest {
                pull_request: pull_request(REPO_ONE, PR_D),
                stack_number: OBSERVED_STACK_NUMBER,
            },
            StackProviderSyncStep::UnstackPullRequest {
                pull_request: pull_request(REPO_ONE, PR_C),
                stack_number: OBSERVED_STACK_NUMBER,
            },
        ]
    );
    let converged = converge(&candidate, observed);
    assert_eq!(
        native_members(&converged, REPO_ONE),
        vec![
            (SECOND_OBSERVED_STACK_NUMBER, vec![PR_A, PR_B]),
            (FOREIGN_STACK_NUMBER, vec![PR_FOREIGN_LOW, PR_FOREIGN_HIGH]),
        ]
    );
}

#[test]
fn externally_unstacked_repository_is_recreated_without_touching_the_other_repository() {
    let candidate = two_repository_stack();
    let observed = ObservedProviderState {
        change_requests: observed_targets(
            &candidate,
            &[(BRANCH_A, TRUNK), (BRANCH_B, BRANCH_A), (BRANCH_E, TRUNK), (BRANCH_F, BRANCH_E)],
        ),
        native_stack_repositories: vec![
            available(REPO_ONE, vec![open_stack(OBSERVED_STACK_NUMBER, &[PR_A, PR_B])]),
            available(REPO_TWO, Vec::new()),
        ],
    };

    let (_, plan) = diff(&candidate, &observed);

    assert_eq!(
        plan.expect("diff must succeed").steps,
        vec![StackProviderSyncStep::CreateNativeStack {
            repository: repository(REPO_TWO),
            pull_requests_bottom_to_top: vec![PR_A, PR_B],
        }]
    );
    let converged = converge(&candidate, observed);
    assert_eq!(
        native_members(&converged, REPO_ONE),
        vec![(OBSERVED_STACK_NUMBER, vec![PR_A, PR_B])]
    );
    assert_eq!(
        native_members(&converged, REPO_TWO),
        vec![(CREATED_STACK_NUMBER_START, vec![PR_A, PR_B])]
    );
}

#[test]
fn diamond_converges_over_five_export_observe_cycles() {
    let candidate = diamond_stack();
    let observed = ObservedProviderState {
        change_requests: observed_targets(
            &candidate,
            &[(BRANCH_A, TRUNK), (BRANCH_B, TRUNK), (BRANCH_C, TRUNK), (BRANCH_D, TRUNK)],
        ),
        native_stack_repositories: vec![available(REPO_ONE, Vec::new())],
    };
    assert_eq!(observed.change_requests.len(), 4);

    let converged = converge(&candidate, observed);

    assert_eq!(
        native_members(&converged, REPO_ONE),
        vec![(CREATED_STACK_NUMBER_START, vec![PR_A, PR_B])]
    );
    let targets: Vec<(u64, &str)> = converged
        .change_requests
        .iter()
        .map(|entry| (entry.key.number, entry.target_branch.as_str()))
        .collect();
    assert_eq!(targets, vec![(PR_A, TRUNK), (PR_B, BRANCH_A), (PR_C, BRANCH_A), (PR_D, BRANCH_B)]);
}

#[test]
fn fan_out_converges_over_five_export_observe_cycles() {
    let candidate = fan_out_stack();
    let observed = ObservedProviderState {
        change_requests: observed_targets(
            &candidate,
            &[
                (BRANCH_A, TRUNK),
                (BRANCH_B, BRANCH_A),
                (BRANCH_C, TRUNK),
                (BRANCH_B2, BRANCH_B),
                (BRANCH_B3, BRANCH_B2),
            ],
        ),
        native_stack_repositories: vec![available(
            REPO_ONE,
            vec![
                open_stack(OBSERVED_STACK_NUMBER, &[PR_A, PR_FAN_B, PR_FAN_B2, PR_FAN_B3]),
                open_stack(FOREIGN_STACK_NUMBER, &[PR_FOREIGN_LOW, PR_FOREIGN_HIGH]),
            ],
        )],
    };

    let (_, plan) = diff(&candidate, &observed);
    assert_eq!(
        plan.expect("diff must succeed").steps,
        vec![
            StackProviderSyncStep::UnstackPullRequest {
                pull_request: pull_request(REPO_ONE, PR_FAN_B3),
                stack_number: OBSERVED_STACK_NUMBER,
            },
            StackProviderSyncStep::UnstackPullRequest {
                pull_request: pull_request(REPO_ONE, PR_FAN_B2),
                stack_number: OBSERVED_STACK_NUMBER,
            },
            StackProviderSyncStep::UnstackPullRequest {
                pull_request: pull_request(REPO_ONE, PR_FAN_B),
                stack_number: OBSERVED_STACK_NUMBER,
            },
            StackProviderSyncStep::RetargetChangeRequestBase {
                change_request: pull_request(REPO_ONE, PR_C),
                branch_name: BRANCH_C.to_string(),
                target_branch: BRANCH_A.to_string(),
            },
            StackProviderSyncStep::AddToNativeStack {
                pull_request: pull_request(REPO_ONE, PR_C),
                stack_number: OBSERVED_STACK_NUMBER,
            },
        ]
    );

    let converged = converge(&candidate, observed);

    assert_eq!(
        native_members(&converged, REPO_ONE),
        vec![
            (OBSERVED_STACK_NUMBER, vec![PR_A, PR_C]),
            (FOREIGN_STACK_NUMBER, vec![PR_FOREIGN_LOW, PR_FOREIGN_HIGH]),
        ]
    );
}

#[test]
fn observed_items_beyond_the_cap_are_rejected() {
    let candidate = linear_stack();
    let over_cap = STACK_EXPORT_MAX_OBSERVED_ITEMS + 1;
    let change_requests: Vec<ObservedChangeRequest> = (0..over_cap)
        .map(|index| ObservedChangeRequest {
            key: pull_request(
                REPO_ONE,
                PR_FOREIGN_LOW + u64::try_from(index).expect("index must fit u64"),
            ),
            target_branch: TRUNK.to_string(),
            from_fork: false,
        })
        .collect();
    assert_eq!(change_requests.len(), over_cap);
    let observed = ObservedProviderState { change_requests, native_stack_repositories: Vec::new() };

    let (_, plan) = diff(&candidate, &observed);

    assert!(matches!(
        plan,
        Err(Error::Stack {
            reason: StackRejection::ObservedProviderItemsExceeded { count, max }
        }) if count == over_cap && max == STACK_EXPORT_MAX_OBSERVED_ITEMS
    ));
}

#[test]
fn unobserved_native_capability_is_rejected() {
    let candidate = linear_stack();
    let observed = ObservedProviderState {
        change_requests: linear_observed_targets(&candidate),
        native_stack_repositories: Vec::new(),
    };

    let (_, plan) = diff(&candidate, &observed);

    assert!(matches!(
        plan,
        Err(Error::Stack {
            reason: StackRejection::NativeStackCapabilityUnobserved { ref remote_repository_id }
        }) if remote_repository_id == REPO_ONE
    ));
}

#[test]
fn unobserved_change_request_is_rejected() {
    let candidate = linear_stack();
    let observed = ObservedProviderState {
        change_requests: linear_observed_targets(&candidate)
            .into_iter()
            .filter(|entry| entry.key.number != PR_B)
            .collect(),
        native_stack_repositories: vec![available(REPO_ONE, Vec::new())],
    };
    assert_eq!(observed.change_requests.len(), 1);

    let (_, plan) = diff(&candidate, &observed);

    assert!(matches!(
        plan,
        Err(Error::Stack {
            reason: StackRejection::ObservedChangeRequestMissing {
                ref branch_name,
                change_request_number,
            }
        }) if branch_name == BRANCH_B && change_request_number == PR_B
    ));
}

#[test]
fn duplicate_observed_stack_member_is_rejected() {
    let candidate = linear_stack();
    let observed = ObservedProviderState {
        change_requests: linear_observed_targets(&candidate),
        native_stack_repositories: vec![available(
            REPO_ONE,
            vec![
                open_stack(OBSERVED_STACK_NUMBER, &[PR_A]),
                open_stack(SECOND_OBSERVED_STACK_NUMBER, &[PR_A]),
            ],
        )],
    };

    let (_, plan) = diff(&candidate, &observed);

    assert!(matches!(
        plan,
        Err(Error::Stack {
            reason: StackRejection::ObservedProviderDuplicate { number, .. }
        }) if number == PR_A
    ));
}
