use std::collections::BTreeMap;

use shared_errors::{Error, Result};
use shared_types::{ReviewNodeId, ReviewOrderRuleTable, ReviewRelationKind, ReviewStackCohesion};

use crate::graph::RelationGraph;
use crate::tokens::path_directory;

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

#[derive(Debug, Clone)]
pub(crate) struct StackGroup {
    pub members: Vec<usize>,
    pub cohesion: ReviewStackCohesion,
}

struct DisjointSet {
    parent: Vec<usize>,
    size: Vec<usize>,
}

impl DisjointSet {
    fn new(count: usize) -> Self {
        Self { parent: (0..count).collect(), size: vec![1; count] }
    }

    fn find(&mut self, index: usize) -> Result<usize> {
        let mut current = index;
        loop {
            let parent = *self
                .parent
                .get(current)
                .ok_or_else(|| invalid("review stack member is unknown"))?;
            if parent == current {
                return Ok(current);
            }
            let grandparent = *self
                .parent
                .get(parent)
                .ok_or_else(|| invalid("review stack member is unknown"))?;
            self.parent[current] = grandparent;
            current = grandparent;
        }
    }

    fn size_of(&mut self, index: usize) -> Result<usize> {
        let root = self.find(index)?;
        self.size.get(root).copied().ok_or_else(|| invalid("review stack member is unknown"))
    }

    fn union(&mut self, left: usize, right: usize) -> Result<()> {
        let left = self.find(left)?;
        let right = self.find(right)?;
        if left == right {
            return Ok(());
        }
        let (keep, merge) = match self.size[left] >= self.size[right] {
            true => (left, right),
            false => (right, left),
        };
        self.parent[merge] = keep;
        self.size[keep] = self.size[keep].saturating_add(self.size[merge]);
        Ok(())
    }
}

fn shared_prefix(paths: &[&str]) -> String {
    let Some((first, rest)) = paths.split_first() else {
        return String::new();
    };
    let mut prefix = path_directory(first).split('/').collect::<Vec<_>>();
    for path in rest {
        let candidate = path_directory(path).split('/').collect::<Vec<_>>();
        let common = prefix
            .iter()
            .zip(candidate.iter())
            .take_while(|(left, right)| left == right && !left.is_empty())
            .count();
        prefix.truncate(common);
    }
    prefix.join("/")
}

fn file_endpoints(
    graph: &RelationGraph,
    node_index: &BTreeMap<&ReviewNodeId, usize>,
    from: &ReviewNodeId,
    to: &ReviewNodeId,
) -> Option<(usize, usize)> {
    let from = *node_index.get(from)?;
    let to = *node_index.get(to)?;
    match from < graph.file_nodes && to < graph.file_nodes {
        true => Some((from, to)),
        false => None,
    }
}

pub(crate) fn group(
    graph: &RelationGraph,
    table: &ReviewOrderRuleTable,
) -> Result<(Vec<StackGroup>, usize)> {
    let maximum = usize::try_from(table.maximum_stack_files)
        .map_err(|_| invalid("review stack maximum is invalid"))?;
    let minimum = usize::try_from(table.minimum_stack_files)
        .map_err(|_| invalid("review stack minimum is invalid"))?;
    if maximum == 0 || minimum == 0 {
        return Err(invalid("review stack bounds are invalid"));
    }
    let node_index = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| (&node.node_id, index))
        .collect::<BTreeMap<_, _>>();
    let mut components = DisjointSet::new(graph.file_nodes);
    for relation in &graph.relations {
        if relation.kind == ReviewRelationKind::SiblingPath {
            continue;
        }
        if let Some((from, to)) =
            file_endpoints(graph, &node_index, &relation.from_node_id, &relation.to_node_id)
        {
            components.union(from, to)?;
        }
    }
    for relation in &graph.relations {
        if relation.kind != ReviewRelationKind::SiblingPath {
            continue;
        }
        let Some((from, to)) =
            file_endpoints(graph, &node_index, &relation.from_node_id, &relation.to_node_id)
        else {
            continue;
        };
        let merged = components.size_of(from)?.saturating_add(components.size_of(to)?);
        if components.find(from)? != components.find(to)? && merged > maximum {
            continue;
        }
        components.union(from, to)?;
    }

    let mut by_root: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..graph.file_nodes {
        let root = components.find(index)?;
        by_root.entry(root).or_default().push(index);
    }
    let mut by_leader: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for members in by_root.into_values() {
        let leader = *members.first().ok_or_else(|| invalid("review stack component is empty"))?;
        by_leader.insert(leader, members);
    }
    let ordered = by_leader.into_values().collect::<Vec<_>>();

    let mut groups = Vec::new();
    let mut unrelated = Vec::new();
    for members in ordered {
        if members.len() < minimum {
            unrelated.extend(members);
            continue;
        }
        for chunk in members.chunks(maximum) {
            if chunk.len() < minimum {
                unrelated.extend_from_slice(chunk);
            } else {
                groups.push(chunk.to_vec());
            }
        }
    }

    unrelated.sort_unstable();

    let mut group_by_file = vec![None; graph.file_nodes];
    for (group_index, members) in groups.iter().enumerate() {
        for member in members {
            let assigned = group_by_file
                .get_mut(*member)
                .ok_or_else(|| invalid("review stack member is unknown"))?;
            if assigned.replace(group_index).is_some() {
                return Err(invalid("review file belongs to multiple stacks"));
            }
        }
    }
    for member in &unrelated {
        let assigned = group_by_file
            .get_mut(*member)
            .ok_or_else(|| invalid("review stack member is unknown"))?;
        if assigned.replace(groups.len()).is_some() {
            return Err(invalid("review file belongs to multiple stacks"));
        }
    }
    if group_by_file.iter().any(Option::is_none) {
        return Err(invalid("review file has no stack"));
    }
    let mut relation_counts = vec![0usize; groups.len()];
    let mut relation_visits = 0usize;
    for relation in &graph.relations {
        relation_visits = relation_visits
            .checked_add(1)
            .ok_or_else(|| invalid("review stack relation visit count overflowed"))?;
        if relation.kind == ReviewRelationKind::SiblingPath {
            continue;
        }
        let Some((from, to)) =
            file_endpoints(graph, &node_index, &relation.from_node_id, &relation.to_node_id)
        else {
            continue;
        };
        let from_group = group_by_file[from].ok_or_else(|| invalid("review file has no stack"))?;
        if from_group == groups.len() {
            continue;
        }
        if group_by_file[to] == Some(from_group) {
            let count = relation_counts
                .get_mut(from_group)
                .ok_or_else(|| invalid("review stack is unknown"))?;
            *count = count
                .checked_add(1)
                .ok_or_else(|| invalid("review stack relation count overflowed"))?;
        }
    }
    let mut result = Vec::with_capacity(groups.len().saturating_add(1));
    for (members, relation_count) in groups.into_iter().zip(relation_counts) {
        let cohesion = match u32::try_from(relation_count) {
            Ok(0) => {
                let paths = members
                    .iter()
                    .map(|index| graph.facts(*index).map(|facts| facts.path.as_str()))
                    .collect::<Result<Vec<_>>>()?;
                ReviewStackCohesion::PathAffinity { shared_prefix: shared_prefix(&paths) }
            }
            Ok(relation_count) => ReviewStackCohesion::RelationComponent { relation_count },
            Err(_) => return Err(invalid("review stack relation count overflowed")),
        };
        result.push(StackGroup { members, cohesion });
    }
    if !unrelated.is_empty() {
        result.push(StackGroup { members: unrelated, cohesion: ReviewStackCohesion::Unrelated });
    }
    if result.is_empty() {
        return Err(invalid("review analysis produced no stacks"));
    }
    Ok((result, relation_visits))
}
