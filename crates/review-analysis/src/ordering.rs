use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, Result};
use shared_types::{
    REVIEW_SIGNALS, ReviewBranch, ReviewChangeKind, ReviewNodeId, ReviewNodeRanking,
    ReviewOrderReason, ReviewOrderRuleTable, ReviewPriority, ReviewRelationKind, ReviewRole,
    ReviewScoreComponent, ReviewSignal, ReviewSignalValue,
};

use crate::graph::RelationGraph;
use crate::titles::branch_explanation;

const CHANGED_LINE_BUCKET: u64 = 25;
const MAX_CHANGE_KIND_RANK: i64 = 6;
const PATH_AFFINITY_FALLBACK_KIND: ReviewRelationKind = ReviewRelationKind::SiblingPath;

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

pub(crate) fn kind_order(value: ReviewChangeKind) -> u8 {
    match value {
        ReviewChangeKind::Runtime => 0,
        ReviewChangeKind::Type => 1,
        ReviewChangeKind::Config => 2,
        ReviewChangeKind::Dependency => 3,
        ReviewChangeKind::Test => 4,
        ReviewChangeKind::Storybook => 5,
        ReviewChangeKind::Docs => 6,
        ReviewChangeKind::Imports => 7,
        ReviewChangeKind::Formatting => 8,
        ReviewChangeKind::Snapshot => 9,
        ReviewChangeKind::Generated => 10,
    }
}

fn signal_weight(table: &ReviewOrderRuleTable, signal: ReviewSignal) -> Result<i64> {
    table
        .signal_weights
        .iter()
        .find(|entry| entry.signal == signal)
        .map(|entry| entry.weight)
        .ok_or_else(|| invalid("review order rule table omits a signal weight"))
}

fn raw_value(graph: &RelationGraph, index: usize, signal: ReviewSignal) -> Result<i64> {
    let node =
        graph.nodes.get(index).ok_or_else(|| invalid("review ranking node is unavailable"))?;
    let role =
        *graph.roles.get(index).ok_or_else(|| invalid("review ranking role is unavailable"))?;
    let out_edges = graph
        .out_edges
        .get(index)
        .ok_or_else(|| invalid("review ranking adjacency is unavailable"))?;
    let shared = graph
        .shared_symbols
        .get(index)
        .ok_or_else(|| invalid("review ranking symbol evidence is unavailable"))?;
    let value = match signal {
        ReviewSignal::DefinesChangedSymbol => i64::from(!shared.is_empty()),
        ReviewSignal::PublicSurface => i64::from(node.public_surface),
        ReviewSignal::FanOut => {
            let targets = out_edges
                .iter()
                .filter(|edge| edge.kind != PATH_AFFINITY_FALLBACK_KIND)
                .map(|edge| edge.target)
                .collect::<BTreeSet<_>>();
            i64::try_from(targets.len())
                .map_err(|_| invalid("review ranking fan out overflowed"))?
                .min(ReviewSignal::FanOut.maximum_raw_value())
        }
        ReviewSignal::ChangeKindRank => {
            MAX_CHANGE_KIND_RANK - i64::from(kind_order(node.change_kind)).min(MAX_CHANGE_KIND_RANK)
        }
        ReviewSignal::ChangedLineBucket => {
            let buckets = node
                .changed_lines
                .saturating_add(CHANGED_LINE_BUCKET - 1)
                .saturating_div(CHANGED_LINE_BUCKET);
            i64::try_from(buckets)
                .map_err(|_| invalid("review ranking changed line bucket overflowed"))?
                .min(ReviewSignal::ChangedLineBucket.maximum_raw_value())
        }
        ReviewSignal::IsolatedNode => i64::from(role == ReviewRole::Isolated),
        ReviewSignal::TestOnly => i64::from(matches!(
            node.change_kind,
            ReviewChangeKind::Test | ReviewChangeKind::Storybook
        )),
        ReviewSignal::FormattingOnly => i64::from(node.change_kind == ReviewChangeKind::Formatting),
        ReviewSignal::GeneratedOrLockfile => i64::from(matches!(
            node.change_kind,
            ReviewChangeKind::Generated | ReviewChangeKind::Snapshot | ReviewChangeKind::Dependency
        )),
    };
    Ok(value.clamp(0, signal.maximum_raw_value()))
}

pub(crate) fn score_node(
    graph: &RelationGraph,
    index: usize,
    table: &ReviewOrderRuleTable,
) -> Result<(i64, Vec<ReviewScoreComponent>)> {
    let mut score = 0i64;
    let mut breakdown = Vec::with_capacity(REVIEW_SIGNALS.len());
    for signal in REVIEW_SIGNALS {
        let weight = signal_weight(table, signal)?;
        let value = raw_value(graph, index, signal)?;
        let contribution = value
            .checked_mul(weight)
            .ok_or_else(|| invalid("review ranking contribution overflowed"))?;
        score = score
            .checked_add(contribution)
            .ok_or_else(|| invalid("review ranking score overflowed"))?;
        breakdown.push(ReviewScoreComponent {
            signal,
            value: ReviewSignalValue::Available { raw_value: value },
            weight,
            contribution,
        });
    }
    Ok((score, breakdown))
}

pub(crate) fn priority_for(score: i64, table: &ReviewOrderRuleTable) -> ReviewPriority {
    if score >= table.primary_score_floor {
        return ReviewPriority::Primary;
    }
    if score >= table.secondary_score_floor {
        return ReviewPriority::Secondary;
    }
    ReviewPriority::Skim
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct OrderKey {
    hotspot: Reverse<Option<u32>>,
    role_rank: u32,
    score: Reverse<i64>,
    weighted_out: Reverse<i64>,
    path: String,
    section_index: Option<usize>,
    node_id: ReviewNodeId,
}

fn order_key(
    graph: &RelationGraph,
    index: usize,
    score: i64,
    hotspot_scores: &BTreeMap<String, u32>,
) -> Result<OrderKey> {
    let node =
        graph.nodes.get(index).ok_or_else(|| invalid("review ordering node is unavailable"))?;
    let role =
        *graph.roles.get(index).ok_or_else(|| invalid("review ordering role is unavailable"))?;
    let out_edges = graph
        .out_edges
        .get(index)
        .ok_or_else(|| invalid("review ordering adjacency is unavailable"))?;
    let weighted_out = out_edges.iter().try_fold(0i64, |total, edge| {
        total.checked_add(edge.weight).ok_or_else(|| invalid("review ordering degree overflowed"))
    })?;
    Ok(OrderKey {
        hotspot: Reverse(hotspot_scores.get(&node.path).copied()),
        role_rank: role.rank(),
        score: Reverse(score),
        weighted_out: Reverse(weighted_out),
        path: node.path.clone(),
        section_index: node.section_index,
        node_id: node.node_id.clone(),
    })
}

pub(crate) struct OrderedNode {
    pub index: usize,
    pub reason: ReviewOrderReason,
    pub parent: Option<usize>,
    pub parent_kind: Option<ReviewRelationKind>,
}

fn cyclic_nodes(graph: &RelationGraph, remaining: &BTreeSet<usize>) -> Result<BTreeSet<usize>> {
    let mut visited = BTreeSet::new();
    let mut finished = Vec::with_capacity(remaining.len());
    for start in remaining.iter().copied() {
        if visited.contains(&start) {
            continue;
        }
        let mut pending = vec![(start, false)];
        while let Some((index, expanded)) = pending.pop() {
            if expanded {
                finished.push(index);
                continue;
            }
            if !visited.insert(index) {
                continue;
            }
            pending.push((index, true));
            let edges = graph
                .out_edges
                .get(index)
                .ok_or_else(|| invalid("review ordering adjacency is unavailable"))?;
            for edge in edges.iter().rev() {
                if remaining.contains(&edge.target) && !visited.contains(&edge.target) {
                    pending.push((edge.target, false));
                }
            }
        }
    }
    visited.clear();
    let mut cyclic = BTreeSet::new();
    for start in finished.into_iter().rev() {
        if !visited.insert(start) {
            continue;
        }
        let mut component = vec![start];
        let mut pending = vec![start];
        while let Some(index) = pending.pop() {
            let edges = graph
                .in_edges
                .get(index)
                .ok_or_else(|| invalid("review ordering adjacency is unavailable"))?;
            for edge in edges {
                if remaining.contains(&edge.target) && visited.insert(edge.target) {
                    component.push(edge.target);
                    pending.push(edge.target);
                }
            }
        }
        let self_loop = component.len() == 1
            && graph
                .out_edges
                .get(start)
                .ok_or_else(|| invalid("review ordering adjacency is unavailable"))?
                .iter()
                .any(|edge| edge.target == start);
        if component.len() > 1 || self_loop {
            cyclic.extend(component);
        }
    }
    Ok(cyclic)
}

fn dependency_reason(
    graph: &RelationGraph,
    index: usize,
    placed_rank: &BTreeMap<usize, usize>,
) -> Result<Option<(ReviewRelationKind, ReviewNodeId, usize, i64)>> {
    let in_edges = graph
        .in_edges
        .get(index)
        .ok_or_else(|| invalid("review ordering adjacency is unavailable"))?;
    let mut best: Option<(ReviewRelationKind, ReviewNodeId, usize, i64)> = None;
    for edge in in_edges {
        if !placed_rank.contains_key(&edge.target) {
            continue;
        }
        let source = graph
            .nodes
            .get(edge.target)
            .ok_or_else(|| invalid("review ordering node is unavailable"))?;
        let candidate = (edge.kind, source.node_id.clone(), edge.target, edge.weight);
        best = Some(match best {
            Some(current) if current.3 >= candidate.3 => current,
            Some(_) | None => candidate,
        });
    }
    Ok(best)
}

pub(crate) fn order_group(
    graph: &RelationGraph,
    members: &[usize],
    scores: &BTreeMap<usize, i64>,
    hotspot_scores: &BTreeMap<String, u32>,
) -> Result<Vec<OrderedNode>> {
    let group = members.iter().copied().collect::<BTreeSet<_>>();
    if group.len() != members.len() {
        return Err(invalid("review ordering group repeats a node"));
    }
    let mut keys = BTreeMap::new();
    for index in &group {
        let score =
            *scores.get(index).ok_or_else(|| invalid("review ordering score is unavailable"))?;
        keys.insert(*index, order_key(graph, *index, score, hotspot_scores)?);
    }
    let mut indegree = BTreeMap::new();
    for index in &group {
        let in_edges = graph
            .in_edges
            .get(*index)
            .ok_or_else(|| invalid("review ordering adjacency is unavailable"))?;
        let pending = in_edges.iter().filter(|edge| group.contains(&edge.target)).count();
        indegree.insert(*index, pending);
    }
    let mut remaining = group.clone();
    let mut ready: BTreeSet<(OrderKey, usize)> = BTreeSet::new();
    for index in &group {
        if indegree.get(index).copied() == Some(0) {
            let key =
                keys.get(index).ok_or_else(|| invalid("review ordering key is unavailable"))?;
            ready.insert((key.clone(), *index));
        }
    }
    let mut placed_rank: BTreeMap<usize, usize> = BTreeMap::new();
    let mut ordered = Vec::with_capacity(group.len());
    while !remaining.is_empty() {
        let (next, broken) = match ready.iter().next().cloned() {
            Some(picked) => {
                ready.remove(&picked);
                (picked.1, false)
            }
            None => {
                let cycle_nodes = cyclic_nodes(graph, &remaining)?;
                let mut blocked = Vec::with_capacity(cycle_nodes.len());
                for index in cycle_nodes {
                    let in_edges = graph
                        .in_edges
                        .get(index)
                        .ok_or_else(|| invalid("review ordering adjacency is unavailable"))?;
                    let weight = in_edges
                        .iter()
                        .filter(|edge| remaining.contains(&edge.target))
                        .map(|edge| edge.weight)
                        .min()
                        .ok_or_else(|| invalid("review ordering cycle has no blocking relation"))?;
                    let key = keys
                        .get(&index)
                        .ok_or_else(|| invalid("review ordering key is unavailable"))?;
                    blocked.push((weight, key.clone(), index));
                }
                blocked.sort();
                let index = blocked
                    .first()
                    .map(|(_, _, index)| *index)
                    .ok_or_else(|| invalid("review ordering group is empty"))?;
                (index, true)
            }
        };
        let dependency = dependency_reason(graph, next, &placed_rank)?;
        let reason = match (&dependency, broken) {
            (Some((kind, node_id, _, _)), false) => ReviewOrderReason::FollowsDependency {
                relation_kind: *kind,
                node_id: node_id.clone(),
            },
            (_, true) => {
                let blocking = graph
                    .in_edges
                    .get(next)
                    .and_then(|edges| {
                        edges
                            .iter()
                            .filter(|edge| remaining.contains(&edge.target))
                            .min_by_key(|edge| (edge.weight, edge.target))
                            .copied()
                    })
                    .ok_or_else(|| invalid("review ordering cycle has no blocking relation"))?;
                let source = graph
                    .nodes
                    .get(blocking.target)
                    .ok_or_else(|| invalid("review ordering node is unavailable"))?;
                ReviewOrderReason::CycleBroken {
                    relation_kind: blocking.kind,
                    node_id: source.node_id.clone(),
                }
            }
            (None, false) => {
                let shared = graph
                    .shared_symbols
                    .get(next)
                    .ok_or_else(|| invalid("review ordering symbol evidence is unavailable"))?;
                let role = *graph
                    .roles
                    .get(next)
                    .ok_or_else(|| invalid("review ordering role is unavailable"))?;
                match shared.iter().next() {
                    Some((symbol, dependent_count)) if *dependent_count > 0 => {
                        ReviewOrderReason::DefinesSharedSymbol {
                            symbol: symbol.clone(),
                            dependent_count: *dependent_count,
                        }
                    }
                    _ if role != ReviewRole::Isolated => ReviewOrderReason::RoleRank { role },
                    _ => ReviewOrderReason::NoRelationEvidence,
                }
            }
        };
        let parent = dependency.as_ref().map(|(_, _, index, _)| *index);
        let parent_kind = dependency.as_ref().map(|(kind, _, _, _)| *kind);
        placed_rank.insert(next, ordered.len());
        ordered.push(OrderedNode { index: next, reason, parent, parent_kind });
        remaining.remove(&next);
        let out_edges = graph
            .out_edges
            .get(next)
            .ok_or_else(|| invalid("review ordering adjacency is unavailable"))?;
        for edge in out_edges {
            if let Some(pending) = indegree.get_mut(&edge.target) {
                let reaches_zero = *pending == 1;
                *pending = pending.saturating_sub(1);
                if reaches_zero && remaining.contains(&edge.target) {
                    let key = keys
                        .get(&edge.target)
                        .ok_or_else(|| invalid("review ordering key is unavailable"))?;
                    ready.insert((key.clone(), edge.target));
                }
            }
        }
    }
    Ok(ordered)
}

pub(crate) fn ranking_for(
    role: ReviewRole,
    order_rank: u32,
    order_reason: ReviewOrderReason,
    score: i64,
    score_breakdown: Vec<ReviewScoreComponent>,
) -> ReviewNodeRanking {
    ReviewNodeRanking { role, order_rank, order_reason, score, score_breakdown }
}

pub(crate) fn branches_for(
    graph: &RelationGraph,
    ordered: &[OrderedNode],
    ids: &BTreeMap<usize, String>,
) -> Result<Vec<ReviewBranch>> {
    let rank_of = ordered
        .iter()
        .enumerate()
        .map(|(rank, node)| (node.index, rank))
        .collect::<BTreeMap<_, _>>();
    let mut orders: BTreeMap<usize, u32> = BTreeMap::new();
    let mut branches = Vec::new();
    for (rank, node) in ordered.iter().enumerate() {
        if rank == 0 {
            continue;
        }
        let dependency_rank = node
            .parent
            .and_then(|parent| rank_of.get(&parent).copied())
            .filter(|parent_rank| *parent_rank < rank);
        let parent_rank = match dependency_rank {
            Some(parent_rank) => parent_rank,
            None => rank
                .checked_sub(1)
                .ok_or_else(|| invalid("review tree child has no predecessor"))?,
        };
        let parent =
            ordered.get(parent_rank).ok_or_else(|| invalid("review tree parent is unavailable"))?;
        let counter = orders.entry(parent_rank).or_insert(0);
        let order = *counter;
        *counter = counter.checked_add(1).ok_or_else(|| invalid("review tree order overflowed"))?;
        let kind = match dependency_rank == Some(parent_rank) {
            true => node.parent_kind,
            false => None,
        };
        let parent_id = ids
            .get(&parent.index)
            .ok_or_else(|| invalid("review tree parent id is unavailable"))?
            .clone();
        let child_id = ids
            .get(&node.index)
            .ok_or_else(|| invalid("review tree child id is unavailable"))?
            .clone();
        branches.push(ReviewBranch {
            parent_id,
            child_id,
            order,
            explanation: branch_explanation(graph, node.index, parent.index, kind)?,
        });
    }
    Ok(branches)
}
