use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, ProgrammeRejection, Result};
use shared_types::programme::{
    ProgrammeAnalysis, ProgrammeBlockingCycle, ProgrammeBoardGroup, ProgrammeBucket,
    ProgrammeCiStatus, ProgrammeCriticalPath, ProgrammeDependency, ProgrammeDependencyKind,
    ProgrammeGraphSnapshot, ProgrammePr, ProgrammePrSource, ProgrammePrStatus, ProgrammeQuestion,
    ProgrammeQuestionState, ProgrammeRankReason, ProgrammeRankedPr, ProgrammeRepositoryState,
    ProgrammeSnapshot, ProgrammeUnavailableRepository, ProgrammeVerifyOutcome,
};

const TOP_FIVE: usize = 5;
const REASON_KEY_LIMIT: usize = 3;
const COST_SAME_REPOSITORY_AND_GROUP: u8 = 0;
const COST_SAME_GROUP: u8 = 1;
const COST_SAME_REPOSITORY: u8 = 2;
const COST_OTHER: u8 = 3;
const PROVIDER_IDENTITY: u8 = 0;
const LOCAL_IDENTITY: u8 = 1;

fn rejected(reason: ProgrammeRejection) -> Error {
    Error::Programme { reason }
}

fn stable_identity(pr: &ProgrammePr) -> (u8, &str, &str, &str) {
    match &pr.source {
        ProgrammePrSource::Provider { identity } => (
            PROVIDER_IDENTITY,
            &identity.provider_account_id,
            &identity.repository_remote_id,
            &identity.remote_pull_request_id,
        ),
        ProgrammePrSource::Local { branch_ref } => {
            (LOCAL_IDENTITY, &pr.repository_id, branch_ref, &pr.id)
        }
    }
}

fn edge_order(
    edge: &ProgrammeDependency,
) -> (&str, &str, ProgrammeDependencyKind, bool, Option<&str>, &str) {
    (
        &edge.from_pr_id,
        &edge.to_pr_id,
        edge.kind,
        edge.evidence.is_none(),
        edge.evidence.as_deref(),
        &edge.id,
    )
}

struct Graph<'a> {
    prs: &'a [ProgrammePr],
    edges: Vec<ProgrammeDependency>,
    outgoing: Vec<Vec<usize>>,
    incoming: Vec<Vec<usize>>,
    index: BTreeMap<&'a str, usize>,
}

impl<'a> Graph<'a> {
    fn new(snapshot: &'a ProgrammeSnapshot) -> Result<Self> {
        let mut group_ids = BTreeSet::new();
        for group in &snapshot.groups {
            if !group_ids.insert(group.id.as_str()) {
                return Err(rejected(ProgrammeRejection::DuplicateGroup {
                    group_id: group.id.clone(),
                }));
            }
        }
        let mut index = BTreeMap::new();
        for (position, pr) in snapshot.prs.iter().enumerate() {
            if pr.estimated_minutes.is_some_and(|minutes| minutes < 0) {
                return Err(rejected(ProgrammeRejection::InvalidEstimatedMinutes {
                    pr_id: pr.id.clone(),
                }));
            }
            if index.insert(pr.id.as_str(), position).is_some() {
                return Err(rejected(ProgrammeRejection::DuplicatePr { pr_id: pr.id.clone() }));
            }
            if !group_ids.contains(pr.group_id.as_str()) {
                return Err(rejected(ProgrammeRejection::UnknownGroup {
                    pr_id: pr.id.clone(),
                    group_id: pr.group_id.clone(),
                }));
            }
        }
        let mut edges = snapshot.dependencies.clone();
        edges.sort_by(|left, right| edge_order(left).cmp(&edge_order(right)));
        edges.dedup_by(|left, right| {
            left.from_pr_id == right.from_pr_id
                && left.to_pr_id == right.to_pr_id
                && left.kind == right.kind
        });
        let mut edge_ids = BTreeSet::new();
        let mut outgoing = vec![Vec::new(); snapshot.prs.len()];
        let mut incoming = vec![Vec::new(); snapshot.prs.len()];
        for (edge_index, edge) in edges.iter().enumerate() {
            if edge.id.is_empty() || !edge_ids.insert(edge.id.as_str()) {
                return Err(rejected(ProgrammeRejection::DuplicateDependencyId {
                    edge_id: edge.id.clone(),
                }));
            }
            let from = index.get(edge.from_pr_id.as_str()).copied().ok_or_else(|| {
                rejected(ProgrammeRejection::UnknownEndpoint { pr_id: edge.from_pr_id.clone() })
            })?;
            let to = index.get(edge.to_pr_id.as_str()).copied().ok_or_else(|| {
                rejected(ProgrammeRejection::UnknownEndpoint { pr_id: edge.to_pr_id.clone() })
            })?;
            if from == to {
                return Err(rejected(ProgrammeRejection::SelfEdge {
                    pr_id: edge.from_pr_id.clone(),
                }));
            }
            if edge.kind == ProgrammeDependencyKind::Stack {
                let parent = &snapshot.prs[from];
                let child = &snapshot.prs[to];
                if parent.repository_id != child.repository_id {
                    return Err(rejected(ProgrammeRejection::CrossRepositoryStack {
                        from_pr_id: parent.id.clone(),
                        to_pr_id: child.id.clone(),
                    }));
                }
                if parent.stack_id.is_none()
                    || parent.stack_id != child.stack_id
                    || !matches!((parent.stack_position, child.stack_position), (Some(a), Some(b)) if a < b)
                {
                    return Err(rejected(ProgrammeRejection::InvalidStackRelation {
                        from_pr_id: parent.id.clone(),
                        to_pr_id: child.id.clone(),
                    }));
                }
            }
            if edge.kind != ProgrammeDependencyKind::Relates {
                outgoing[from].push(edge_index);
                incoming[to].push(edge_index);
            }
        }
        Ok(Self { prs: &snapshot.prs, edges, outgoing, incoming, index })
    }

    fn to(&self, edge_index: usize) -> usize {
        self.index[self.edges[edge_index].to_pr_id.as_str()]
    }

    fn from(&self, edge_index: usize) -> usize {
        self.index[self.edges[edge_index].from_pr_id.as_str()]
    }

    fn topological_order(&self) -> Vec<usize> {
        let mut indegree: Vec<usize> = self.incoming.iter().map(Vec::len).collect();
        let mut ready = BTreeSet::new();
        for (index, degree) in indegree.iter().enumerate() {
            if *degree == 0 {
                ready.insert((self.prs[index].id.as_str(), index));
            }
        }
        let mut order = Vec::with_capacity(self.prs.len());
        while let Some((_, index)) = ready.pop_first() {
            order.push(index);
            for edge_index in &self.outgoing[index] {
                let next = self.to(*edge_index);
                indegree[next] -= 1;
                if indegree[next] == 0 {
                    ready.insert((self.prs[next].id.as_str(), next));
                }
            }
        }
        order
    }

    fn cycle(&self) -> Option<ProgrammeBlockingCycle> {
        let mut visited = vec![false; self.prs.len()];
        let mut finish = Vec::with_capacity(self.prs.len());
        for start in 0..self.prs.len() {
            if visited[start] {
                continue;
            }
            visited[start] = true;
            let mut stack = vec![(start, 0usize)];
            while let Some((node, next_edge)) = stack.last_mut() {
                if let Some(edge_index) = self.outgoing[*node].get(*next_edge) {
                    *next_edge += 1;
                    let next = self.to(*edge_index);
                    if !visited[next] {
                        visited[next] = true;
                        stack.push((next, 0));
                    }
                } else {
                    finish.push(*node);
                    stack.pop();
                }
            }
        }
        let mut component = vec![None; self.prs.len()];
        let mut cyclic_components = BTreeSet::new();
        let mut component_sizes = Vec::new();
        for start in finish.into_iter().rev() {
            if component[start].is_some() {
                continue;
            }
            let component_id = component_sizes.len();
            let mut size = 0usize;
            let mut stack = vec![start];
            component[start] = Some(component_id);
            while let Some(node) = stack.pop() {
                size += 1;
                for edge_index in &self.incoming[node] {
                    let previous = self.from(*edge_index);
                    if component[previous].is_none() {
                        component[previous] = Some(component_id);
                        stack.push(previous);
                    }
                }
            }
            component_sizes.push(size);
            if size > 1 {
                cyclic_components.insert(component_id);
            }
        }
        let edge_ids: Vec<_> = self
            .edges
            .iter()
            .filter(|edge| edge.kind != ProgrammeDependencyKind::Relates)
            .filter(|edge| {
                let from = self.index[edge.from_pr_id.as_str()];
                let to = self.index[edge.to_pr_id.as_str()];
                component[from] == component[to]
                    && component[from].is_some_and(|id| cyclic_components.contains(&id))
            })
            .map(|edge| edge.id.clone())
            .collect();
        if edge_ids.is_empty() { None } else { Some(ProgrammeBlockingCycle { edge_ids }) }
    }

    fn critical_path(&self, order: &[usize]) -> Result<ProgrammeCriticalPath> {
        let mut minutes = vec![0i64; self.prs.len()];
        let mut previous = vec![None; self.prs.len()];
        for &node in order {
            let own: i64 = self.prs[node].estimated_minutes.into_iter().sum();
            let best_predecessor = self.incoming[node]
                .iter()
                .map(|edge_index| self.from(*edge_index))
                .max_by(|left, right| {
                    minutes[*left]
                        .cmp(&minutes[*right])
                        .then_with(|| self.prs[*right].id.cmp(&self.prs[*left].id))
                });
            let before = best_predecessor.map_or(0, |index| minutes[index]);
            minutes[node] = before
                .checked_add(own)
                .ok_or_else(|| rejected(ProgrammeRejection::CriticalPathOverflow))?;
            previous[node] = best_predecessor;
        }
        let end = order.iter().copied().max_by(|left, right| {
            minutes[*left]
                .cmp(&minutes[*right])
                .then_with(|| self.prs[*right].id.cmp(&self.prs[*left].id))
        });
        let mut path = Vec::new();
        let mut cursor = end;
        while let Some(index) = cursor {
            path.push(index);
            cursor = previous[index];
        }
        path.reverse();
        let edge_ids = path
            .windows(2)
            .filter_map(|pair| {
                self.outgoing[pair[0]]
                    .iter()
                    .find(|edge_index| self.to(**edge_index) == pair[1])
                    .map(|edge_index| self.edges[*edge_index].id.clone())
            })
            .collect();
        let unknown_minute_pr_ids = path
            .iter()
            .filter(|index| self.prs[**index].estimated_minutes.is_none())
            .map(|index| self.prs[*index].id.clone())
            .collect();
        let total = end.map_or(0, |index| minutes[index]);
        Ok(ProgrammeCriticalPath {
            pr_ids: path.iter().map(|index| self.prs[*index].id.clone()).collect(),
            edge_ids,
            minutes: total,
            unknown_minute_pr_ids,
        })
    }

    fn descendants(&self, start: usize) -> Vec<usize> {
        let mut seen = BTreeSet::new();
        let mut pending = vec![start];
        while let Some(node) = pending.pop() {
            for edge_index in &self.outgoing[node] {
                let next = self.to(*edge_index);
                if next != start && seen.insert(next) {
                    pending.push(next);
                }
            }
        }
        seen.into_iter()
            .filter(|index| self.prs[*index].status != ProgrammePrStatus::Merged)
            .collect()
    }
}

fn active_question(question: &ProgrammeQuestion, pr: &ProgrammePr) -> bool {
    matches!(question.state, ProgrammeQuestionState::Open | ProgrammeQuestionState::Answered)
        && question.pr_id.as_deref() == Some(pr.id.as_str())
}

fn current_decision<'a>(
    snapshot: &'a ProgrammeSnapshot,
    question: &ProgrammeQuestion,
) -> Option<&'a shared_types::programme::ProgrammeDecision> {
    if question.state != ProgrammeQuestionState::Answered {
        return None;
    }
    snapshot.decisions.iter().find(|decision| {
        decision.question_id == question.id
            && decision.question_content_hash == question.content_hash
            && question.options.iter().any(|option| option.id == decision.option_id)
    })
}

fn unanswered(snapshot: &ProgrammeSnapshot, pr: &ProgrammePr) -> bool {
    snapshot
        .questions
        .iter()
        .filter(|question| active_question(question, pr) && question.required)
        .any(|question| current_decision(snapshot, question).is_none())
}

fn approved(snapshot: &ProgrammeSnapshot, pr: &ProgrammePr) -> bool {
    !unanswered(snapshot, pr)
        && snapshot.approvals.iter().any(|approval| {
            approval.pr_id == pr.id
                && approval.approved_content_hash == pr.content_hash
                && snapshot.questions.iter().filter(|question| active_question(question, pr)).all(
                    |question| match current_decision(snapshot, question) {
                        Some(decision) => approval.decisions.iter().any(|binding| {
                            binding.question_id == decision.question_id
                                && binding.option_id == decision.option_id
                                && binding.note == decision.note
                                && binding.question_content_hash == decision.question_content_hash
                        }),
                        None => {
                            question.state == ProgrammeQuestionState::Open
                                && !question.required
                                && !approval
                                    .decisions
                                    .iter()
                                    .any(|binding| binding.question_id == question.id)
                        }
                    },
                )
                && approval.decisions.iter().all(|binding| {
                    snapshot.questions.iter().any(|question| {
                        active_question(question, pr)
                            && current_decision(snapshot, question).is_some_and(|decision| {
                                binding.question_id == decision.question_id
                                    && binding.option_id == decision.option_id
                                    && binding.note == decision.note
                                    && binding.question_content_hash
                                        == decision.question_content_hash
                            })
                    })
                })
        })
}

fn blocked_by_pr(graph: &Graph<'_>, index: usize, ignored: Option<usize>) -> bool {
    graph.incoming[index].iter().any(|edge_index| {
        let predecessor = graph.from(*edge_index);
        Some(predecessor) != ignored && graph.prs[predecessor].status != ProgrammePrStatus::Merged
    })
}

fn failed(pr: &ProgrammePr) -> bool {
    pr.status == ProgrammePrStatus::NeedsFix
        || pr.ci == ProgrammeCiStatus::Red
        || pr.verify_checks.iter().any(|check| check.outcome == ProgrammeVerifyOutcome::Failed)
}

fn window_enabled(snapshot: &ProgrammeSnapshot) -> bool {
    snapshot.build_window.as_ref().is_some_and(|window| window.enabled && !window.days.is_empty())
}

fn bucket(snapshot: &ProgrammeSnapshot, graph: &Graph<'_>, index: usize) -> ProgrammeBucket {
    let pr = &graph.prs[index];
    if pr.status == ProgrammePrStatus::InProgress {
        ProgrammeBucket::InProgress
    } else if pr.status == ProgrammePrStatus::WaitsYou || unanswered(snapshot, pr) {
        ProgrammeBucket::NeedsAnswer
    } else if !matches!(pr.repository_state, ProgrammeRepositoryState::Available)
        || blocked_by_pr(graph, index, None)
        || failed(pr)
    {
        ProgrammeBucket::Waiting
    } else if !approved(snapshot, pr) {
        ProgrammeBucket::NeedsApproval
    } else if window_enabled(snapshot) {
        ProgrammeBucket::ReadyToBuild
    } else {
        ProgrammeBucket::Waiting
    }
}

fn eligible_after(
    snapshot: &ProgrammeSnapshot,
    graph: &Graph<'_>,
    index: usize,
    parent: usize,
) -> bool {
    let pr = &graph.prs[index];
    pr.status != ProgrammePrStatus::InProgress
        && pr.status != ProgrammePrStatus::WaitsYou
        && matches!(pr.repository_state, ProgrammeRepositoryState::Available)
        && !failed(pr)
        && !blocked_by_pr(graph, index, Some(parent))
        && approved(snapshot, pr)
        && window_enabled(snapshot)
}

fn context_cost(pr: &ProgrammePr, current: Option<&ProgrammePr>) -> u8 {
    match current {
        Some(current)
            if current.repository_id == pr.repository_id && current.group_id == pr.group_id =>
        {
            COST_SAME_REPOSITORY_AND_GROUP
        }
        Some(current) if current.group_id == pr.group_id => COST_SAME_GROUP,
        Some(current) if current.repository_id == pr.repository_id => COST_SAME_REPOSITORY,
        _ => COST_OTHER,
    }
}

pub fn analyse_programme(
    snapshot: &ProgrammeSnapshot,
    current_pr_id: Option<&str>,
) -> Result<ProgrammeAnalysis> {
    if let Some(window) = &snapshot.build_window {
        store::validate_programme_build_window(window)?;
    }
    let mut canonical = snapshot.clone();
    canonical.dependencies = Graph::new(snapshot)?.edges;
    store::refresh_programme_content_hashes(&mut canonical)?;
    let snapshot = &canonical;
    let graph = Graph::new(snapshot)?;
    let current = current_pr_id
        .map(|id| {
            graph.index.get(id).map(|index| &graph.prs[*index]).ok_or_else(|| {
                rejected(ProgrammeRejection::UnknownWorkContext { pr_id: id.to_owned() })
            })
        })
        .transpose()?;
    let mut lanes = snapshot.groups.clone();
    lanes.sort_by(|left, right| left.order.cmp(&right.order).then_with(|| left.id.cmp(&right.id)));
    let lane_order: BTreeMap<_, _> =
        lanes.iter().map(|group| (group.id.as_str(), group.order)).collect();
    let lane_position: BTreeMap<_, _> =
        lanes.iter().enumerate().map(|(index, group)| (group.id.as_str(), index)).collect();
    let topological = graph.topological_order();
    let blocking_cycle = graph.cycle();
    let critical_path =
        if blocking_cycle.is_some() { None } else { Some(graph.critical_path(&topological)?) };
    let mut depth = vec![0usize; graph.prs.len()];
    for &node in &topological {
        for edge_index in &graph.outgoing[node] {
            let next = graph.to(*edge_index);
            depth[next] = depth[next].max(depth[node] + 1);
        }
    }
    let mut node_order: Vec<_> = (0..graph.prs.len()).collect();
    node_order.sort_by(|left, right| {
        lane_position[graph.prs[*left].group_id.as_str()]
            .cmp(&lane_position[graph.prs[*right].group_id.as_str()])
            .then_with(|| depth[*left].cmp(&depth[*right]))
            .then_with(|| {
                stable_identity(&graph.prs[*left]).cmp(&stable_identity(&graph.prs[*right]))
            })
    });
    let mut blocking_edges = Vec::new();
    let mut relates_edges = Vec::new();
    for edge in &graph.edges {
        if edge.kind == ProgrammeDependencyKind::Relates {
            relates_edges.push(edge.clone());
        } else {
            blocking_edges.push(edge.clone());
        }
    }
    let mut board = Vec::new();
    for kind in [
        ProgrammeBucket::NeedsAnswer,
        ProgrammeBucket::NeedsApproval,
        ProgrammeBucket::ReadyToBuild,
        ProgrammeBucket::Waiting,
        ProgrammeBucket::InProgress,
    ] {
        let pr_ids = node_order
            .iter()
            .filter(|index| {
                graph.prs[**index].status != ProgrammePrStatus::Merged
                    && bucket(snapshot, &graph, **index) == kind
            })
            .map(|index| graph.prs[*index].id.clone())
            .collect();
        board.push(ProgrammeBoardGroup { bucket: kind, pr_ids });
    }
    let mut ranked = Vec::new();
    for index in 0..graph.prs.len() {
        let pr = &graph.prs[index];
        if matches!(pr.status, ProgrammePrStatus::Merged | ProgrammePrStatus::InProgress) {
            continue;
        }
        let descendants = graph.descendants(index);
        let mut keys: Vec<_> = descendants
            .iter()
            .map(|descendant| (&graph.prs[*descendant].key, &graph.prs[*descendant].id))
            .collect();
        keys.sort();
        let reason = ProgrammeRankReason {
            unblocked_keys: keys
                .iter()
                .take(REASON_KEY_LIMIT)
                .map(|(key, _)| (*key).clone())
                .collect(),
            unblocked_count: descendants.len(),
            eligible_descendant_count: descendants
                .iter()
                .filter(|descendant| eligible_after(snapshot, &graph, **descendant, index))
                .count(),
            size: pr.size,
            estimated_minutes: pr.estimated_minutes,
            context_switch_cost: context_cost(pr, current),
        };
        ranked.push(ProgrammeRankedPr {
            pr_id: pr.id.clone(),
            key: pr.key.clone(),
            bucket: bucket(snapshot, &graph, index),
            reason,
        });
    }
    ranked.sort_by(|left, right| {
        let left_pr = &graph.prs[graph.index[left.pr_id.as_str()]];
        let right_pr = &graph.prs[graph.index[right.pr_id.as_str()]];
        left.bucket
            .cmp(&right.bucket)
            .then_with(|| {
                Reverse(left.reason.unblocked_count).cmp(&Reverse(right.reason.unblocked_count))
            })
            .then_with(|| {
                Reverse(left.reason.eligible_descendant_count)
                    .cmp(&Reverse(right.reason.eligible_descendant_count))
            })
            .then_with(|| {
                (left.reason.estimated_minutes.is_none(), left.reason.estimated_minutes).cmp(&(
                    right.reason.estimated_minutes.is_none(),
                    right.reason.estimated_minutes,
                ))
            })
            .then_with(|| left.reason.context_switch_cost.cmp(&right.reason.context_switch_cost))
            .then_with(|| {
                lane_order[left_pr.group_id.as_str()].cmp(&lane_order[right_pr.group_id.as_str()])
            })
            .then_with(|| stable_identity(left_pr).cmp(&stable_identity(right_pr)))
    });
    ranked.truncate(TOP_FIVE);
    let mut unavailable_repositories: Vec<_> = snapshot
        .prs
        .iter()
        .filter_map(|pr| match &pr.repository_state {
            ProgrammeRepositoryState::Available => None,
            ProgrammeRepositoryState::Unavailable { reason } => {
                Some(ProgrammeUnavailableRepository {
                    repository_id: pr.repository_id.clone(),
                    reason: *reason,
                })
            }
        })
        .collect();
    unavailable_repositories.sort_by(|left, right| left.repository_id.cmp(&right.repository_id));
    unavailable_repositories.dedup_by(|left, right| left.repository_id == right.repository_id);
    Ok(ProgrammeAnalysis {
        snapshot: snapshot.clone(),
        board,
        next: ranked,
        graph: ProgrammeGraphSnapshot {
            nodes: node_order.iter().map(|index| graph.prs[*index].clone()).collect(),
            lanes,
            blocking_edges,
            relates_edges,
            critical_path,
            blocking_cycle,
        },
        unavailable_repositories,
    })
}

pub fn load_and_analyse_programme(
    store: &store::SqlStore,
    programme_id: &str,
    current_pr_id: Option<&str>,
) -> Result<ProgrammeAnalysis> {
    let snapshot = store::load_programme(store, programme_id)?.ok_or_else(|| {
        rejected(ProgrammeRejection::NotFound { programme_id: programme_id.to_owned() })
    })?;
    analyse_programme(&snapshot, current_pr_id)
}
