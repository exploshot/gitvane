use std::collections::{BTreeMap, BTreeSet};

use git_engine::{
    BlockedJoin, CommitAncestry, JoinGateQuery, JoinMergeGate, STACK_MAX_NODES, ValidatedStack,
    reconcile_stack, validate_stack, validate_stack_membership,
};
use shared_errors::{Error, StackRejection};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    ObservedBranchTip, STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNativeChainOverride,
    StackNode, StackNodeOutcome, StackProvenance, StackProviderBinding,
};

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
const REPOSITORY_ONE: &str = "directory:1:1";
const ACCOUNT_ID: &str = "account-1";
const REMOTE_REPOSITORY_ONE: &str = "remote-1";
const REMOTE_REPOSITORY_TWO: &str = "remote-2";
const CHANGE_REQUEST_ONE: u64 = 7;
const CHANGE_REQUEST_TWO: u64 = 8;
const INVALID_BRANCH_NAME: &str = "stack..invalid";
const MALFORMED_OID: &str = "not-an-object-id";
const PREVIOUS_SCHEMA_VERSION: u32 = 1;
const FUTURE_SCHEMA_VERSION: u32 = 99;
const OID_HEX_LEN: usize = 40;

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

fn rejection_of(candidate: &Stack) -> StackRejection {
    rejection(validate_stack(candidate, &ancestry()).expect_err("the stack must be rejected"))
}

fn order_of(validated: &ValidatedStack) -> Vec<&str> {
    validated.ordered_nodes().iter().map(|node| node.branch_name.as_str()).collect()
}

fn position(order: &[&str], branch_name: &str) -> usize {
    order.iter().position(|name| *name == branch_name).expect("branch must be ordered")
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

fn validated_diamond() -> ValidatedStack {
    validate_stack(&diamond_stack(diamond_join_edges()), &ancestry())
        .expect("the diamond fixture must validate")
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
