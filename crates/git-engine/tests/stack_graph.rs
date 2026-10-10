use std::collections::{BTreeMap, BTreeSet};

use git_engine::{
    BlockedJoin, ChangeRequestKey, CommitAncestry, JoinGateQuery, JoinMergeGate,
    ProviderRepositoryKey, STACK_MAX_EDGES, STACK_MAX_NODES, StackProviderSyncPlan,
    StackProviderSyncStep, ValidatedStack, plan_stack_submission, reconcile_stack,
    stack_navigation_view, validate_stack, validate_stack_membership,
};
use shared_errors::{Error, StackRejection};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    ObservedBranchTip, STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackMergeKind,
    StackMergedParent, StackNativeChainOverride, StackNavigationLink, StackNode, StackNodeOutcome,
    StackProvenance, StackProviderBinding, StackProviderProjection, StackSubmissionObservedTip,
    StackSubmissionRemoteTip,
};
use specta::{DataType, Generics, Type, TypeMap};

const TRUNK_SEED: u8 = 0;
const A_SEED: u8 = 1;
const B_SEED: u8 = 2;
const C_SEED: u8 = 3;
const D_SEED: u8 = 4;
const JOIN_MERGE_SEED: u8 = 5;
const NEW_TRUNK_SEED: u8 = 6;
const NEW_A_SEED: u8 = 7;
const NEW_B_SEED: u8 = 8;
const UNRELATED_SEED: u8 = 9;

const TRUNK: &str = "main";
const BRANCH_A: &str = "stack/a";
const BRANCH_B: &str = "stack/b";
const BRANCH_C: &str = "stack/c";
const BRANCH_D: &str = "stack/d";
const GHOST_BRANCH: &str = "stack/ghost";

const STACK_ONE: &str = "stack-one";
const STACK_TWO: &str = "stack-two";
const SUBMISSION_REMOTE_FIXTURE: &str = "origin";
const SUBMISSION_STACK_NUMBER_FIXTURE: u64 = 1;
const REPOSITORY_ONE: &str = "directory:1:1";
const REPOSITORY_TWO: &str = "directory:1:2";
const FOREIGN_TOOL: &str = "graphite";
const FOREIGN_VERSION: &str = "20260301_unknown_migration";

const ACCOUNT_ID: &str = "account-1";
const REMOTE_REPOSITORY_ONE: &str = "remote-1";
const REMOTE_REPOSITORY_TWO: &str = "remote-2";
const CHANGE_REQUEST_ONE: u64 = 7;
const CHANGE_REQUEST_TWO: u64 = 8;
const INVALID_BRANCH_NAME: &str = "stack..invalid";
const MALFORMED_OID: &str = "not-an-object-id";
const PREVIOUS_SCHEMA_VERSION: u32 = 1;
const FUTURE_SCHEMA_VERSION: u32 = 99;
const BLANK_STACK_ID: &str = " ";

const OID_HEX_LEN: usize = 40;
const DRIFT_OUTCOMES_REACHED_BY_ENGINE: usize = 6;
const OBSERVED_ITEMS_FIXTURE: usize = 2_048;
const OPERATION_ID_FIXTURE: &str = "operation-1";
const WORKTREE_PATH_FIXTURE: &str = "/worktrees/stack-a";
const BACKUP_REF_FIXTURE: &str = "refs/gitvane/backup/stack/a";
const RESTORE_REF_FIXTURE: &str = "refs/ngg/stack-restore/operation-1/stack/a";
const BRANCH_REF_FIXTURE: &str = "refs/heads/stack/a";
const SIBLING_OPERATION_ID_FIXTURE: &str = "operation-2";
const CONFLICTED_PATH_FIXTURE: &str = "src/conflicted.rs";
const WALK_BOUND_FIXTURE: usize = 3;
const LOCAL_BRANCH_BOUND_FIXTURE: usize = 4_096;
const NAV_BODY_SIZE_FIXTURE: usize = 65_536;
const NAV_BODY_MAX_FIXTURE: usize = 60_000;
const NAV_POSITION_INDEX_FIXTURE: u32 = 5;
const NAV_POSITION_COUNT_FIXTURE: u32 = 3;
const EXECUTOR_OWNED_VARIANTS: &[(&str, usize)] =
    &[("StackSubmissionInterrupted", 84), ("StackSubmissionProviderAccountUnavailable", 85)];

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

fn edge(child: &str, parent: &str, fork_seed: u8, primary: bool) -> StackEdge {
    StackEdge {
        child_branch: child.to_string(),
        parent_branch: parent.to_string(),
        fork_oid: oid(fork_seed),
        primary,
    }
}

fn stack_of(id: &str, repository: &str, nodes: Vec<StackNode>, edges: Vec<StackEdge>) -> Stack {
    Stack {
        id: StackId::new(id.to_string()),
        repository_identity: repository.to_string(),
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

fn stack(nodes: Vec<StackNode>, edges: Vec<StackEdge>) -> Stack {
    stack_of(STACK_ONE, REPOSITORY_ONE, nodes, edges)
}

struct ParentMapAncestry {
    parents: BTreeMap<String, Vec<String>>,
}

impl CommitAncestry for ParentMapAncestry {
    fn is_ancestor(&self, candidate_oid: &str, descendant_oid: &str) -> Result<bool, Error> {
        let mut frontier: Vec<String> = vec![descendant_oid.to_string()];
        let mut visited: BTreeSet<String> = BTreeSet::new();
        while let Some(current) = frontier.pop() {
            if current == candidate_oid {
                return Ok(true);
            }
            if visited.insert(current.clone()) {
                frontier.extend(self.parents.get(&current).into_iter().flatten().cloned());
            }
        }
        Ok(false)
    }
}

fn ancestry() -> ParentMapAncestry {
    let mut parents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    parents.insert(oid(A_SEED), vec![oid(TRUNK_SEED)]);
    parents.insert(oid(B_SEED), vec![oid(A_SEED)]);
    parents.insert(oid(C_SEED), vec![oid(A_SEED)]);
    parents.insert(oid(JOIN_MERGE_SEED), vec![oid(B_SEED), oid(C_SEED)]);
    parents.insert(oid(D_SEED), vec![oid(JOIN_MERGE_SEED)]);
    parents.insert(oid(NEW_TRUNK_SEED), vec![oid(TRUNK_SEED)]);
    parents.insert(oid(NEW_A_SEED), vec![oid(A_SEED)]);
    parents.insert(oid(NEW_B_SEED), vec![oid(B_SEED)]);
    ParentMapAncestry { parents }
}

fn linear_stack() -> Stack {
    stack(
        vec![node(BRANCH_C, D_SEED), node(BRANCH_A, A_SEED), node(BRANCH_B, B_SEED)],
        vec![
            edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_B, BRANCH_A, A_SEED, true),
            edge(BRANCH_C, BRANCH_B, B_SEED, true),
        ],
    )
}

fn diamond_stack(join_edges: Vec<StackEdge>) -> Stack {
    let mut edges = vec![
        edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
        edge(BRANCH_B, BRANCH_A, A_SEED, true),
        edge(BRANCH_C, BRANCH_A, A_SEED, true),
    ];
    edges.extend(join_edges);
    stack(
        vec![
            node(BRANCH_D, D_SEED),
            node(BRANCH_C, C_SEED),
            node(BRANCH_B, B_SEED),
            node(BRANCH_A, A_SEED),
        ],
        edges,
    )
}

fn diamond_join_edges() -> Vec<StackEdge> {
    vec![edge(BRANCH_D, BRANCH_B, B_SEED, true), edge(BRANCH_D, BRANCH_C, C_SEED, false)]
}

fn binding(remote_repository_id: &str, change_request_number: u64) -> StackProviderBinding {
    StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: ACCOUNT_ID.to_string(),
        remote_repository_id: remote_repository_id.to_string(),
        source_repository_id: None,
        change_request_number,
        last_seen_head_oid: oid(B_SEED),
        target_branch: TRUNK.to_string(),
        state: ProviderRequestState::Open,
    }
}

fn bound_diamond(bindings: [StackProviderBinding; 2]) -> Stack {
    let mut candidate = diamond_stack(diamond_join_edges());
    let [first, second] = bindings;
    candidate.nodes.iter_mut().filter(|node| node.branch_name == BRANCH_B).for_each(|node| {
        node.provider_binding = Some(first.clone());
    });
    candidate.nodes.iter_mut().filter(|node| node.branch_name == BRANCH_C).for_each(|node| {
        node.provider_binding = Some(second.clone());
    });
    candidate
}

fn chain_override(fork_branch: &str, native_child_branch: &str) -> StackNativeChainOverride {
    StackNativeChainOverride {
        fork_branch: fork_branch.to_string(),
        native_child_branch: native_child_branch.to_string(),
    }
}

fn overridden_diamond(overrides: Vec<StackNativeChainOverride>) -> Stack {
    let mut candidate = diamond_stack(diamond_join_edges());
    candidate.native_chain_overrides = overrides;
    candidate
}

fn versioned_diamond(schema_version: u32) -> Stack {
    let mut candidate = diamond_stack(diamond_join_edges());
    candidate.schema_version = schema_version;
    candidate
}

fn rejection(error: Error) -> StackRejection {
    match error {
        Error::Stack { reason } => reason,
        other => panic!("expected a stack rejection: {other:?}"),
    }
}

fn submission_rejections() -> Vec<StackRejection> {
    let candidate =
        stack(vec![node(BRANCH_A, A_SEED)], vec![edge(BRANCH_A, TRUNK, TRUNK_SEED, true)]);
    let validated = validate_stack(&candidate, &ancestry()).unwrap();
    let projection = StackProviderProjection {
        stack_id: candidate.id.clone(),
        native_child_by_branch: Default::default(),
        native_chains: Vec::new(),
        base_chains: Vec::new(),
        change_request_bases: Vec::new(),
        unprojected_edges: Vec::new(),
        rejected_overrides: Vec::new(),
    };
    let current_sync = StackProviderSyncPlan {
        steps: Vec::new(),
        native_fallbacks: Vec::new(),
        rejections: Vec::new(),
    };
    let observations = [StackSubmissionObservedTip {
        branch_name: BRANCH_A.to_string(),
        tip: StackSubmissionRemoteTip::AtOid { oid: oid(A_SEED) },
    }];
    let empty = plan_stack_submission(
        &validated,
        &projection,
        &current_sync,
        SUBMISSION_REMOTE_FIXTURE,
        &observations,
    )
    .expect_err("an unchanged stack has no submission actions");
    let unbound_sync = StackProviderSyncPlan {
        steps: vec![StackProviderSyncStep::AddToNativeStack {
            pull_request: ChangeRequestKey {
                repository: ProviderRepositoryKey {
                    provider: ProviderKind::GitHub,
                    remote_repository_id: REMOTE_REPOSITORY_ONE.to_string(),
                },
                number: CHANGE_REQUEST_ONE,
            },
            stack_number: SUBMISSION_STACK_NUMBER_FIXTURE,
        }],
        native_fallbacks: Vec::new(),
        rejections: Vec::new(),
    };
    let unbound = plan_stack_submission(
        &validated,
        &projection,
        &unbound_sync,
        SUBMISSION_REMOTE_FIXTURE,
        &observations,
    )
    .expect_err("unbound change requests cannot be submitted");
    let mut stale_projection = projection;
    stale_projection.stack_id = StackId::new(STACK_TWO.to_string());
    let stale = plan_stack_submission(
        &validated,
        &stale_projection,
        &current_sync,
        SUBMISSION_REMOTE_FIXTURE,
        &observations,
    )
    .expect_err("a projection for another stack is stale");
    [empty, stale, unbound].into_iter().map(rejection).collect()
}

fn rejection_of(candidate: &Stack) -> StackRejection {
    rejection(validate_stack(candidate, &ancestry()).expect_err("the stack must be rejected"))
}

fn order_of(validated: &ValidatedStack) -> Vec<&str> {
    validated.ordered_nodes().iter().map(|node| node.branch_name.as_str()).collect()
}

fn position(order: &[&str], branch_name: &str) -> usize {
    order.iter().position(|name| *name == branch_name).expect("branch must be ordered")
}

fn declared_variant_count<T: Type>(label: &str) -> usize {
    let mut type_map = TypeMap::default();
    match <T as Type>::inline(&mut type_map, Generics::Definition) {
        DataType::Enum(declared) => declared.variants().len(),
        other => panic!("{label} must describe itself as an enum: {other:?}"),
    }
}

fn observed(tips: &[(&str, u8)]) -> Vec<ObservedBranchTip> {
    tips.iter()
        .map(|(branch_name, seed)| ObservedBranchTip {
            branch_name: branch_name.to_string(),
            current_tip_oid: oid(*seed),
        })
        .collect()
}

fn outcome_of(
    outcomes: &[shared_types::StackReconciliation],
    branch_name: &str,
) -> StackNodeOutcome {
    outcomes
        .iter()
        .find(|reconciliation| reconciliation.branch_name == branch_name)
        .map(|reconciliation| reconciliation.outcome.clone())
        .expect("branch must be reconciled")
}

struct SecondaryParentsMergedIntoTrunk {
    merged: BTreeSet<String>,
}

impl JoinMergeGate for SecondaryParentsMergedIntoTrunk {
    fn blocked_joins(
        &self,
        queries: &[JoinGateQuery],
        trunk_tip_oid: &str,
    ) -> Result<Vec<BlockedJoin>, Error> {
        assert_eq!(trunk_tip_oid.len(), OID_HEX_LEN, "the gate must receive the trunk tip");
        Ok(queries
            .iter()
            .map(|query| BlockedJoin {
                branch_name: query.branch_name.clone(),
                unmerged_secondary_parents: query
                    .secondary_parents
                    .iter()
                    .filter(|parent| !self.merged.contains(&parent.branch_name))
                    .map(|parent| parent.branch_name.clone())
                    .collect(),
            })
            .collect())
    }
}

fn open_gate() -> SecondaryParentsMergedIntoTrunk {
    SecondaryParentsMergedIntoTrunk {
        merged: [BRANCH_A, BRANCH_B, BRANCH_C, BRANCH_D]
            .iter()
            .map(|name| name.to_string())
            .collect(),
    }
}

fn closed_gate() -> SecondaryParentsMergedIntoTrunk {
    SecondaryParentsMergedIntoTrunk { merged: BTreeSet::new() }
}

#[test]
fn fixture_oids_are_full_object_identifiers() {
    let oids: Vec<String> = (TRUNK_SEED..=UNRELATED_SEED).map(oid).collect();
    let distinct: BTreeSet<&String> = oids.iter().collect();
    assert_eq!(distinct.len(), oids.len(), "fixture oids must be distinct");
    for value in &oids {
        assert_eq!(value.len(), OID_HEX_LEN, "fixture oid '{value}' must be a full object id");
    }
}

#[test]
fn linear_stack_validates_in_dependency_order() {
    let candidate = linear_stack();
    let validated = validate_stack(&candidate, &ancestry()).expect("a linear stack must validate");
    let order = order_of(&validated);
    assert_eq!(order.len(), candidate.nodes.len());
    assert_eq!(order, &[BRANCH_A, BRANCH_B, BRANCH_C]);
}

#[test]
fn fan_out_orders_parents_before_children() {
    let candidate = stack(
        vec![
            node(BRANCH_D, NEW_B_SEED),
            node(BRANCH_C, C_SEED),
            node(BRANCH_B, B_SEED),
            node(BRANCH_A, A_SEED),
        ],
        vec![
            edge(BRANCH_D, BRANCH_B, B_SEED, true),
            edge(BRANCH_C, BRANCH_A, A_SEED, true),
            edge(BRANCH_B, BRANCH_A, A_SEED, true),
            edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
        ],
    );
    let validated = validate_stack(&candidate, &ancestry()).expect("a fan-out must validate");
    let order = order_of(&validated);
    assert_eq!(order.len(), candidate.nodes.len());
    for edge in candidate.edges.iter().filter(|edge| edge.parent_branch != TRUNK) {
        assert!(position(&order, &edge.parent_branch) < position(&order, &edge.child_branch));
    }
    assert_eq!(order, &[BRANCH_A, BRANCH_B, BRANCH_C, BRANCH_D]);
}

#[test]
fn diamond_join_orders_every_parent_before_the_join() {
    let candidate = diamond_stack(diamond_join_edges());
    let validated = validate_stack(&candidate, &ancestry()).expect("a diamond join must validate");
    let order = order_of(&validated);
    let join_parents: Vec<&StackEdge> =
        candidate.edges.iter().filter(|edge| edge.child_branch == BRANCH_D).collect();
    assert_eq!(order.len(), candidate.nodes.len());
    for parent in join_parents {
        assert!(position(&order, &parent.parent_branch) < position(&order, BRANCH_D));
    }
    assert_eq!(order, &[BRANCH_A, BRANCH_B, BRANCH_C, BRANCH_D]);
}

#[test]
fn two_parent_join_without_a_primary_parent_is_rejected() {
    let join_edges =
        vec![edge(BRANCH_D, BRANCH_B, B_SEED, false), edge(BRANCH_D, BRANCH_C, C_SEED, false)];
    let parent_count = join_edges.len();
    assert_eq!(
        rejection_of(&diamond_stack(join_edges)),
        StackRejection::PrimaryParentMissing { branch_name: BRANCH_D.to_string(), parent_count }
    );
}

#[test]
fn join_with_two_primary_parents_is_rejected() {
    let join_edges =
        vec![edge(BRANCH_D, BRANCH_B, B_SEED, true), edge(BRANCH_D, BRANCH_C, C_SEED, true)];
    let primary_parents: Vec<String> =
        join_edges.iter().map(|edge| edge.parent_branch.clone()).collect();
    assert_eq!(
        rejection_of(&diamond_stack(join_edges)),
        StackRejection::MultiplePrimaryParents {
            branch_name: BRANCH_D.to_string(),
            primary_parents
        }
    );
}

#[test]
fn cycle_through_a_join_is_rejected_with_its_path() {
    let candidate = stack(
        vec![
            node(BRANCH_A, A_SEED),
            node(BRANCH_B, B_SEED),
            node(BRANCH_C, C_SEED),
            node(BRANCH_D, D_SEED),
        ],
        vec![
            edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
            edge(BRANCH_B, BRANCH_A, A_SEED, true),
            edge(BRANCH_B, BRANCH_D, D_SEED, false),
            edge(BRANCH_C, BRANCH_B, B_SEED, true),
            edge(BRANCH_D, BRANCH_C, C_SEED, true),
        ],
    );
    match rejection_of(&candidate) {
        StackRejection::CycleDetected { cycle } => {
            assert!(!cycle.is_empty(), "a reported cycle must name its nodes");
            assert_eq!(cycle, &[BRANCH_B.to_string(), BRANCH_D.to_string(), BRANCH_C.to_string()]);
        }
        other => panic!("expected CycleDetected: {other:?}"),
    }
}

#[test]
fn join_edge_whose_fork_is_not_an_ancestor_is_rejected() {
    let join_edges = vec![
        edge(BRANCH_D, BRANCH_B, B_SEED, true),
        edge(BRANCH_D, BRANCH_C, UNRELATED_SEED, false),
    ];
    assert_eq!(
        rejection_of(&diamond_stack(join_edges)),
        StackRejection::EdgeForkNotAncestor {
            branch_name: BRANCH_D.to_string(),
            parent_branch: BRANCH_C.to_string(),
            fork_oid: oid(UNRELATED_SEED),
        }
    );
}

#[test]
fn node_count_over_the_bound_is_rejected() {
    let oversized = stack(vec![node(BRANCH_A, A_SEED); STACK_MAX_NODES + 1], Vec::new());
    assert_eq!(
        rejection_of(&oversized),
        StackRejection::TooManyNodes { count: STACK_MAX_NODES + 1, max: STACK_MAX_NODES }
    );
}

#[test]
fn edge_count_over_the_bound_is_rejected() {
    let oversized = stack(
        vec![node(BRANCH_A, A_SEED)],
        vec![edge(BRANCH_A, TRUNK, TRUNK_SEED, true); STACK_MAX_EDGES + 1],
    );
    assert_eq!(
        rejection_of(&oversized),
        StackRejection::TooManyEdges { count: STACK_MAX_EDGES + 1, max: STACK_MAX_EDGES }
    );
}

#[test]
fn structural_defects_are_rejected_with_their_own_variant() {
    let cases = [
        (
            stack(
                vec![node(BRANCH_A, A_SEED)],
                vec![edge(BRANCH_A, GHOST_BRANCH, TRUNK_SEED, true)],
            ),
            StackRejection::DanglingParent {
                branch_name: BRANCH_A.to_string(),
                parent_branch: GHOST_BRANCH.to_string(),
            },
        ),
        (
            stack(vec![node(BRANCH_A, A_SEED), node(BRANCH_A, A_SEED)], Vec::new()),
            StackRejection::DuplicateBranchName { branch_name: BRANCH_A.to_string() },
        ),
        (
            stack(
                vec![node(BRANCH_A, A_SEED)],
                vec![
                    edge(BRANCH_A, TRUNK, TRUNK_SEED, true),
                    edge(BRANCH_A, TRUNK, TRUNK_SEED, false),
                ],
            ),
            StackRejection::DuplicateEdge {
                branch_name: BRANCH_A.to_string(),
                parent_branch: TRUNK.to_string(),
            },
        ),
        (
            stack(vec![node(BRANCH_A, A_SEED)], Vec::new()),
            StackRejection::ParentlessNode { branch_name: BRANCH_A.to_string() },
        ),
        (
            stack(vec![node(BRANCH_A, A_SEED)], vec![edge(GHOST_BRANCH, TRUNK, TRUNK_SEED, true)]),
            StackRejection::EdgeChildUnknown { branch_name: GHOST_BRANCH.to_string() },
        ),
        (
            stack(vec![node(TRUNK, A_SEED)], Vec::new()),
            StackRejection::TrunkListedAsNode { branch_name: TRUNK.to_string() },
        ),
    ];
    let reached: Vec<StackRejection> =
        cases.iter().map(|(candidate, _)| rejection_of(candidate)).collect();
    let expected: Vec<StackRejection> = cases.into_iter().map(|(_, expected)| expected).collect();
    assert_eq!(reached, expected);
}

#[test]
fn branch_in_two_stacks_of_one_repository_is_rejected() {
    let first = stack_of(STACK_ONE, REPOSITORY_ONE, vec![node(BRANCH_A, A_SEED)], Vec::new());
    let second = stack_of(STACK_TWO, REPOSITORY_ONE, vec![node(BRANCH_A, A_SEED)], Vec::new());
    let stacks = [first, second];
    let error = validate_stack_membership(&stacks).expect_err("a shared branch must be rejected");
    assert_eq!(
        rejection(error),
        StackRejection::BranchInTwoStacks {
            branch_name: BRANCH_A.to_string(),
            stack_id: STACK_ONE.to_string(),
            other_stack_id: STACK_TWO.to_string(),
        }
    );
}

#[test]
fn same_branch_name_in_different_repositories_is_accepted() {
    let first = stack_of(STACK_ONE, REPOSITORY_ONE, vec![node(BRANCH_A, A_SEED)], Vec::new());
    let second = stack_of(STACK_TWO, REPOSITORY_TWO, vec![node(BRANCH_A, A_SEED)], Vec::new());
    let stacks = [first, second];
    validate_stack_membership(&stacks).expect("distinct repositories must not collide");
}

fn validated_diamond() -> ValidatedStack {
    validate_stack(&diamond_stack(diamond_join_edges()), &ancestry())
        .expect("the diamond fixture must validate")
}

#[test]
fn in_sync_stack_reports_no_drift() {
    let validated = validated_diamond();
    let tips = observed(&[
        (TRUNK, TRUNK_SEED),
        (BRANCH_A, A_SEED),
        (BRANCH_B, B_SEED),
        (BRANCH_C, C_SEED),
        (BRANCH_D, D_SEED),
    ]);
    let outcomes =
        reconcile_stack(&validated, &tips, &open_gate()).expect("reconciliation must succeed");
    assert!(!outcomes.is_empty(), "reconciliation must report every node");
    assert_eq!(outcomes.len(), validated.ordered_nodes().len());
    for reconciliation in outcomes {
        assert_eq!(reconciliation.outcome, StackNodeOutcome::InSync);
    }
}

#[test]
fn drift_outcomes_name_only_the_moved_parents() {
    let validated = validated_diamond();
    let tips = observed(&[
        (TRUNK, NEW_TRUNK_SEED),
        (BRANCH_A, NEW_A_SEED),
        (BRANCH_B, NEW_B_SEED),
        (BRANCH_C, C_SEED),
        (BRANCH_D, D_SEED),
    ]);
    let outcomes =
        reconcile_stack(&validated, &tips, &open_gate()).expect("reconciliation must succeed");
    assert_eq!(outcomes.len(), validated.ordered_nodes().len());
    let reached: Vec<StackNodeOutcome> = vec![
        outcome_of(&outcomes, BRANCH_D),
        outcome_of(&outcomes, BRANCH_B),
        outcome_of(&outcomes, BRANCH_A),
        outcome_of(&outcomes, BRANCH_C),
    ];
    assert_eq!(
        reached,
        vec![
            StackNodeOutcome::ParentMoved { moved_parents: vec![BRANCH_B.to_string()] },
            StackNodeOutcome::ParentMovedAndTipMovedExternally {
                moved_parents: vec![BRANCH_A.to_string()],
            },
            StackNodeOutcome::ParentMovedAndTipMovedExternally {
                moved_parents: vec![TRUNK.to_string()],
            },
            StackNodeOutcome::ParentMoved { moved_parents: vec![BRANCH_A.to_string()] },
        ]
    );
}

fn diamond_tips() -> Vec<ObservedBranchTip> {
    observed(&[
        (TRUNK, TRUNK_SEED),
        (BRANCH_A, A_SEED),
        (BRANCH_B, B_SEED),
        (BRANCH_C, C_SEED),
        (BRANCH_D, D_SEED),
    ])
}

fn link_to(branch_name: &str) -> StackNavigationLink {
    StackNavigationLink { branch_name: branch_name.to_string(), change_request_number: None }
}

#[test]
fn a_join_whose_secondary_parent_is_unmerged_reconciles_to_join_blocked() {
    let validated = validated_diamond();
    let secondary: Vec<&StackEdge> =
        validated.stack().edges.iter().filter(|edge| !edge.primary).collect();
    assert_eq!(secondary.len(), 1, "the diamond fixture must carry one secondary parent");
    assert_eq!(secondary[0].child_branch, BRANCH_D);
    let tips = diamond_tips();

    let blocked =
        reconcile_stack(&validated, &tips, &closed_gate()).expect("reconciliation must succeed");
    assert_eq!(blocked.len(), validated.ordered_nodes().len());
    assert_eq!(
        outcome_of(&blocked, BRANCH_D),
        StackNodeOutcome::JoinBlocked { unmerged_secondary_parents: vec![BRANCH_C.to_string()] }
    );
    for branch_name in [BRANCH_A, BRANCH_B, BRANCH_C] {
        assert_eq!(outcome_of(&blocked, branch_name), StackNodeOutcome::InSync);
    }

    let opened =
        reconcile_stack(&validated, &tips, &open_gate()).expect("reconciliation must succeed");
    assert_eq!(opened.len(), validated.ordered_nodes().len());
    assert_eq!(outcome_of(&opened, BRANCH_D), StackNodeOutcome::InSync);
}

#[test]
fn navigation_derives_the_join_gate_instead_of_taking_it_from_the_caller() {
    let validated = validated_diamond();
    let tips = diamond_tips();
    let node_count =
        u32::try_from(validated.ordered_nodes().len()).expect("the fixture must fit the wire");
    assert!(node_count > 1, "the diamond fixture must report every node");

    let closed = stack_navigation_view(&validated, BRANCH_D, &tips, &closed_gate())
        .expect("the join branch must have a navigation view");
    let join = closed.join.expect("a join branch must carry join navigation");
    assert!(!join.gate_open);
    assert_eq!(join.secondary_parents, vec![link_to(BRANCH_C)]);
    assert_eq!(closed.position.count, node_count);
    assert_eq!(closed.position.index, node_count);
    assert_eq!(closed.parents, vec![link_to(BRANCH_B)]);
    assert!(closed.children.is_empty());

    let opened = stack_navigation_view(&validated, BRANCH_D, &tips, &open_gate())
        .expect("the join branch must have a navigation view");
    assert!(opened.join.expect("a join branch must carry join navigation").gate_open);
}

#[test]
fn navigation_of_a_trunk_rooted_branch_reports_no_parent_and_no_join() {
    let validated = validated_diamond();
    let tips = diamond_tips();
    let view = stack_navigation_view(&validated, BRANCH_A, &tips, &closed_gate())
        .expect("a stack base must have a navigation view");
    assert_eq!(view.position.index, 1);
    assert!(view.parents.is_empty());
    assert_eq!(view.children, vec![link_to(BRANCH_B), link_to(BRANCH_C)]);
    assert_eq!(view.join, None);

    let unknown = stack_navigation_view(&validated, GHOST_BRANCH, &tips, &closed_gate())
        .expect_err("a branch outside the stack must be rejected");
    assert_eq!(
        rejection(unknown),
        StackRejection::JoinGateBranchUnknown { branch_name: GHOST_BRANCH.to_string() }
    );
}

fn drift_kind(outcome: &StackNodeOutcome) -> &'static str {
    match outcome {
        StackNodeOutcome::InSync => "inSync",
        StackNodeOutcome::ParentMoved { .. } => "parentMoved",
        StackNodeOutcome::TipMovedExternally => "tipMovedExternally",
        StackNodeOutcome::ParentMovedAndTipMovedExternally { .. } => {
            "parentMovedAndTipMovedExternally"
        }
        StackNodeOutcome::JoinBlocked { .. } => "joinBlocked",
        StackNodeOutcome::Orphaned => "orphaned",
        other => panic!("the drift engine must not produce {other:?}"),
    }
}

#[test]
fn every_engine_drift_outcome_is_reached_by_a_fixture() {
    let diamond = validated_diamond();
    let linear = validate_stack(&linear_stack(), &ancestry()).expect("linear must validate");
    let fixtures = [
        (&diamond, Vec::new(), open_gate()),
        (
            &diamond,
            observed(&[
                (TRUNK, TRUNK_SEED),
                (BRANCH_A, A_SEED),
                (BRANCH_B, B_SEED),
                (BRANCH_C, C_SEED),
                (BRANCH_D, D_SEED),
            ]),
            open_gate(),
        ),
        (
            &diamond,
            observed(&[
                (TRUNK, NEW_TRUNK_SEED),
                (BRANCH_A, NEW_A_SEED),
                (BRANCH_B, NEW_B_SEED),
                (BRANCH_C, C_SEED),
                (BRANCH_D, D_SEED),
            ]),
            open_gate(),
        ),
        (
            &linear,
            observed(&[
                (TRUNK, TRUNK_SEED),
                (BRANCH_A, NEW_A_SEED),
                (BRANCH_B, B_SEED),
                (BRANCH_C, NEW_B_SEED),
            ]),
            open_gate(),
        ),
        (
            &diamond,
            observed(&[
                (TRUNK, TRUNK_SEED),
                (BRANCH_A, A_SEED),
                (BRANCH_B, B_SEED),
                (BRANCH_C, C_SEED),
                (BRANCH_D, D_SEED),
            ]),
            closed_gate(),
        ),
    ];
    let mut outcomes: Vec<StackNodeOutcome> = Vec::new();
    for (validated, tips, gate) in &fixtures {
        let reconciled =
            reconcile_stack(validated, tips, gate).expect("reconciliation must succeed");
        assert_eq!(reconciled.len(), validated.ordered_nodes().len());
        outcomes.extend(reconciled.into_iter().map(|reconciliation| reconciliation.outcome));
    }
    assert!(!outcomes.is_empty(), "the drift fixtures must report nodes");
    let kinds: BTreeSet<&'static str> = outcomes.iter().map(drift_kind).collect();
    assert_eq!(kinds.len(), DRIFT_OUTCOMES_REACHED_BY_ENGINE, "reached: {kinds:?}");

    let later_unit_outcomes = [
        StackNodeOutcome::ParentMerged {
            merged_parents: vec![
                StackMergedParent {
                    parent_branch: BRANCH_B.to_string(),
                    merge_kind: StackMergeKind::Squash,
                },
                StackMergedParent {
                    parent_branch: BRANCH_C.to_string(),
                    merge_kind: StackMergeKind::Rebase,
                },
            ],
        },
        StackNodeOutcome::Conflicted,
    ];
    assert_eq!(
        declared_variant_count::<StackNodeOutcome>("StackNodeOutcome"),
        kinds.len() + later_unit_outcomes.len()
    );
}

#[test]
fn missing_trunk_marks_every_node_orphaned() {
    let validated = validated_diamond();
    let tips =
        observed(&[(BRANCH_A, A_SEED), (BRANCH_B, B_SEED), (BRANCH_C, C_SEED), (BRANCH_D, D_SEED)]);
    let outcomes = reconcile_stack(&validated, &tips, &open_gate()).unwrap();
    assert_eq!(outcomes.len(), 4);
    assert!(outcomes.iter().all(|entry| entry.outcome == StackNodeOutcome::Orphaned));
}

#[test]
fn missing_secondary_parent_orphans_the_join_and_preserves_unrelated_drift() {
    let validated = validated_diamond();
    let tips = observed(&[
        (TRUNK, TRUNK_SEED),
        (BRANCH_A, A_SEED),
        (BRANCH_B, NEW_B_SEED),
        (BRANCH_D, D_SEED),
    ]);
    let outcomes = reconcile_stack(&validated, &tips, &closed_gate()).unwrap();
    assert_eq!(outcomes.len(), 4);
    assert_eq!(outcome_of(&outcomes, BRANCH_A), StackNodeOutcome::InSync);
    assert_eq!(outcome_of(&outcomes, BRANCH_B), StackNodeOutcome::TipMovedExternally);
    assert_eq!(outcome_of(&outcomes, BRANCH_C), StackNodeOutcome::Orphaned);
    assert_eq!(outcome_of(&outcomes, BRANCH_D), StackNodeOutcome::Orphaned);
}

fn stack_rejection_variant_count() -> usize {
    let source = include_str!("../../shared-errors/src/stack.rs");
    let parsed = syn::parse_file(source).expect("valid shared-errors source");
    let rejection = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "StackRejection" => Some(item),
            _ => None,
        })
        .expect("StackRejection enum exists");
    let count = rejection.variants.len();
    assert!(count > 0, "empty StackRejection enum");
    count
}

fn rejection_ordinal(reason: &StackRejection) -> usize {
    match reason {
        StackRejection::SchemaVersionUnsupported { .. } => 19,
        StackRejection::StackIdEmpty => 20,
        StackRejection::LandEmpty { .. } => 92,
        StackRejection::LandTrunkUnavailable { .. } => 93,
        StackRejection::LandHeadsOutsideTrunk { .. } => 94,
        StackRejection::LandBindingMissing { .. } => 95,
        StackRejection::ProviderBindingAmbiguous { .. } => 99,
        StackRejection::ProviderBindingBaseMismatch { .. } => 100,
        StackRejection::LandProviderUnsupported { .. } => 96,
        StackRejection::LandPreviewStale { .. } => 97,
        StackRejection::LandSourceRepositoryMismatch { .. } => 98,
        StackRejection::OverrideForkUnknown { .. } => 21,
        StackRejection::OverrideChildNotForked { .. } => 22,
        StackRejection::DuplicateOverride { .. } => 23,
        StackRejection::ProviderBindingIncomplete { .. } => 24,
        StackRejection::DuplicateChangeRequest { .. } => 25,
        StackRejection::TooManyNodes { .. } => 0,
        StackRejection::TooManyEdges { .. } => 1,
        StackRejection::DuplicateBranchName { .. } => 2,
        StackRejection::TrunkListedAsNode { .. } => 3,
        StackRejection::EdgeChildUnknown { .. } => 4,
        StackRejection::DanglingParent { .. } => 5,
        StackRejection::DuplicateEdge { .. } => 6,
        StackRejection::ParentlessNode { .. } => 7,
        StackRejection::PrimaryParentMissing { .. } => 8,
        StackRejection::MultiplePrimaryParents { .. } => 9,
        StackRejection::CycleDetected { .. } => 10,
        StackRejection::EdgeForkNotAncestor { .. } => 11,
        StackRejection::BranchInTwoStacks { .. } => 12,
        StackRejection::ObservedTipMissing { .. } => 13,
        StackRejection::ExpectedTipMismatch { .. } => 14,
        StackRejection::ForeignSchemaUnsupported { .. } => 15,
        StackRejection::ForeignToolBusy { .. } => 16,
        StackRejection::ForeignStateChanged { .. } => 17,
        StackRejection::JoinMergeGateClosed { .. } => 18,
        StackRejection::AncestryWalkBoundExceeded { .. } => 26,
        StackRejection::TooManyLocalBranches { .. } => 27,
        StackRejection::JoinRestackUnsupported { .. } => 28,
        StackRejection::RestackMergeCommitUnsupported { .. } => 29,
        StackRejection::RestackPreviewStale { .. } => 30,
        StackRejection::CheckedOutBranchDirty { .. } => 31,
        StackRejection::RestackNodeNotPaused { .. } => 32,
        StackRejection::RestackResolutionUnfinished { .. } => 33,
        StackRejection::RestackOperationFinished { .. } => 34,
        StackRejection::RestackPauseHeadMoved { .. } => 35,
        StackRejection::RestackBackupMissing { .. } => 36,
        StackRejection::RestackBackupDiverged { .. } => 37,
        StackRejection::ForkNotAncestorOfParentTip { .. } => 38,
        StackRejection::ReparentSelfLoop { .. } => 39,
        StackRejection::ReparentTargetBranchEmpty { .. } => 40,
        StackRejection::ReparentRequiresMergedDetection { .. } => 41,
        StackRejection::ObservedProviderItemsExceeded { .. } => 42,
        StackRejection::ObservedChangeRequestMissing { .. } => 43,
        StackRejection::ObservedProviderDuplicate { .. } => 44,
        StackRejection::ObservedNativeStackRepositoryDuplicate { .. } => 45,
        StackRejection::NativeStackCapabilityUnobserved { .. } => 46,
        StackRejection::NativeChainCrossesRepositories { .. } => 47,
        StackRejection::NativeChainOverrideIneligible { .. } => 48,
        StackRejection::StackNavigationMarkersCorrupted { .. } => 49,
        StackRejection::StackNavigationBodyTooLarge { .. } => 50,
        StackRejection::StackNavigationBranchNameUnrenderable { .. } => 51,
        StackRejection::StackNavigationPositionOutOfRange { .. } => 52,
        StackRejection::StackNavigationJoinWithoutSecondaryParents { .. } => 53,
        StackRejection::RepositoryIdentityMismatch { .. } => 54,
        StackRejection::StackAlreadyExists { .. } => 55,
        StackRejection::IncompleteOperationsBlockWrite { .. } => 56,
        StackRejection::IncompleteOperationsBlockDelete { .. } => 57,
        StackRejection::ReparentTargetBranchInvalid { .. } => 58,
        StackRejection::ReparentTargetBranchNotFound { .. } => 59,
        StackRejection::RestackCancelled { .. } => 60,
        StackRejection::JoinGateBranchUnknown { .. } => 61,
        StackRejection::RestackRestoreOperationUnfinished { .. } => 62,
        StackRejection::RestackRestorePointMissing { .. } => 63,
        StackRejection::RestackRestoreTipDiverged { .. } => 64,
        StackRejection::RestackRestoreStackChanged { .. } => 65,
        StackRejection::RestackRestoreOperationInFlight { .. } => 66,
        StackRejection::RestackRestoreOperationMismatch { .. } => 67,
        StackRejection::RestackRestoreBranchMissing { .. } => 69,
        StackRejection::RestackSyntheticAnchorBoundExceeded { .. } => 68,
        StackRejection::ForeignMembershipChoiceUnoffered { .. } => 70,
        StackRejection::ForeignMembershipChoiceDuplicated { .. } => 71,
        StackRejection::ForeignMembershipChoiceUnanswered { .. } => 72,
        StackRejection::RestackExternalSecondaryUnresolved { .. } => 73,
        StackRejection::ReparentDetectionMismatch { .. } => 74,
        StackRejection::ReparentRecordedParentTipUnverifiable { .. } => 75,
        StackRejection::ReparentParentBranchGoneUnmerged { .. } => 76,
        StackRejection::ReparentEdgeMismatch { .. } => 80,
        StackRejection::CheckedOutBranchStale { .. } => 77,
        StackRejection::StackCheckoutRefreshMainWorktree { .. } => 78,
        StackRejection::StackCheckoutRefreshNothingStale { .. } => 79,
        StackRejection::StackCheckoutRefreshUntrackedCollision { .. } => 81,
        StackRejection::StackSubmissionNothingToSubmit { .. } => 82,
        StackRejection::StackSubmissionPreviewStale { .. } => 83,
        StackRejection::StackRecoveryPreviewStale { .. } => 102,
        StackRejection::StackSyncStale { .. } => 91,
        StackRejection::StackSubmissionInterrupted { .. } => 84,
        StackRejection::StackSubmissionProviderAccountUnavailable { .. } => 85,
        StackRejection::StackSubmissionUnboundChangeRequest { .. } => 86,
        StackRejection::CheckedOutBranchMissing { .. } => 87,
        StackRejection::RestackCarriedBranchAdvanced { .. } => 88,
        StackRejection::StackSubmissionBaseUnavailable { .. } => 89,
        StackRejection::BranchTipMissing { .. } => 90,
        StackRejection::StackProviderBindingPreviewStale { .. } => 101,
    }
}

#[test]
fn every_stack_rejection_variant_is_exercised_and_renders_its_subject() {
    let contract_only = [
        (StackRejection::LandEmpty { stack_id: STACK_ONE.to_string() }, STACK_ONE.to_string()),
        (
            StackRejection::LandTrunkUnavailable {
                remote: SUBMISSION_REMOTE_FIXTURE.to_string(),
                trunk_branch: TRUNK.to_string(),
            },
            TRUNK.to_string(),
        ),
        (
            StackRejection::LandHeadsOutsideTrunk {
                remote: SUBMISSION_REMOTE_FIXTURE.to_string(),
                trunk_branch: TRUNK.to_string(),
                branches: vec![BRANCH_A.to_string()],
            },
            BRANCH_A.to_string(),
        ),
        (
            StackRejection::LandBindingMissing { branch_name: BRANCH_A.to_string() },
            BRANCH_A.to_string(),
        ),
        (
            StackRejection::ProviderBindingAmbiguous { branch_name: BRANCH_A.to_string() },
            BRANCH_A.to_string(),
        ),
        (
            StackRejection::ProviderBindingBaseMismatch {
                branch_name: BRANCH_A.to_string(),
                expected_base: BRANCH_B.to_string(),
                observed_base: BRANCH_C.to_string(),
            },
            BRANCH_B.to_string(),
        ),
        (
            StackRejection::StackProviderBindingPreviewStale { stack_id: STACK_ONE.to_string() },
            STACK_ONE.to_string(),
        ),
        (
            StackRejection::StackRecoveryPreviewStale { stack_id: STACK_ONE.to_string() },
            STACK_ONE.to_string(),
        ),
        (
            StackRejection::LandProviderUnsupported { provider: FOREIGN_TOOL.to_string() },
            FOREIGN_TOOL.to_string(),
        ),
        (
            StackRejection::LandPreviewStale { stack_id: STACK_ONE.to_string() },
            STACK_ONE.to_string(),
        ),
        (
            StackRejection::LandSourceRepositoryMismatch {
                branch_name: BRANCH_A.to_string(),
                number: CHANGE_REQUEST_ONE,
            },
            BRANCH_A.to_string(),
        ),
        (
            StackRejection::StackSubmissionBaseUnavailable { branch_name: BRANCH_A.to_string() },
            BRANCH_A.to_string(),
        ),
        (
            StackRejection::ReparentEdgeMismatch {
                stack_id: "stale-stack".to_string(),
                child_branch: BRANCH_A.to_string(),
            },
            BRANCH_A.to_string(),
        ),
        (StackRejection::StackSyncStale { stack_id: STACK_ONE.to_string() }, STACK_ONE.to_string()),
        (
            StackRejection::BranchTipMissing { branch_name: BRANCH_A.to_string() },
            BRANCH_A.to_string(),
        ),
        (
            StackRejection::ExpectedTipMismatch {
                branch_name: BRANCH_A.to_string(),
                expected_oid: oid(A_SEED),
                observed_oid: oid(NEW_A_SEED),
            },
            oid(NEW_A_SEED),
        ),
        (
            StackRejection::ForeignSchemaUnsupported {
                tool: FOREIGN_TOOL.to_string(),
                found: FOREIGN_VERSION.to_string(),
            },
            FOREIGN_VERSION.to_string(),
        ),
        (
            StackRejection::ForeignToolBusy { tool: FOREIGN_TOOL.to_string() },
            FOREIGN_TOOL.to_string(),
        ),
        (
            StackRejection::ForeignStateChanged { tool: FOREIGN_TOOL.to_string() },
            FOREIGN_TOOL.to_string(),
        ),
        (
            StackRejection::ForeignMembershipChoiceUnoffered {
                tool: FOREIGN_TOOL.to_string(),
                branch_name: BRANCH_A.to_string(),
            },
            BRANCH_A.to_string(),
        ),
        (
            StackRejection::ForeignMembershipChoiceDuplicated {
                tool: FOREIGN_TOOL.to_string(),
                branch_name: BRANCH_B.to_string(),
            },
            BRANCH_B.to_string(),
        ),
        (
            StackRejection::ForeignMembershipChoiceUnanswered {
                tool: FOREIGN_TOOL.to_string(),
                branch_name: BRANCH_C.to_string(),
            },
            BRANCH_C.to_string(),
        ),
        (
            StackRejection::JoinMergeGateClosed {
                branch_name: BRANCH_D.to_string(),
                unmerged_secondary_parents: vec![BRANCH_C.to_string()],
            },
            BRANCH_C.to_string(),
        ),
        (
            StackRejection::AncestryWalkBoundExceeded {
                descendant_oid: oid(D_SEED),
                max_commits: WALK_BOUND_FIXTURE,
            },
            oid(D_SEED),
        ),
        (
            StackRejection::TooManyLocalBranches { max: LOCAL_BRANCH_BOUND_FIXTURE },
            LOCAL_BRANCH_BOUND_FIXTURE.to_string(),
        ),
        (
            StackRejection::JoinRestackUnsupported { branch_name: BRANCH_D.to_string() },
            BRANCH_D.to_string(),
        ),
        (
            StackRejection::RestackMergeCommitUnsupported {
                branch_name: BRANCH_A.to_string(),
                commit_oid: oid(JOIN_MERGE_SEED),
                merged_branch: BRANCH_C.to_string(),
            },
            BRANCH_C.to_string(),
        ),
        (
            StackRejection::RestackExternalSecondaryUnresolved {
                branch_name: BRANCH_A.to_string(),
                commit_oid: oid(JOIN_MERGE_SEED),
                secondary_oid: oid(C_SEED),
            },
            oid(C_SEED),
        ),
        (
            StackRejection::RestackPreviewStale { stack_id: STACK_ONE.to_string() },
            STACK_ONE.to_string(),
        ),
        (
            StackRejection::CheckedOutBranchDirty {
                branch_name: BRANCH_A.to_string(),
                worktree_path: WORKTREE_PATH_FIXTURE.to_string(),
            },
            WORKTREE_PATH_FIXTURE.to_string(),
        ),
        (
            StackRejection::CheckedOutBranchStale {
                branch_name: BRANCH_A.to_string(),
                worktree_path: WORKTREE_PATH_FIXTURE.to_string(),
                head_oid: oid(A_SEED),
                stale_oid: oid(NEW_A_SEED),
            },
            oid(NEW_A_SEED),
        ),
        (
            StackRejection::CheckedOutBranchMissing {
                branch_name: BRANCH_A.to_string(),
                worktree_path: WORKTREE_PATH_FIXTURE.to_string(),
            },
            WORKTREE_PATH_FIXTURE.to_string(),
        ),
        (
            StackRejection::RestackCarriedBranchAdvanced {
                branch_name: BRANCH_A.to_string(),
                expected_oid: oid(A_SEED),
                new_commits: vec![oid(NEW_A_SEED)],
            },
            oid(NEW_A_SEED),
        ),
        (
            StackRejection::StackCheckoutRefreshMainWorktree {
                branch_name: BRANCH_A.to_string(),
                worktree_path: WORKTREE_PATH_FIXTURE.to_string(),
            },
            WORKTREE_PATH_FIXTURE.to_string(),
        ),
        (
            StackRejection::StackCheckoutRefreshNothingStale {
                operation_id: OPERATION_ID_FIXTURE.to_string(),
            },
            OPERATION_ID_FIXTURE.to_string(),
        ),
        (
            StackRejection::StackCheckoutRefreshUntrackedCollision {
                branch_name: BRANCH_A.to_string(),
                worktree_path: WORKTREE_PATH_FIXTURE.to_string(),
                untracked_path: "a/b/notes.txt".to_string(),
            },
            "a/b/notes.txt".to_string(),
        ),
        (
            StackRejection::RestackNodeNotPaused { branch_name: BRANCH_B.to_string() },
            BRANCH_B.to_string(),
        ),
        (
            StackRejection::RestackResolutionUnfinished {
                branch_name: BRANCH_B.to_string(),
                conflicted_paths: vec![CONFLICTED_PATH_FIXTURE.to_string()],
            },
            CONFLICTED_PATH_FIXTURE.to_string(),
        ),
        (
            StackRejection::RestackOperationFinished {
                operation_id: OPERATION_ID_FIXTURE.to_string(),
            },
            OPERATION_ID_FIXTURE.to_string(),
        ),
        (
            StackRejection::RestackPauseHeadMoved {
                branch_name: BRANCH_A.to_string(),
                expected_oid: oid(A_SEED),
                observed_oid: oid(NEW_A_SEED),
            },
            oid(NEW_A_SEED),
        ),
        (
            StackRejection::RestackBackupMissing {
                branch_name: BRANCH_A.to_string(),
                backup_ref: BACKUP_REF_FIXTURE.to_string(),
            },
            BACKUP_REF_FIXTURE.to_string(),
        ),
        (
            StackRejection::RestackBackupDiverged {
                backup_ref: BACKUP_REF_FIXTURE.to_string(),
                expected_oid: oid(B_SEED),
                observed_oid: oid(NEW_B_SEED),
            },
            oid(NEW_B_SEED),
        ),
        (
            StackRejection::ForkNotAncestorOfParentTip {
                fork_oid: oid(UNRELATED_SEED),
                parent_tip_oid: oid(A_SEED),
            },
            oid(UNRELATED_SEED),
        ),
        (
            StackRejection::ReparentSelfLoop { child_branch: BRANCH_C.to_string() },
            BRANCH_C.to_string(),
        ),
        (
            StackRejection::ReparentTargetBranchEmpty { child_branch: BRANCH_C.to_string() },
            BRANCH_C.to_string(),
        ),
        (
            StackRejection::ReparentRequiresMergedDetection { child_branch: BRANCH_C.to_string() },
            BRANCH_C.to_string(),
        ),
        (
            StackRejection::ReparentDetectionMismatch {
                child_branch: BRANCH_C.to_string(),
                parent_branch: BRANCH_B.to_string(),
            },
            BRANCH_B.to_string(),
        ),
        (
            StackRejection::ReparentRecordedParentTipUnverifiable {
                child_branch: BRANCH_C.to_string(),
                parent_branch: BRANCH_B.to_string(),
                recorded_tip_oid: oid(A_SEED),
            },
            oid(A_SEED),
        ),
        (
            StackRejection::ReparentParentBranchGoneUnmerged {
                child_branch: BRANCH_C.to_string(),
                parent_branch: BRANCH_B.to_string(),
                recorded_tip_oid: oid(A_SEED),
                upstream_branch: TRUNK.to_string(),
            },
            TRUNK.to_string(),
        ),
        (
            StackRejection::ObservedProviderItemsExceeded {
                count: OBSERVED_ITEMS_FIXTURE,
                max: STACK_MAX_NODES,
            },
            OBSERVED_ITEMS_FIXTURE.to_string(),
        ),
        (
            StackRejection::ObservedChangeRequestMissing {
                branch_name: BRANCH_B.to_string(),
                change_request_number: CHANGE_REQUEST_TWO,
            },
            BRANCH_B.to_string(),
        ),
        (
            StackRejection::ObservedProviderDuplicate {
                remote_repository_id: REMOTE_REPOSITORY_ONE.to_string(),
                number: CHANGE_REQUEST_ONE,
            },
            REMOTE_REPOSITORY_ONE.to_string(),
        ),
        (
            StackRejection::ObservedNativeStackRepositoryDuplicate {
                remote_repository_id: REMOTE_REPOSITORY_TWO.to_string(),
            },
            REMOTE_REPOSITORY_TWO.to_string(),
        ),
        (
            StackRejection::NativeStackCapabilityUnobserved {
                remote_repository_id: REMOTE_REPOSITORY_ONE.to_string(),
            },
            REMOTE_REPOSITORY_ONE.to_string(),
        ),
        (
            StackRejection::NativeChainCrossesRepositories { branch_name: BRANCH_C.to_string() },
            BRANCH_C.to_string(),
        ),
        (
            StackRejection::NativeChainOverrideIneligible {
                fork_branch: BRANCH_A.to_string(),
                native_child_branch: BRANCH_C.to_string(),
            },
            BRANCH_C.to_string(),
        ),
        (
            StackRejection::StackNavigationMarkersCorrupted { branch_name: BRANCH_A.to_string() },
            BRANCH_A.to_string(),
        ),
        (
            StackRejection::StackNavigationBodyTooLarge {
                branch_name: BRANCH_A.to_string(),
                size: NAV_BODY_SIZE_FIXTURE,
                max: NAV_BODY_MAX_FIXTURE,
            },
            NAV_BODY_SIZE_FIXTURE.to_string(),
        ),
        (
            StackRejection::StackNavigationBranchNameUnrenderable {
                branch_name: INVALID_BRANCH_NAME.to_string(),
            },
            INVALID_BRANCH_NAME.to_string(),
        ),
        (
            StackRejection::StackNavigationPositionOutOfRange {
                branch_name: BRANCH_A.to_string(),
                index: NAV_POSITION_INDEX_FIXTURE,
                count: NAV_POSITION_COUNT_FIXTURE,
            },
            NAV_POSITION_INDEX_FIXTURE.to_string(),
        ),
        (
            StackRejection::StackNavigationJoinWithoutSecondaryParents {
                branch_name: BRANCH_D.to_string(),
            },
            BRANCH_D.to_string(),
        ),
        (
            StackRejection::RepositoryIdentityMismatch {
                command: "create_stack".to_string(),
                expected: REPOSITORY_ONE.to_string(),
                actual: REPOSITORY_TWO.to_string(),
            },
            REPOSITORY_TWO.to_string(),
        ),
        (
            StackRejection::StackAlreadyExists {
                command: "create_stack".to_string(),
                stack_id: STACK_ONE.to_string(),
            },
            STACK_ONE.to_string(),
        ),
        (
            StackRejection::IncompleteOperationsBlockWrite { stack_id: STACK_ONE.to_string() },
            STACK_ONE.to_string(),
        ),
        (
            StackRejection::IncompleteOperationsBlockDelete { stack_id: STACK_TWO.to_string() },
            STACK_TWO.to_string(),
        ),
        (
            StackRejection::ReparentTargetBranchInvalid {
                child_branch: BRANCH_A.to_string(),
                upstream_branch: BRANCH_D.to_string(),
            },
            BRANCH_D.to_string(),
        ),
        (
            StackRejection::ReparentTargetBranchNotFound {
                child_branch: BRANCH_A.to_string(),
                upstream_branch: BRANCH_D.to_string(),
            },
            BRANCH_D.to_string(),
        ),
        (
            StackRejection::RestackCancelled { operation_id: OPERATION_ID_FIXTURE.to_string() },
            OPERATION_ID_FIXTURE.to_string(),
        ),
        (
            StackRejection::JoinGateBranchUnknown { branch_name: GHOST_BRANCH.to_string() },
            GHOST_BRANCH.to_string(),
        ),
        (
            StackRejection::RestackRestoreOperationUnfinished {
                operation_id: OPERATION_ID_FIXTURE.to_string(),
            },
            OPERATION_ID_FIXTURE.to_string(),
        ),
        (
            StackRejection::RestackRestorePointMissing {
                branch_name: BRANCH_A.to_string(),
                restore_ref: RESTORE_REF_FIXTURE.to_string(),
            },
            RESTORE_REF_FIXTURE.to_string(),
        ),
        (
            StackRejection::RestackRestoreTipDiverged {
                branch_name: BRANCH_A.to_string(),
                restacked_oid: oid(A_SEED),
                observed_oid: oid(NEW_A_SEED),
            },
            oid(NEW_A_SEED),
        ),
        (
            StackRejection::RestackRestoreStackChanged {
                stack_id: STACK_ONE.to_string(),
                changed_branches: vec![BRANCH_B.to_string()],
            },
            BRANCH_B.to_string(),
        ),
        (
            StackRejection::RestackRestoreOperationInFlight {
                stack_id: STACK_ONE.to_string(),
                operation_id: SIBLING_OPERATION_ID_FIXTURE.to_string(),
            },
            SIBLING_OPERATION_ID_FIXTURE.to_string(),
        ),
        (
            StackRejection::RestackRestoreOperationMismatch {
                operation_id: OPERATION_ID_FIXTURE.to_string(),
            },
            OPERATION_ID_FIXTURE.to_string(),
        ),
        (
            StackRejection::RestackRestoreBranchMissing {
                branch_name: BRANCH_A.to_string(),
                ref_name: BRANCH_REF_FIXTURE.to_string(),
            },
            BRANCH_REF_FIXTURE.to_string(),
        ),
        (
            StackRejection::RestackSyntheticAnchorBoundExceeded {
                branch_name: BRANCH_A.to_string(),
                descendant_oid: oid(D_SEED),
                max_commits: WALK_BOUND_FIXTURE,
            },
            WALK_BOUND_FIXTURE.to_string(),
        ),
    ];
    let mut reasons: Vec<StackRejection> = Vec::new();
    for (reason, subject) in contract_only {
        let rendered = Error::Stack { reason: reason.clone() }.to_string();
        assert!(rendered.contains(&subject), "'{rendered}' must name '{subject}'");
        reasons.push(reason);
    }

    let engine_stacks = [
        stack(vec![node(BRANCH_A, A_SEED); STACK_MAX_NODES + 1], Vec::new()),
        stack(
            vec![node(BRANCH_A, A_SEED)],
            vec![edge(BRANCH_A, TRUNK, TRUNK_SEED, true); STACK_MAX_EDGES + 1],
        ),
        stack(vec![node(BRANCH_A, A_SEED), node(BRANCH_A, A_SEED)], Vec::new()),
        stack(vec![node(TRUNK, A_SEED)], Vec::new()),
        stack(vec![node(BRANCH_A, A_SEED)], vec![edge(GHOST_BRANCH, TRUNK, TRUNK_SEED, true)]),
        stack(vec![node(BRANCH_A, A_SEED)], vec![edge(BRANCH_A, GHOST_BRANCH, TRUNK_SEED, true)]),
        stack(
            vec![node(BRANCH_A, A_SEED)],
            vec![edge(BRANCH_A, TRUNK, TRUNK_SEED, true), edge(BRANCH_A, TRUNK, TRUNK_SEED, false)],
        ),
        stack(vec![node(BRANCH_A, A_SEED)], Vec::new()),
        diamond_stack(vec![
            edge(BRANCH_D, BRANCH_B, B_SEED, false),
            edge(BRANCH_D, BRANCH_C, C_SEED, false),
        ]),
        diamond_stack(vec![
            edge(BRANCH_D, BRANCH_B, B_SEED, true),
            edge(BRANCH_D, BRANCH_C, C_SEED, true),
        ]),
        stack(
            vec![node(BRANCH_A, A_SEED), node(BRANCH_B, B_SEED)],
            vec![edge(BRANCH_A, BRANCH_B, B_SEED, true), edge(BRANCH_B, BRANCH_A, A_SEED, true)],
        ),
        diamond_stack(vec![
            edge(BRANCH_D, BRANCH_B, B_SEED, true),
            edge(BRANCH_D, BRANCH_C, UNRELATED_SEED, false),
        ]),
        versioned_diamond(FUTURE_SCHEMA_VERSION),
        stack_of(BLANK_STACK_ID, REPOSITORY_ONE, vec![node(BRANCH_A, A_SEED)], Vec::new()),
        overridden_diamond(vec![chain_override(GHOST_BRANCH, BRANCH_B)]),
        overridden_diamond(vec![chain_override(BRANCH_B, BRANCH_C)]),
        overridden_diamond(vec![
            chain_override(BRANCH_A, BRANCH_B),
            chain_override(BRANCH_A, BRANCH_C),
        ]),
        bound_diamond([
            binding("", CHANGE_REQUEST_ONE),
            binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_TWO),
        ]),
        bound_diamond([
            binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_ONE),
            binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_ONE),
        ]),
    ];
    for candidate in &engine_stacks {
        reasons.push(rejection_of(candidate));
    }
    let submission = submission_rejections();
    assert_eq!(submission.len(), 3);
    reasons.extend(submission);
    let shared = [
        stack_of(STACK_ONE, REPOSITORY_ONE, vec![node(BRANCH_A, A_SEED)], Vec::new()),
        stack_of(STACK_TWO, REPOSITORY_ONE, vec![node(BRANCH_A, A_SEED)], Vec::new()),
    ];
    reasons.push(rejection(
        validate_stack_membership(&shared).expect_err("a shared branch must be rejected"),
    ));
    reasons.push(rejection(
        stack_navigation_view(&validated_diamond(), BRANCH_D, &[], &open_gate())
            .expect_err("navigation still requires observed tips"),
    ));

    let ordinals: BTreeSet<usize> = reasons.iter().map(rejection_ordinal).collect();
    assert_eq!(EXECUTOR_OWNED_VARIANTS.len(), 2);
    let executor_owned: BTreeSet<usize> =
        EXECUTOR_OWNED_VARIANTS.iter().map(|(_, ordinal)| *ordinal).collect();
    assert_eq!(executor_owned.len(), EXECUTOR_OWNED_VARIANTS.len());
    assert!(ordinals.is_disjoint(&executor_owned));
    assert!(!reasons.is_empty(), "every fixture must produce a rejection");
    assert_eq!(ordinals.len(), reasons.len(), "each fixture must reach a distinct variant");
    assert_eq!(
        ordinals.len() + executor_owned.len(),
        stack_rejection_variant_count(),
        "reached: {ordinals:?}, executor-owned: {executor_owned:?}"
    );
}

#[test]
fn stack_from_another_schema_version_is_rejected() {
    let candidates =
        [versioned_diamond(PREVIOUS_SCHEMA_VERSION), versioned_diamond(FUTURE_SCHEMA_VERSION)];
    let rejected_versions: Vec<u32> = candidates
        .iter()
        .filter_map(|candidate| match rejection_of(candidate) {
            StackRejection::SchemaVersionUnsupported { found, supported: STACK_SCHEMA_VERSION } => {
                Some(found)
            }
            _ => None,
        })
        .collect();
    assert_eq!(rejected_versions, [PREVIOUS_SCHEMA_VERSION, FUTURE_SCHEMA_VERSION]);
    let current = validate_stack(&versioned_diamond(STACK_SCHEMA_VERSION), &ancestry())
        .expect("the current schema version must validate");
    assert_eq!(current.stack().schema_version, STACK_SCHEMA_VERSION);
}

#[test]
fn native_chain_overrides_naming_real_forks_validate() {
    let overrides = vec![chain_override(BRANCH_A, BRANCH_B), chain_override(TRUNK, BRANCH_A)];
    let validated = validate_stack(&overridden_diamond(overrides.clone()), &ancestry())
        .expect("overrides naming declared forks must validate");
    let kept: Vec<(&str, &str)> = validated
        .stack()
        .native_chain_overrides
        .iter()
        .map(|kept| (kept.fork_branch.as_str(), kept.native_child_branch.as_str()))
        .collect();
    assert_eq!(kept, [(BRANCH_A, BRANCH_B), (TRUNK, BRANCH_A)]);
    assert_eq!(validated.stack().native_chain_overrides, overrides);
}

#[test]
fn native_chain_overrides_that_do_not_match_the_graph_are_rejected() {
    let reached: Vec<StackRejection> = [
        overridden_diamond(vec![chain_override(GHOST_BRANCH, BRANCH_B)]),
        overridden_diamond(vec![chain_override(BRANCH_B, BRANCH_C)]),
        overridden_diamond(vec![chain_override(BRANCH_A, GHOST_BRANCH)]),
        overridden_diamond(vec![chain_override(BRANCH_C, BRANCH_D)]),
        overridden_diamond(vec![
            chain_override(BRANCH_A, BRANCH_B),
            chain_override(BRANCH_A, BRANCH_C),
        ]),
    ]
    .iter()
    .map(rejection_of)
    .collect();
    assert_eq!(
        reached,
        [
            StackRejection::OverrideForkUnknown { fork_branch: GHOST_BRANCH.to_string() },
            StackRejection::OverrideChildNotForked {
                fork_branch: BRANCH_B.to_string(),
                native_child_branch: BRANCH_C.to_string(),
            },
            StackRejection::OverrideChildNotForked {
                fork_branch: BRANCH_A.to_string(),
                native_child_branch: GHOST_BRANCH.to_string(),
            },
            StackRejection::OverrideChildNotForked {
                fork_branch: BRANCH_C.to_string(),
                native_child_branch: BRANCH_D.to_string(),
            },
            StackRejection::DuplicateOverride { fork_branch: BRANCH_A.to_string() },
        ]
    );
}

#[test]
fn blank_stack_id_is_rejected() {
    let candidate = stack_of(
        BLANK_STACK_ID,
        REPOSITORY_ONE,
        vec![node(BRANCH_A, A_SEED)],
        vec![edge(BRANCH_A, TRUNK, TRUNK_SEED, true)],
    );
    assert_eq!(rejection_of(&candidate), StackRejection::StackIdEmpty);
}

#[test]
fn provider_bindings_are_validated_as_untrusted_input() {
    let accepted = validate_stack(
        &bound_diamond([
            binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_ONE),
            binding(REMOTE_REPOSITORY_TWO, CHANGE_REQUEST_ONE),
        ]),
        &ancestry(),
    )
    .expect("one number in two remote repositories must validate");
    let bound: Vec<&str> = accepted
        .ordered_nodes()
        .iter()
        .filter(|node| node.provider_binding.is_some())
        .map(|node| node.branch_name.as_str())
        .collect();
    assert_eq!(bound, [BRANCH_B, BRANCH_C]);

    let mut blank_account = binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_ONE);
    blank_account.account_id = String::new();
    let mut blank_source = binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_ONE);
    blank_source.source_repository_id = Some(" ".to_string());
    let reached: Vec<StackRejection> = [
        bound_diamond([blank_account, binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_TWO)]),
        bound_diamond([blank_source, binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_TWO)]),
        bound_diamond([
            binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_ONE),
            binding(REMOTE_REPOSITORY_ONE, 0),
        ]),
        bound_diamond([
            binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_ONE),
            binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_ONE),
        ]),
    ]
    .iter()
    .map(rejection_of)
    .collect();
    assert_eq!(reached.len(), 4);
    assert_eq!(
        reached,
        [
            StackRejection::ProviderBindingIncomplete { branch_name: BRANCH_B.to_string() },
            StackRejection::ProviderBindingIncomplete { branch_name: BRANCH_B.to_string() },
            StackRejection::ProviderBindingIncomplete { branch_name: BRANCH_C.to_string() },
            StackRejection::DuplicateChangeRequest {
                change_request_number: CHANGE_REQUEST_ONE,
                branch_name: BRANCH_C.to_string(),
                other_branch_name: BRANCH_B.to_string(),
            },
        ]
    );

    let mut malformed_head = binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_ONE);
    malformed_head.last_seen_head_oid = MALFORMED_OID.to_string();
    let mut invalid_target = binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_ONE);
    invalid_target.target_branch = INVALID_BRANCH_NAME.to_string();
    let validation_failures: Vec<String> = [malformed_head, invalid_target]
        .into_iter()
        .map(|invalid| {
            let candidate =
                bound_diamond([invalid, binding(REMOTE_REPOSITORY_ONE, CHANGE_REQUEST_TWO)]);
            match validate_stack(&candidate, &ancestry()) {
                Err(Error::Validation { reason }) => reason,
                other => panic!("expected a validation failure: {other:?}"),
            }
        })
        .collect();
    assert_eq!(validation_failures.len(), 2);
    assert!(validation_failures[0].contains(MALFORMED_OID), "{validation_failures:?}");
    assert!(validation_failures[1].contains(INVALID_BRANCH_NAME), "{validation_failures:?}");
}
