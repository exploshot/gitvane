use std::collections::BTreeMap;

use shared_errors::{Error, StackRejection};
use shared_types::{
    ObservedBranchTip, StackEdge, StackNavigationJoin, StackNavigationLink,
    StackNavigationPosition, StackNavigationView, compare_names,
};

use crate::stack_graph::{JoinMergeGate, ValidatedStack, join_gate_query, observed_tip};

const POSITION_OUT_OF_RANGE_REASON: &str =
    "stack navigation position does not fit the wire contract";

pub fn stack_navigation_view<G: JoinMergeGate + ?Sized>(
    validated: &ValidatedStack,
    branch_name: &str,
    observed: &[ObservedBranchTip],
    join_gate: &G,
) -> Result<StackNavigationView, Error> {
    let stack = validated.stack();
    let nodes = validated.ordered_nodes();
    let ordinal =
        nodes.iter().position(|node| node.branch_name == branch_name).ok_or_else(|| {
            Error::Stack {
                reason: StackRejection::JoinGateBranchUnknown {
                    branch_name: branch_name.to_string(),
                },
            }
        })?;
    let change_requests: BTreeMap<&str, u64> = nodes
        .iter()
        .filter_map(|node| {
            node.provider_binding
                .as_ref()
                .map(|binding| (node.branch_name.as_str(), binding.change_request_number))
        })
        .collect();
    let link = |name: &str| StackNavigationLink {
        branch_name: name.to_string(),
        change_request_number: change_requests.get(name).copied(),
    };
    let parents = linked_branches(
        stack
            .edges
            .iter()
            .filter(|edge| edge.child_branch == branch_name && edge.primary)
            .filter(|edge| edge.parent_branch != stack.trunk_branch)
            .map(|edge| edge.parent_branch.as_str()),
        &link,
    );
    let children = linked_branches(
        stack
            .edges
            .iter()
            .filter(|edge| edge.parent_branch == branch_name)
            .map(|edge| edge.child_branch.as_str()),
        &link,
    );
    let secondary_edges: Vec<&StackEdge> = stack
        .edges
        .iter()
        .filter(|edge| edge.child_branch == branch_name && !edge.primary)
        .collect();
    let join = if secondary_edges.is_empty() {
        None
    } else {
        Some(StackNavigationJoin {
            secondary_parents: linked_branches(
                secondary_edges.iter().map(|edge| edge.parent_branch.as_str()),
                &link,
            ),
            gate_open: join_gate_is_open(
                validated,
                branch_name,
                &secondary_edges,
                observed,
                join_gate,
            )?,
        })
    };
    Ok(StackNavigationView {
        stack_id: stack.id.clone(),
        branch_name: branch_name.to_string(),
        position: StackNavigationPosition {
            index: wire_position(ordinal + 1)?,
            count: wire_position(nodes.len())?,
        },
        parents,
        children,
        join,
    })
}

fn join_gate_is_open<G: JoinMergeGate + ?Sized>(
    validated: &ValidatedStack,
    branch_name: &str,
    secondary_edges: &[&StackEdge],
    observed: &[ObservedBranchTip],
    join_gate: &G,
) -> Result<bool, Error> {
    let observed_by_name: BTreeMap<&str, &str> = observed
        .iter()
        .map(|tip| (tip.branch_name.as_str(), tip.current_tip_oid.as_str()))
        .collect();
    let query = join_gate_query(branch_name, secondary_edges, &observed_by_name)?;
    let trunk_tip = observed_tip(&observed_by_name, &validated.stack().trunk_branch)?;
    let blocked = join_gate.blocked_joins(std::slice::from_ref(&query), trunk_tip)?;
    Ok(blocked.iter().all(|join| join.unmerged_secondary_parents.is_empty()))
}

fn linked_branches<'a>(
    branch_names: impl Iterator<Item = &'a str>,
    link: &impl Fn(&str) -> StackNavigationLink,
) -> Vec<StackNavigationLink> {
    let mut links: Vec<StackNavigationLink> = branch_names.map(link).collect();
    links.sort_by(|left, right| compare_names(&left.branch_name, &right.branch_name));
    links
}

fn wire_position(value: usize) -> Result<u32, Error> {
    u32::try_from(value)
        .map_err(|_| Error::Validation { reason: POSITION_OUT_OF_RANGE_REASON.to_string() })
}
