use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, Result};
use shared_types::{
    REVIEW_SIGNALS, ReviewBranch, ReviewChangeKind, ReviewNodeId, ReviewNodeRanking,
    ReviewOrderReason, ReviewOrderRuleTable, ReviewPriority, ReviewRelationKind, ReviewRole,
    ReviewScoreComponent, ReviewSignal, ReviewSignalValue,
};

use crate::graph::{Edge, RelationGraph};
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

#[derive(Debug, Clone, Copy)]
struct LocalEdge {
    node: usize,
    kind: ReviewRelationKind,
    weight: i64,
}

struct LocalGraph {
    nodes: Vec<usize>,
    incoming: Vec<Vec<LocalEdge>>,
    outgoing: Vec<Vec<LocalEdge>>,
}

fn at<T>(items: &[T], position: usize) -> Result<&T> {
    items.get(position).ok_or_else(|| invalid("review ordering node is unavailable"))
}

fn at_mut<T>(items: &mut [T], position: usize) -> Result<&mut T> {
    items.get_mut(position).ok_or_else(|| invalid("review ordering node is unavailable"))
}

impl LocalGraph {
    fn restrict(graph: &RelationGraph, members: &[usize]) -> Result<Self> {
        let mut nodes = members.to_vec();
        nodes.sort_unstable();
        nodes.dedup();
        if nodes.len() != members.len() {
            return Err(invalid("review ordering group repeats a node"));
        }
        let incoming = Self::edges(&graph.in_edges, &nodes)?;
        let outgoing = Self::edges(&graph.out_edges, &nodes)?;
        Ok(Self { nodes, incoming, outgoing })
    }

    fn edges(adjacency: &[BTreeSet<Edge>], nodes: &[usize]) -> Result<Vec<Vec<LocalEdge>>> {
        nodes
            .iter()
            .map(|index| -> Result<Vec<LocalEdge>> {
                let edges = adjacency
                    .get(*index)
                    .ok_or_else(|| invalid("review ordering adjacency is unavailable"))?;
                Ok(edges
                    .iter()
                    .filter_map(|edge| {
                        let node = nodes.binary_search(&edge.target).ok()?;
                        Some(LocalEdge { node, kind: edge.kind, weight: edge.weight })
                    })
                    .collect())
            })
            .collect()
    }

    fn node_id(&self, graph: &RelationGraph, node: usize) -> Result<ReviewNodeId> {
        Ok(graph.facts(*at(&self.nodes, node)?)?.node_id.clone())
    }

    fn blocking(&self, placed: &[bool], node: usize) -> Result<LocalEdge> {
        let mut best: Option<LocalEdge> = None;
        for edge in at(&self.incoming, node)? {
            if !*at(placed, edge.node)?
                && best
                    .is_none_or(|current| (edge.weight, edge.node) < (current.weight, current.node))
            {
                best = Some(*edge);
            }
        }
        best.ok_or_else(|| invalid("review ordering cycle has no blocking relation"))
    }

    fn dependency(&self, placed: &[bool], node: usize) -> Result<Option<LocalEdge>> {
        let mut best: Option<LocalEdge> = None;
        for edge in at(&self.incoming, node)? {
            if *at(placed, edge.node)? && best.is_none_or(|current| edge.weight > current.weight) {
                best = Some(*edge);
            }
        }
        Ok(best)
    }

    fn strong_components(
        &self,
        roots: &[usize],
        in_scope: impl Fn(usize) -> bool,
    ) -> Result<Vec<Vec<usize>>> {
        let mut visited = vec![false; self.nodes.len()];
        let mut finished = Vec::with_capacity(roots.len());
        for start in roots.iter().copied().filter(|node| in_scope(*node)) {
            let mut pending = vec![(start, false)];
            while let Some((node, expanded)) = pending.pop() {
                if expanded {
                    finished.push(node);
                    continue;
                }
                let seen = at_mut(&mut visited, node)?;
                if *seen {
                    continue;
                }
                *seen = true;
                pending.push((node, true));
                for edge in at(&self.outgoing, node)?.iter().rev() {
                    if in_scope(edge.node) && !*at(&visited, edge.node)? {
                        pending.push((edge.node, false));
                    }
                }
            }
        }
        visited.fill(false);
        let mut components = Vec::new();
        for start in finished.into_iter().rev() {
            let seen = at_mut(&mut visited, start)?;
            if *seen {
                continue;
            }
            *seen = true;
            let mut component = vec![start];
            let mut pending = vec![start];
            while let Some(node) = pending.pop() {
                for edge in at(&self.incoming, node)? {
                    let seen = at_mut(&mut visited, edge.node)?;
                    if in_scope(edge.node) && !*seen {
                        *seen = true;
                        component.push(edge.node);
                        pending.push(edge.node);
                    }
                }
            }
            let looped = at(&self.outgoing, start)?.iter().any(|edge| edge.node == start);
            if component.len() > 1 || looped {
                components.push(component);
            }
        }
        Ok(components)
    }
}

struct Cycles<'k> {
    component: Vec<Option<usize>>,
    members: Vec<Vec<usize>>,
    weight: Vec<i64>,
    candidates: BTreeSet<(i64, &'k OrderKey, usize)>,
}

impl<'k> Cycles<'k> {
    fn detect(local: &LocalGraph, keys: &'k [OrderKey]) -> Result<Self> {
        let count = local.nodes.len();
        let mut cycles = Self {
            component: vec![None; count],
            members: Vec::new(),
            weight: vec![0; count],
            candidates: BTreeSet::new(),
        };
        let placed = vec![false; count];
        let roots = (0..count).collect::<Vec<_>>();
        for component in local.strong_components(&roots, |_| true)? {
            cycles.register(local, keys, &placed, component)?;
        }
        Ok(cycles)
    }

    fn register(
        &mut self,
        local: &LocalGraph,
        keys: &'k [OrderKey],
        placed: &[bool],
        nodes: Vec<usize>,
    ) -> Result<()> {
        let id = self.members.len();
        for node in &nodes {
            let weight = local.blocking(placed, *node)?.weight;
            *at_mut(&mut self.component, *node)? = Some(id);
            *at_mut(&mut self.weight, *node)? = weight;
            self.candidates.insert((weight, at(keys, *node)?, *node));
        }
        self.members.push(nodes);
        Ok(())
    }

    fn first(&self) -> Result<usize> {
        self.candidates
            .first()
            .map(|(_, _, node)| *node)
            .ok_or_else(|| invalid("review ordering group is empty"))
    }

    fn place(
        &mut self,
        local: &LocalGraph,
        keys: &'k [OrderKey],
        placed: &[bool],
        node: usize,
    ) -> Result<()> {
        if let Some(id) = *at(&self.component, node)? {
            let nodes = std::mem::take(at_mut(&mut self.members, id)?);
            for member in &nodes {
                self.candidates.remove(&(*at(&self.weight, *member)?, at(keys, *member)?, *member));
            }
            let split = local.strong_components(&nodes, |member| {
                member != node && self.component.get(member) == Some(&Some(id))
            })?;
            for member in &nodes {
                *at_mut(&mut self.component, *member)? = None;
            }
            for component in split {
                self.register(local, keys, placed, component)?;
            }
        }
        for edge in at(&local.outgoing, node)? {
            if at(&self.component, edge.node)?.is_none() {
                continue;
            }
            let previous = *at(&self.weight, edge.node)?;
            let weight = local.blocking(placed, edge.node)?.weight;
            if weight != previous {
                let key = at(keys, edge.node)?;
                self.candidates.remove(&(previous, key, edge.node));
                self.candidates.insert((weight, key, edge.node));
                *at_mut(&mut self.weight, edge.node)? = weight;
            }
        }
        Ok(())
    }
}

pub(crate) fn order_group(
    graph: &RelationGraph,
    members: &[usize],
    scores: &BTreeMap<usize, i64>,
    hotspot_scores: &BTreeMap<String, u32>,
) -> Result<Vec<OrderedNode>> {
    let local = LocalGraph::restrict(graph, members)?;
    let mut keys = Vec::with_capacity(local.nodes.len());
    for index in &local.nodes {
        let score =
            *scores.get(index).ok_or_else(|| invalid("review ordering score is unavailable"))?;
        keys.push(order_key(graph, *index, score, hotspot_scores)?);
    }
    let mut indegree = local.incoming.iter().map(Vec::len).collect::<Vec<_>>();
    let mut placed = vec![false; local.nodes.len()];
    let mut ready = BTreeSet::new();
    for (node, key) in keys.iter().enumerate() {
        if *at(&indegree, node)? == 0 {
            ready.insert((key, node));
        }
    }
    let mut cycles = Cycles::detect(&local, &keys)?;
    let mut ordered = Vec::with_capacity(local.nodes.len());
    while ordered.len() < local.nodes.len() {
        let (next, broken) = match ready.pop_first() {
            Some((_, node)) => (node, false),
            None => (cycles.first()?, true),
        };
        let index = *at(&local.nodes, next)?;
        let dependency = local.dependency(&placed, next)?;
        let reason = match (dependency, broken) {
            (Some(edge), false) => ReviewOrderReason::FollowsDependency {
                relation_kind: edge.kind,
                node_id: local.node_id(graph, edge.node)?,
            },
            (_, true) => {
                let blocking = local.blocking(&placed, next)?;
                ReviewOrderReason::CycleBroken {
                    relation_kind: blocking.kind,
                    node_id: local.node_id(graph, blocking.node)?,
                }
            }
            (None, false) => {
                let shared = graph.symbols(index)?;
                let role = graph.role(index)?;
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
        let parent = dependency.map(|edge| at(&local.nodes, edge.node).copied()).transpose()?;
        let parent_kind = dependency.map(|edge| edge.kind);
        *at_mut(&mut placed, next)? = true;
        ordered.push(OrderedNode { index, reason, parent, parent_kind });
        for edge in at(&local.outgoing, next)? {
            let pending = at_mut(&mut indegree, edge.node)?;
            let reaches_zero = *pending == 1;
            *pending = pending.saturating_sub(1);
            if reaches_zero && !*at(&placed, edge.node)? {
                ready.insert((at(&keys, edge.node)?, edge.node));
            }
        }
        cycles.place(&local, &keys, &placed, next)?;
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
