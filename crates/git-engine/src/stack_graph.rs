use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, StackRejection};
use shared_types::{
    ObservedBranchTip, STACK_SCHEMA_VERSION, Stack, StackEdge, StackNode, StackNodeOutcome,
    StackReconciliation,
};

use crate::validation::{local_branch_name_is_valid, validated_oid};

const INVALID_SUBTREE_ROOT: &str = "subtree root is not a stack member";

pub const STACK_MAX_NODES: usize = 256;
pub const STACK_MAX_EDGES: usize = 1024;

pub trait CommitAncestry {
    fn is_ancestor(&self, candidate_oid: &str, descendant_oid: &str) -> Result<bool, Error>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinSecondaryParent {
    pub branch_name: String,
    pub tip_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinGateQuery {
    pub branch_name: String,
    pub secondary_parents: Vec<JoinSecondaryParent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedJoin {
    pub branch_name: String,
    pub unmerged_secondary_parents: Vec<String>,
}

pub trait JoinMergeGate {
    fn blocked_joins(
        &self,
        queries: &[JoinGateQuery],
        trunk_tip_oid: &str,
    ) -> Result<Vec<BlockedJoin>, Error>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedStack {
    stack: Stack,
    ordered_nodes: Vec<StackNode>,
}

impl ValidatedStack {
    pub fn stack(&self) -> &Stack {
        &self.stack
    }

    pub fn ordered_nodes(&self) -> &[StackNode] {
        &self.ordered_nodes
    }

    pub(crate) fn with_edges(mut self, edges: Vec<StackEdge>) -> Self {
        self.stack.edges = edges;
        self
    }

    pub(crate) fn with_ordered_nodes(mut self) -> Self {
        self.stack.nodes = self.ordered_nodes.clone();
        self
    }
}

pub fn stack_subtree_branches(
    validated: &ValidatedStack,
    root_branch: Option<&str>,
) -> Result<BTreeSet<String>, Error> {
    let Some(root) = root_branch else {
        return Ok(validated.ordered_nodes().iter().map(|node| node.branch_name.clone()).collect());
    };
    if !validated.ordered_nodes().iter().any(|node| node.branch_name == root) {
        return Err(Error::Validation { reason: INVALID_SUBTREE_ROOT.to_string() });
    }
    let mut branches = BTreeSet::from([root.to_string()]);
    for node in validated.ordered_nodes() {
        if validated.stack().edges.iter().any(|edge| {
            edge.primary
                && edge.child_branch == node.branch_name
                && branches.contains(&edge.parent_branch)
        }) {
            branches.insert(node.branch_name.clone());
        }
    }
    Ok(branches)
}

struct ChildParents<'a> {
    node: &'a StackNode,
    parents: Vec<&'a StackEdge>,
}

type ParentsByChild<'a> = BTreeMap<&'a str, ChildParents<'a>>;

pub fn validate_stack<A: CommitAncestry + ?Sized>(
    stack: &Stack,
    ancestry: &A,
) -> Result<ValidatedStack, Error> {
    if stack.schema_version != STACK_SCHEMA_VERSION {
        return Err(rejected(StackRejection::SchemaVersionUnsupported {
            found: stack.schema_version,
            supported: STACK_SCHEMA_VERSION,
        }));
    }
    if stack.id.as_str().trim().is_empty() {
        return Err(rejected(StackRejection::StackIdEmpty));
    }
    if stack.nodes.len() > STACK_MAX_NODES {
        return Err(rejected(StackRejection::TooManyNodes {
            count: stack.nodes.len(),
            max: STACK_MAX_NODES,
        }));
    }
    if stack.edges.len() > STACK_MAX_EDGES {
        return Err(rejected(StackRejection::TooManyEdges {
            count: stack.edges.len(),
            max: STACK_MAX_EDGES,
        }));
    }
    validated_branch_name(&stack.trunk_branch)?;

    let nodes_by_name = indexed_nodes(stack)?;
    validate_provider_bindings(stack)?;
    let parents_by_child = indexed_edges(stack, &nodes_by_name)?;
    validate_primary_parents(&nodes_by_name, &parents_by_child)?;
    validate_native_chain_overrides(stack, &nodes_by_name, &parents_by_child)?;
    let ordered_nodes = acyclic_order(&parents_by_child)?;

    for entry in parents_by_child.values() {
        for edge in &entry.parents {
            if !ancestry.is_ancestor(&edge.fork_oid, &entry.node.tip_oid)? {
                return Err(rejected(StackRejection::EdgeForkNotAncestor {
                    branch_name: edge.child_branch.clone(),
                    parent_branch: edge.parent_branch.clone(),
                    fork_oid: edge.fork_oid.clone(),
                }));
            }
        }
    }

    Ok(ValidatedStack { stack: stack.clone(), ordered_nodes })
}

pub fn validate_stack_membership(stacks: &[Stack]) -> Result<(), Error> {
    let mut owner_by_branch: BTreeMap<(&str, &str), &str> = BTreeMap::new();
    for stack in stacks {
        for node in &stack.nodes {
            let key = (stack.repository_identity.as_str(), node.branch_name.as_str());
            match owner_by_branch.get(&key).copied() {
                Some(owner) if owner != stack.id.as_str() => {
                    return Err(rejected(StackRejection::BranchInTwoStacks {
                        branch_name: node.branch_name.clone(),
                        stack_id: owner.to_string(),
                        other_stack_id: stack.id.as_str().to_string(),
                    }));
                }
                Some(_) => {}
                None => {
                    owner_by_branch.insert(key, stack.id.as_str());
                }
            }
        }
    }
    Ok(())
}

pub fn reconcile_stack<G: JoinMergeGate + ?Sized>(
    validated: &ValidatedStack,
    observed: &[ObservedBranchTip],
    join_gate: &G,
) -> Result<Vec<StackReconciliation>, Error> {
    let observed_by_name: BTreeMap<&str, &str> = observed
        .iter()
        .map(|tip| (tip.branch_name.as_str(), tip.current_tip_oid.as_str()))
        .collect();
    let mut edges: Vec<&StackEdge> = validated.stack.edges.iter().collect();
    edges.sort_by(|left, right| left.parent_branch.cmp(&right.parent_branch));
    let missing_trunk = !observed_by_name.contains_key(validated.stack.trunk_branch.as_str());
    let orphaned: BTreeSet<&str> = validated
        .ordered_nodes
        .iter()
        .filter(|node| {
            missing_trunk
                || !observed_by_name.contains_key(node.branch_name.as_str())
                || edges.iter().any(|edge| {
                    edge.child_branch == node.branch_name
                        && !observed_by_name.contains_key(edge.parent_branch.as_str())
                })
        })
        .map(|node| node.branch_name.as_str())
        .collect();
    let mut blocked = unmerged_joins(validated, &observed_by_name, &edges, &orphaned, join_gate)?;

    let mut reconciliations = Vec::with_capacity(validated.ordered_nodes.len());
    for node in &validated.ordered_nodes {
        if orphaned.contains(node.branch_name.as_str()) {
            reconciliations.push(StackReconciliation {
                branch_name: node.branch_name.clone(),
                outcome: StackNodeOutcome::Orphaned,
            });
            continue;
        }
        let tip_moved = observed_tip(&observed_by_name, &node.branch_name)? != node.tip_oid;
        let mut moved_parents: Vec<String> = Vec::new();
        for edge in edges.iter().filter(|edge| edge.child_branch == node.branch_name) {
            if observed_tip(&observed_by_name, &edge.parent_branch)? != edge.fork_oid {
                moved_parents.push(edge.parent_branch.clone());
            }
        }
        let outcome = match blocked.remove(node.branch_name.as_str()) {
            Some(unmerged_secondary_parents) => {
                StackNodeOutcome::JoinBlocked { unmerged_secondary_parents }
            }
            None => match (moved_parents.is_empty(), tip_moved) {
                (true, false) => StackNodeOutcome::InSync,
                (false, false) => StackNodeOutcome::ParentMoved { moved_parents },
                (true, true) => StackNodeOutcome::TipMovedExternally,
                (false, true) => {
                    StackNodeOutcome::ParentMovedAndTipMovedExternally { moved_parents }
                }
            },
        };
        reconciliations
            .push(StackReconciliation { branch_name: node.branch_name.clone(), outcome });
    }
    Ok(reconciliations)
}

pub(crate) fn join_gate_query(
    branch_name: &str,
    secondary_edges: &[&StackEdge],
    observed_by_name: &BTreeMap<&str, &str>,
) -> Result<JoinGateQuery, Error> {
    let secondary_parents = secondary_edges
        .iter()
        .map(|edge| {
            Ok(JoinSecondaryParent {
                branch_name: edge.parent_branch.clone(),
                tip_oid: observed_tip(observed_by_name, &edge.parent_branch)?.to_string(),
            })
        })
        .collect::<Result<Vec<JoinSecondaryParent>, Error>>()?;
    Ok(JoinGateQuery { branch_name: branch_name.to_string(), secondary_parents })
}

fn unmerged_joins<G: JoinMergeGate + ?Sized>(
    validated: &ValidatedStack,
    observed_by_name: &BTreeMap<&str, &str>,
    edges: &[&StackEdge],
    orphaned: &BTreeSet<&str>,
    join_gate: &G,
) -> Result<BTreeMap<String, Vec<String>>, Error> {
    let mut queries: Vec<JoinGateQuery> = Vec::new();
    for node in &validated.ordered_nodes {
        if orphaned.contains(node.branch_name.as_str()) {
            continue;
        }
        let secondary_edges: Vec<&StackEdge> = edges
            .iter()
            .copied()
            .filter(|edge| edge.child_branch == node.branch_name && !edge.primary)
            .collect();
        if secondary_edges.is_empty() {
            continue;
        }
        queries.push(join_gate_query(&node.branch_name, &secondary_edges, observed_by_name)?);
    }
    if queries.is_empty() {
        return Ok(BTreeMap::new());
    }
    let trunk_tip = observed_tip(observed_by_name, &validated.stack.trunk_branch)?;
    Ok(join_gate
        .blocked_joins(&queries, trunk_tip)?
        .into_iter()
        .filter(|blocked| !blocked.unmerged_secondary_parents.is_empty())
        .map(|blocked| (blocked.branch_name, blocked.unmerged_secondary_parents))
        .collect())
}

pub(crate) fn observed_tip<'a>(
    observed_by_name: &BTreeMap<&str, &'a str>,
    branch_name: &str,
) -> Result<&'a str, Error> {
    observed_by_name.get(branch_name).copied().ok_or_else(|| {
        rejected(StackRejection::ObservedTipMissing { branch_name: branch_name.to_string() })
    })
}

fn indexed_nodes(stack: &Stack) -> Result<BTreeMap<&str, &StackNode>, Error> {
    let mut nodes_by_name: BTreeMap<&str, &StackNode> = BTreeMap::new();
    for node in &stack.nodes {
        validated_branch_name(&node.branch_name)?;
        validated_oid(&node.tip_oid)?;
        if node.branch_name == stack.trunk_branch {
            return Err(rejected(StackRejection::TrunkListedAsNode {
                branch_name: node.branch_name.clone(),
            }));
        }
        if nodes_by_name.insert(node.branch_name.as_str(), node).is_some() {
            return Err(rejected(StackRejection::DuplicateBranchName {
                branch_name: node.branch_name.clone(),
            }));
        }
    }
    Ok(nodes_by_name)
}

fn validate_provider_bindings(stack: &Stack) -> Result<(), Error> {
    let mut branch_by_change_request: BTreeMap<(&str, u64), &str> = BTreeMap::new();
    let bound_nodes = stack
        .nodes
        .iter()
        .filter_map(|node| node.provider_binding.as_ref().map(|binding| (node, binding)));
    for (node, binding) in bound_nodes {
        let incomplete = binding.account_id.trim().is_empty()
            || binding.remote_repository_id.trim().is_empty()
            || binding
                .source_repository_id
                .as_ref()
                .is_some_and(|repository_id| repository_id.trim().is_empty())
            || binding.change_request_number == 0;
        if incomplete {
            return Err(rejected(StackRejection::ProviderBindingIncomplete {
                branch_name: node.branch_name.clone(),
            }));
        }
        validated_oid(&binding.last_seen_head_oid)?;
        validated_branch_name(&binding.target_branch)?;
        let key = (binding.remote_repository_id.as_str(), binding.change_request_number);
        if let Some(other_branch_name) =
            branch_by_change_request.insert(key, node.branch_name.as_str())
        {
            return Err(rejected(StackRejection::DuplicateChangeRequest {
                change_request_number: binding.change_request_number,
                branch_name: other_branch_name.to_string(),
                other_branch_name: node.branch_name.clone(),
            }));
        }
    }
    Ok(())
}

fn indexed_edges<'a>(
    stack: &'a Stack,
    nodes_by_name: &BTreeMap<&str, &'a StackNode>,
) -> Result<ParentsByChild<'a>, Error> {
    let mut parents_by_child: ParentsByChild<'a> = BTreeMap::new();
    let mut seen_edges: BTreeSet<(&str, &str)> = BTreeSet::new();
    for edge in &stack.edges {
        validated_oid(&edge.fork_oid)?;
        let Some(child) = nodes_by_name.get(edge.child_branch.as_str()).copied() else {
            return Err(rejected(StackRejection::EdgeChildUnknown {
                branch_name: edge.child_branch.clone(),
            }));
        };
        let parent_is_known = edge.parent_branch == stack.trunk_branch
            || nodes_by_name.contains_key(edge.parent_branch.as_str());
        if !parent_is_known {
            return Err(rejected(StackRejection::DanglingParent {
                branch_name: edge.child_branch.clone(),
                parent_branch: edge.parent_branch.clone(),
            }));
        }
        if !seen_edges.insert((edge.child_branch.as_str(), edge.parent_branch.as_str())) {
            return Err(rejected(StackRejection::DuplicateEdge {
                branch_name: edge.child_branch.clone(),
                parent_branch: edge.parent_branch.clone(),
            }));
        }
        parents_by_child
            .entry(child.branch_name.as_str())
            .or_insert_with(|| ChildParents { node: child, parents: Vec::new() })
            .parents
            .push(edge);
    }
    for entry in parents_by_child.values_mut() {
        entry.parents.sort_by(|left, right| left.parent_branch.cmp(&right.parent_branch));
    }
    Ok(parents_by_child)
}

fn validate_primary_parents(
    nodes_by_name: &BTreeMap<&str, &StackNode>,
    parents_by_child: &ParentsByChild<'_>,
) -> Result<(), Error> {
    for branch_name in nodes_by_name.keys() {
        let Some(entry) = parents_by_child.get(branch_name) else {
            return Err(rejected(StackRejection::ParentlessNode {
                branch_name: branch_name.to_string(),
            }));
        };
        let primary_parents: Vec<String> = entry
            .parents
            .iter()
            .filter(|edge| edge.primary)
            .map(|edge| edge.parent_branch.clone())
            .collect();
        match primary_parents.len() {
            0 => {
                return Err(rejected(StackRejection::PrimaryParentMissing {
                    branch_name: branch_name.to_string(),
                    parent_count: entry.parents.len(),
                }));
            }
            1 => {}
            _ => {
                return Err(rejected(StackRejection::MultiplePrimaryParents {
                    branch_name: branch_name.to_string(),
                    primary_parents,
                }));
            }
        }
    }
    Ok(())
}

fn validate_native_chain_overrides(
    stack: &Stack,
    nodes_by_name: &BTreeMap<&str, &StackNode>,
    parents_by_child: &ParentsByChild<'_>,
) -> Result<(), Error> {
    let mut overridden_forks: BTreeSet<&str> = BTreeSet::new();
    for chain_override in &stack.native_chain_overrides {
        let fork_branch = chain_override.fork_branch.as_str();
        let fork_is_known =
            fork_branch == stack.trunk_branch || nodes_by_name.contains_key(fork_branch);
        if !fork_is_known {
            return Err(rejected(StackRejection::OverrideForkUnknown {
                fork_branch: chain_override.fork_branch.clone(),
            }));
        }
        let child_is_forked = parents_by_child
            .get(chain_override.native_child_branch.as_str())
            .is_some_and(|entry| {
                entry.parents.iter().any(|edge| edge.primary && edge.parent_branch == fork_branch)
            });
        if !child_is_forked {
            return Err(rejected(StackRejection::OverrideChildNotForked {
                fork_branch: chain_override.fork_branch.clone(),
                native_child_branch: chain_override.native_child_branch.clone(),
            }));
        }
        if !overridden_forks.insert(fork_branch) {
            return Err(rejected(StackRejection::DuplicateOverride {
                fork_branch: chain_override.fork_branch.clone(),
            }));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VisitColour {
    InProgress { depth: usize },
    Finished,
}

fn acyclic_order(parents_by_child: &ParentsByChild<'_>) -> Result<Vec<StackNode>, Error> {
    let mut colours: BTreeMap<&str, VisitColour> = BTreeMap::new();
    let mut ordered: Vec<StackNode> = Vec::with_capacity(parents_by_child.len());
    for (start, start_entry) in parents_by_child {
        if colours.contains_key(start) {
            continue;
        }
        let mut frames: Vec<(&str, &ChildParents<'_>, usize)> = vec![(*start, start_entry, 0)];
        colours.insert(*start, VisitColour::InProgress { depth: 0 });
        while let Some((current, entry, cursor)) = frames.pop() {
            let Some(edge) = entry.parents.get(cursor) else {
                colours.insert(current, VisitColour::Finished);
                ordered.push(entry.node.clone());
                continue;
            };
            frames.push((current, entry, cursor + 1));
            let parent = edge.parent_branch.as_str();
            let Some(parent_entry) = parents_by_child.get(parent) else {
                continue;
            };
            match colours.get(parent).copied() {
                Some(VisitColour::InProgress { depth }) => {
                    let cycle =
                        frames.iter().skip(depth).map(|(node, _, _)| node.to_string()).collect();
                    return Err(rejected(StackRejection::CycleDetected { cycle }));
                }
                Some(VisitColour::Finished) => {}
                None => {
                    colours.insert(parent, VisitColour::InProgress { depth: frames.len() });
                    frames.push((parent, parent_entry, 0));
                }
            }
        }
    }
    Ok(ordered)
}

pub fn validated_branch_name(name: &str) -> Result<(), Error> {
    match local_branch_name_is_valid(name) {
        Ok(true) => Ok(()),
        Ok(false) => Err(Error::Validation { reason: format!("branch name '{name}' is invalid") }),
        Err(err) => Err(Error::Validation {
            reason: format!("branch name '{name}' could not be validated: {err}"),
        }),
    }
}

pub(crate) fn rejected(reason: StackRejection) -> Error {
    Error::Stack { reason }
}
