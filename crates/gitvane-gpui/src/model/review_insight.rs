use std::collections::{BTreeMap, BTreeSet};

use gitvane_core::remote_stacks::{PullRequestStack, StackMember};
use gitvane_core::stack_panel::StackPanelData;
use gitvane_core::stack_plan::stack_order;
use shared_types::stack::{Stack, StackId, StackNode};
use shared_types::{PrQueryState, ReviewAnalysisManifest, ReviewAnalysisPage, ReviewFile};

use super::provider_review::{ReviewTarget, query_state};
use super::pull_requests::{PillView, state_pill};
use super::stack::{StackChip, is_join, join_gate, stack_label};
use crate::copy;

const PERCENT_SCALE: f64 = 100.0;
const GROUP_VISIBLE_LIMIT: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewGroupRow {
    pub order: u32,
    pub title: String,
    pub why: String,
    pub files: Vec<ReviewFile>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewGroups {
    rows: BTreeMap<u32, ReviewGroupRow>,
}

impl ReviewGroups {
    pub fn absorb(&mut self, page: &ReviewAnalysisPage) {
        self.rows.entry(page.ordinal).or_insert_with(|| ReviewGroupRow {
            order: page.ordinal.saturating_add(1),
            title: page.stack.title.clone(),
            why: page.stack.explanation.clone(),
            files: page.files.clone(),
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewIntent {
    pub intent: String,
    pub summary: String,
    pub confidence: Option<u8>,
    pub groups: Vec<ReviewGroupRow>,
    selected_group: Option<usize>,
    pub all_groups: bool,
    open_files: BTreeSet<String>,
}

impl ReviewIntent {
    pub fn from_manifest(manifest: &ReviewAnalysisManifest, groups: ReviewGroups) -> Self {
        let groups: Vec<ReviewGroupRow> = groups.rows.into_values().collect();
        Self {
            intent: manifest.intent.clone(),
            summary: manifest.summary.clone(),
            confidence: manifest
                .confidence
                .map(|confidence| (confidence * PERCENT_SCALE).round() as u8),
            selected_group: (!groups.is_empty()).then_some(0),
            groups,
            all_groups: false,
            open_files: BTreeSet::new(),
        }
    }

    pub fn visible_groups(&self) -> &[ReviewGroupRow] {
        match self.all_groups {
            true => &self.groups,
            false => &self.groups[..self.groups.len().min(GROUP_VISIBLE_LIMIT)],
        }
    }

    pub fn groups_overflow(&self) -> Option<String> {
        (self.groups.len() > GROUP_VISIBLE_LIMIT).then(|| match self.all_groups {
            true => copy::COMMON_SHOW_FEWER.to_owned(),
            false => copy::show_all(self.groups.len()),
        })
    }

    pub fn toggle_groups(&mut self) {
        self.all_groups = !self.all_groups;
    }

    pub fn select_group(&mut self, index: usize) {
        self.selected_group = (self.selected_group != Some(index)).then_some(index);
    }

    pub fn selected_group(&self) -> Option<usize> {
        self.selected_group
    }

    pub fn notes(&self, path: &str) -> Option<&ReviewFile> {
        self.groups.get(self.selected_group?)?.files.iter().find(|file| file.path == path)
    }

    pub fn file_open(&self, path: &str) -> bool {
        self.open_files.contains(path)
    }

    pub fn toggle_file(&mut self, path: String) {
        if !self.open_files.remove(&path) {
            self.open_files.insert(path);
        }
    }

    pub fn selected_paths(&self) -> impl Iterator<Item = &str> {
        self.selected_group
            .and_then(|index| self.groups.get(index))
            .into_iter()
            .flat_map(|group| group.files.iter())
            .map(|file| file.path.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStackRelation {
    Current,
    Parent,
    JoinParent,
    Child,
}

impl ReviewStackRelation {
    fn of(stack: &Stack, branch: &str, current: &str) -> Option<Self> {
        if branch == current {
            return Some(Self::Current);
        }
        stack.edges.iter().find_map(|edge| {
            if edge.child_branch == current && edge.parent_branch == branch {
                Some(if edge.primary { Self::Parent } else { Self::JoinParent })
            } else if edge.child_branch == branch && edge.parent_branch == current {
                Some(Self::Child)
            } else {
                None
            }
        })
    }

    pub fn label(self) -> ::texts::Text {
        match self {
            Self::Current => copy::REVIEW_STACK_CURRENT,
            Self::Parent => copy::COMMON_PARENT,
            Self::JoinParent => copy::REVIEW_STACK_JOIN_PARENT,
            Self::Child => copy::REVIEW_STACK_CHILD,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewStackLayer {
    pub branch: String,
    pub number: Option<u64>,
    pub title: Option<String>,
    pub state: Option<PillView>,
    pub relation: Option<ReviewStackRelation>,
}

impl ReviewStackLayer {
    pub fn name(&self) -> &str {
        match &self.title {
            Some(title) => title,
            None => &self.branch,
        }
    }

    pub fn is_current(&self) -> bool {
        self.relation == Some(ReviewStackRelation::Current)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewStack {
    pub id: StackId,
    pub label: String,
    pub layers: Vec<ReviewStackLayer>,
    pub others: Vec<ReviewStackLayer>,
    pub gate: Option<StackChip>,
    joins: bool,
}

impl ReviewStack {
    fn remote(stack: &PullRequestStack, target: &ReviewTarget) -> Option<Self> {
        let current = stack.path.iter().position(|member| member.number == target.number)?;
        let layer = |member: &StackMember, relation| ReviewStackLayer {
            branch: member.branch.clone(),
            number: Some(member.number),
            title: Some(member.title.clone()),
            state: Some(state_pill(&member.state)),
            relation,
        };
        let top = stack.path.last()?;
        Some(Self {
            id: StackId::new(top.number.to_string()),
            label: top.title.clone(),
            layers: stack
                .path
                .iter()
                .enumerate()
                .rev()
                .map(|(index, member)| {
                    let relation = if index == current {
                        Some(ReviewStackRelation::Current)
                    } else if index + 1 == current {
                        Some(ReviewStackRelation::Parent)
                    } else if index == current + 1 {
                        Some(ReviewStackRelation::Child)
                    } else {
                        None
                    };
                    layer(member, relation)
                })
                .collect(),
            others: stack.others.iter().map(|member| layer(member, None)).collect(),
            gate: None,
            joins: false,
        })
    }

    pub fn lower_layers_settled(&self) -> bool {
        self.layers
            .iter()
            .skip_while(|layer| !layer.is_current())
            .skip(1)
            .filter_map(|layer| layer.state.as_ref())
            .any(|state| *state != state_pill(&PrQueryState::Open))
    }

    pub fn entry(&self, index: usize) -> Option<&ReviewStackLayer> {
        self.layers.iter().chain(&self.others).nth(index)
    }

    fn of(stack: &Stack, target: &ReviewTarget) -> Option<Self> {
        let current = &stack.nodes.iter().find(|node| is_target(node, target))?.branch_name;
        Some(Self {
            id: stack.id.clone(),
            label: stack_label(stack),
            layers: stack_order(&stack.nodes, &stack.edges)
                .into_iter()
                .map(|index| {
                    let node = &stack.nodes[index];
                    let binding = node
                        .provider_binding
                        .as_ref()
                        .filter(|binding| binding.remote_repository_id == target.remote_id);
                    ReviewStackLayer {
                        branch: node.branch_name.clone(),
                        number: binding.map(|binding| binding.change_request_number),
                        title: None,
                        state: binding.map(|binding| state_pill(&query_state(binding.state))),
                        relation: ReviewStackRelation::of(stack, &node.branch_name, current),
                    }
                })
                .collect(),
            others: Vec::new(),
            gate: None,
            joins: is_join(stack, current),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ReviewStackNav {
    #[default]
    Pending,
    Unlinked,
    Absent,
    Failed,
    Found {
        stacks: Vec<ReviewStack>,
        chosen: StackId,
    },
}

impl ReviewStackNav {
    pub fn from_stacks(stacks: &[Stack], target: &ReviewTarget, held: &Self) -> Self {
        let stacks: Vec<ReviewStack> =
            stacks.iter().filter_map(|stack| ReviewStack::of(stack, target)).collect();
        match Self::found(stacks, held) {
            Some(found) => found,
            None => Self::Absent,
        }
    }

    pub fn from_sources(
        local: Option<&[Stack]>,
        remote: &[PullRequestStack],
        target: &ReviewTarget,
        held: &Self,
    ) -> Self {
        let local = match local {
            Some(stacks) => Self::from_stacks(stacks, target, held),
            None => Self::Unlinked,
        };
        if let Self::Found { .. } = local {
            return local;
        }
        let stacks: Vec<ReviewStack> =
            remote.iter().filter_map(|stack| ReviewStack::remote(stack, target)).collect();
        match Self::found(stacks, held) {
            Some(found) => found,
            None => local,
        }
    }

    fn found(stacks: Vec<ReviewStack>, held: &Self) -> Option<Self> {
        let first = stacks.first()?;
        let chosen = held
            .chosen()
            .filter(|held| stacks.iter().any(|stack| stack.id == held.id))
            .map_or_else(|| first.id.clone(), |held| held.id.clone());
        Some(Self::Found { stacks, chosen })
    }

    pub fn stacks(&self) -> &[ReviewStack] {
        match self {
            Self::Found { stacks, .. } => stacks,
            Self::Pending | Self::Unlinked | Self::Absent | Self::Failed => &[],
        }
    }

    pub fn chosen(&self) -> Option<&ReviewStack> {
        match self {
            Self::Found { stacks, chosen } => stacks.iter().find(|stack| &stack.id == chosen),
            Self::Pending | Self::Unlinked | Self::Absent | Self::Failed => None,
        }
    }

    pub fn choose(&mut self, index: usize) {
        if let Self::Found { stacks, chosen } = self
            && let Some(stack) = stacks.get(index)
        {
            *chosen = stack.id.clone();
        }
    }

    pub fn awaited_gate(&self) -> Option<StackId> {
        self.chosen()
            .filter(|stack| stack.joins && stack.gate.is_none())
            .map(|stack| stack.id.clone())
    }

    pub fn apply_gate(&mut self, id: &StackId, read: &StackPanelData, target: &ReviewTarget) {
        let Self::Found { stacks, .. } = self else {
            return;
        };
        let (Some(held), Some(stack)) = (
            stacks.iter_mut().find(|stack| &stack.id == id),
            read.selected.as_ref().filter(|stack| &stack.id == id),
        ) else {
            return;
        };
        held.gate = stack.nodes.iter().find(|node| is_target(node, target)).and_then(|node| {
            let outcome = read
                .reconciliations
                .iter()
                .find(|entry| entry.branch_name == node.branch_name)
                .map(|entry| &entry.outcome);
            join_gate(stack, &node.branch_name, outcome)
        });
    }

    pub fn layers(&self) -> &[ReviewStackLayer] {
        self.chosen().map_or(&[], |stack| stack.layers.as_slice())
    }

    pub fn neighbour(&self, delta: isize, target: &ReviewTarget) -> Option<ReviewTarget> {
        let layers = self.layers();
        let current = layers.iter().position(ReviewStackLayer::is_current)?;
        std::iter::successors(current.checked_add_signed(delta), |index| {
            index.checked_add_signed(delta)
        })
        .take_while(|index| *index < layers.len())
        .find_map(|index| self.sibling(index, target))
    }

    pub fn position_of(&self, number: u64) -> Option<usize> {
        self.layers().iter().position(|layer| layer.number == Some(number))
    }

    pub fn sibling(&self, index: usize, target: &ReviewTarget) -> Option<ReviewTarget> {
        let layer = self.chosen()?.entry(index).filter(|layer| !layer.is_current())?;
        Some(ReviewTarget {
            number: layer.number?,
            title: layer.name().to_owned(),
            state: None,
            summary: None,
            stack_designation: None,
            source: None,
            list: None,
            ..target.clone()
        })
    }
}

fn is_target(node: &StackNode, target: &ReviewTarget) -> bool {
    node.provider_binding.as_ref().is_some_and(|binding| {
        binding.change_request_number == target.number
            && binding.remote_repository_id == target.remote_id
    })
}
