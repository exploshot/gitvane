use std::collections::{BTreeMap, BTreeSet, HashMap};

use shared_types::{
    DiffSide, ReviewAnalysisPage, ReviewFile, ReviewNodeId, ReviewPriority, ReviewRelationEvidence,
    ReviewRelationKind, ReviewRole, ReviewSection, ReviewSignal, ReviewSignalValue,
};

pub const WALK_EDGE_CAP: usize = 400;
const FIRST_STEP: usize = 1;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WalkUnit {
    pub id: String,
    pub stack: usize,
    pub file_id: String,
    pub path: String,
    pub title: String,
    pub priority: ReviewPriority,
    pub role: ReviewRole,
    pub defines: bool,
    pub nodes: Vec<ReviewNodeId>,
    pub lines: Option<(u32, u32)>,
    pub additions: u32,
    pub deletions: u32,
    pub tree: usize,
    pub step: usize,
    pub parent: Option<usize>,
    pub depth: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkEdge {
    pub from: usize,
    pub to: usize,
    pub kind: ReviewRelationKind,
    pub via: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkStack {
    pub id: String,
    pub title: String,
    pub units: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HunkWalk {
    pub units: Vec<WalkUnit>,
    pub edges: Vec<WalkEdge>,
    pub beyond: Vec<WalkEdge>,
    pub stacks: Vec<WalkStack>,
    pub order: Vec<usize>,
    pub trees: usize,
}

struct Draft<'a> {
    file: &'a ReviewFile,
    section: Option<&'a ReviewSection>,
}

struct Mapped {
    unit_of: Vec<usize>,
    units: Vec<Vec<usize>>,
}

fn drafts(page: &ReviewAnalysisPage) -> Vec<Draft<'_>> {
    let mut files: Vec<&ReviewFile> = page.files.iter().collect();
    files.sort_by(|a, b| a.ranking.order_rank.cmp(&b.ranking.order_rank).then(a.id.cmp(&b.id)));
    let mut drafts = Vec::new();
    for file in files {
        let mut sections: Vec<&ReviewSection> =
            file.section_tree.iter().flat_map(|tree| tree.sections.iter()).collect();
        if sections.is_empty() {
            drafts.push(Draft { file, section: None });
            continue;
        }
        sections
            .sort_by(|a, b| a.ranking.order_rank.cmp(&b.ranking.order_rank).then(a.id.cmp(&b.id)));
        drafts.extend(sections.into_iter().map(|section| Draft { file, section: Some(section) }));
    }
    drafts
}

type DraftIndex<'a> = HashMap<(&'a str, Option<&'a str>), usize>;

fn index_drafts<'a>(drafts: &[Draft<'a>]) -> DraftIndex<'a> {
    let mut index = DraftIndex::new();
    for (position, draft) in drafts.iter().enumerate() {
        index.entry((draft.file.id.as_str(), None)).or_insert(position);
        if let Some(section) = draft.section {
            index.insert((draft.file.id.as_str(), Some(section.id.as_str())), position);
        }
    }
    index
}

fn draft_index(index: &DraftIndex<'_>, node: &ReviewNodeId) -> Option<usize> {
    let key = match node {
        ReviewNodeId::File { file_id } => (file_id.as_str(), None),
        ReviewNodeId::Section { file_id, section_id } => {
            (file_id.as_str(), Some(section_id.as_str()))
        }
    };
    index.get(&key).copied()
}

fn finish_order(adjacency: &[Vec<usize>], reverse: &mut Vec<usize>) {
    let mut seen = vec![false; adjacency.len()];
    for start in 0..adjacency.len() {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut stack = vec![(start, 0usize)];
        while let Some((node, next)) = stack.pop() {
            match adjacency[node].get(next) {
                Some(&neighbour) => {
                    stack.push((node, next + 1));
                    if !seen[neighbour] {
                        seen[neighbour] = true;
                        stack.push((neighbour, 0));
                    }
                }
                None => reverse.push(node),
            }
        }
    }
}

fn components(adjacency: &[Vec<usize>]) -> Vec<usize> {
    let mut transposed = vec![Vec::new(); adjacency.len()];
    for (from, targets) in adjacency.iter().enumerate() {
        for &to in targets {
            transposed[to].push(from);
        }
    }
    let mut finished = Vec::with_capacity(adjacency.len());
    finish_order(adjacency, &mut finished);
    let mut component = vec![usize::MAX; adjacency.len()];
    let mut count = 0;
    for &start in finished.iter().rev() {
        if component[start] != usize::MAX {
            continue;
        }
        component[start] = count;
        let mut pending = vec![start];
        while let Some(node) = pending.pop() {
            for &neighbour in &transposed[node] {
                if component[neighbour] == usize::MAX {
                    component[neighbour] = count;
                    pending.push(neighbour);
                }
            }
        }
        count += 1;
    }
    component
}

fn merge(drafts: &[Draft<'_>], adjacency: &[Vec<usize>]) -> Mapped {
    let component = components(adjacency);
    let mut first_of: BTreeMap<usize, usize> = BTreeMap::new();
    for (index, comp) in component.iter().enumerate() {
        first_of.entry(*comp).or_insert(index);
    }
    let mut ranked: Vec<(usize, usize)> = first_of.into_iter().collect();
    ranked.sort_by_key(|(_, first)| *first);
    let mut slot = vec![0; component.len()];
    for (unit, (comp, _)) in ranked.iter().enumerate() {
        slot[*comp] = unit;
    }
    let mut units = vec![Vec::new(); ranked.len()];
    let mut unit_of = vec![0; drafts.len()];
    for (index, comp) in component.iter().enumerate() {
        let unit = slot[*comp];
        unit_of[index] = unit;
        units[unit].push(index);
    }
    Mapped { unit_of, units }
}

fn side_length(section: &ReviewSection, side: DiffSide) -> u32 {
    section
        .changed_line_ranges
        .iter()
        .filter(|anchor| anchor.side == side)
        .map(|anchor| anchor.line_end.saturating_sub(anchor.line_start).saturating_add(1))
        .fold(0u32, |total, length| total.saturating_add(length))
}

fn describe(drafts: &[Draft<'_>], members: &[usize], stack: usize) -> WalkUnit {
    let lead = &drafts[members[0]];
    let sections: Vec<&ReviewSection> =
        members.iter().filter_map(|index| drafts.get(*index)?.section).collect();
    let head_ranges: Vec<(u32, u32)> = lead
        .section
        .iter()
        .flat_map(|section| section.changed_line_ranges.iter())
        .filter(|anchor| anchor.side == DiffSide::New)
        .map(|anchor| (anchor.line_start, anchor.line_end))
        .collect();
    let lines = head_ranges
        .iter()
        .map(|range| range.0)
        .min()
        .zip(head_ranges.iter().map(|range| range.1).max());
    let (id, title, priority) = match lead.section {
        Some(section) => (section.id.clone(), section.title.clone(), section.review_priority),
        None => (lead.file.id.clone(), lead.file.path.clone(), lead.file.review_priority),
    };
    WalkUnit {
        id,
        stack,
        file_id: lead.file.id.clone(),
        path: lead.file.path.clone(),
        title,
        priority,
        role: match lead.section {
            Some(section) => section.ranking.role,
            None => lead.file.ranking.role,
        },
        defines: sections.iter().copied().any(defines),
        nodes: members.iter().filter_map(|index| drafts.get(*index)).map(mark_node).collect(),
        lines,
        additions: sections
            .iter()
            .fold(0u32, |total, section| total.saturating_add(side_length(section, DiffSide::New))),
        deletions: sections
            .iter()
            .fold(0u32, |total, section| total.saturating_add(side_length(section, DiffSide::Old))),
        tree: 0,
        step: 0,
        parent: None,
        depth: 0,
    }
}

fn defines(section: &ReviewSection) -> bool {
    section.ranking.score_breakdown.iter().any(|component| {
        component.signal == ReviewSignal::DefinesChangedSymbol
            && matches!(component.value, ReviewSignalValue::Available { raw_value, .. } if raw_value > 0)
    })
}

fn via(evidence: &ReviewRelationEvidence) -> Option<String> {
    match evidence {
        ReviewRelationEvidence::SharedSymbol { symbol } => Some(symbol.clone()),
        ReviewRelationEvidence::ImportSpecifier { specifier } => Some(specifier.clone()),
        ReviewRelationEvidence::PathAffinity { .. }
        | ReviewRelationEvidence::DerivationRule { .. } => None,
    }
}

fn mark_node(draft: &Draft<'_>) -> ReviewNodeId {
    let file_id = draft.file.id.clone();
    match draft.section {
        Some(section) => ReviewNodeId::Section { file_id, section_id: section.id.clone() },
        None => ReviewNodeId::File { file_id },
    }
}

fn walk(adjacency: &[BTreeSet<usize>]) -> Vec<(usize, Option<usize>, usize, usize)> {
    let mut incoming = vec![0usize; adjacency.len()];
    for targets in adjacency {
        for target in targets {
            incoming[*target] += 1;
        }
    }
    let roots = (0..adjacency.len()).filter(|unit| incoming[*unit] == 0);
    let (connected, isolated): (Vec<usize>, Vec<usize>) =
        roots.partition(|unit| !adjacency[*unit].is_empty());
    let mut visited = vec![false; adjacency.len()];
    let mut walked = Vec::with_capacity(adjacency.len());
    for (tree, root) in connected.into_iter().chain(isolated).enumerate() {
        let mut pending = vec![(root, None, 0usize)];
        while let Some((unit, parent, depth)) = pending.pop() {
            if std::mem::replace(&mut visited[unit], true) {
                continue;
            }
            walked.push((unit, parent, depth, tree));
            pending
                .extend(adjacency[unit].iter().rev().map(|child| (*child, Some(unit), depth + 1)));
        }
    }
    walked
}

fn extend_page(walk_out: &mut HunkWalk, page: &ReviewAnalysisPage, stack: usize) {
    let drafts = drafts(page);
    let index = index_drafts(&drafts);
    let mut adjacency = vec![Vec::new(); drafts.len()];
    let mut related: Vec<(i64, ReviewRelationKind, usize, usize, Option<String>)> = Vec::new();
    for relation in &page.relations {
        let (Some(from), Some(to)) = (
            draft_index(&index, &relation.from_node_id),
            draft_index(&index, &relation.to_node_id),
        ) else {
            continue;
        };
        let sectioned = matches!(relation.from_node_id, ReviewNodeId::Section { .. })
            && matches!(relation.to_node_id, ReviewNodeId::Section { .. });
        if relation.kind == ReviewRelationKind::SymbolDefUse && sectioned && from != to {
            adjacency[from].push(to);
        }
        related.push((relation.weight, relation.kind, from, to, via(&relation.evidence)));
    }
    let mapped = merge(&drafts, &adjacency);
    let mut units: Vec<WalkUnit> =
        mapped.units.iter().map(|members| describe(&drafts, members, stack)).collect();
    let mut tree_edges = vec![BTreeSet::new(); units.len()];
    for (from, targets) in adjacency.iter().enumerate() {
        for to in targets {
            let (a, b) = (mapped.unit_of[from], mapped.unit_of[*to]);
            if a != b {
                tree_edges[a].insert(b);
            }
        }
    }
    let base_unit = walk_out.units.len();
    let base_tree = walk_out.trees;
    let mut members = Vec::new();
    let walked = walk(&tree_edges);
    let mut trees = 0;
    for (unit, parent, depth, tree) in walked {
        let described = &mut units[unit];
        described.tree = base_tree + tree;
        described.step = walk_out.order.len() + FIRST_STEP;
        described.parent = parent.map(|parent| base_unit + parent);
        described.depth = depth;
        trees = trees.max(tree + 1);
        walk_out.order.push(base_unit + unit);
        members.push(base_unit + unit);
    }
    walk_out.trees += trees;
    walk_out.units.extend(units);
    related.sort_by_key(|(weight, ..)| std::cmp::Reverse(*weight));
    let mut seen = BTreeSet::new();
    for (_, kind, from, to, via) in related {
        let (from, to) = (base_unit + mapped.unit_of[from], base_unit + mapped.unit_of[to]);
        if from != to && seen.insert((from, to, kind)) {
            let drawn = walk_out.edges.len() < WALK_EDGE_CAP;
            let edges = if drawn { &mut walk_out.edges } else { &mut walk_out.beyond };
            edges.push(WalkEdge { from, to, kind, via });
        }
    }
    walk_out.stacks.push(WalkStack {
        id: page.stack.id.clone(),
        title: page.stack.title.clone(),
        units: members,
    });
}

impl HunkWalk {
    pub fn extend(&mut self, page: &ReviewAnalysisPage) {
        let stack = self.stacks.len();
        extend_page(self, page, stack);
    }
}
