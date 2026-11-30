use shared_types::ReviewAnalysisManifest;
use shared_types::stack::{Stack, StackNode};

use super::provider_review::ReviewTarget;
use crate::copy;

const PERCENT_SCALE: f64 = 100.0;
const GROUP_VISIBLE_LIMIT: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewGroupRow {
    pub title: String,
    pub file_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewIntent {
    pub intent: String,
    pub summary: String,
    pub confidence: Option<u8>,
    pub groups: Vec<ReviewGroupRow>,
    pub all_groups: bool,
}

impl ReviewIntent {
    pub fn from_manifest(manifest: &ReviewAnalysisManifest) -> Self {
        Self {
            intent: manifest.intent.clone(),
            summary: manifest.summary.clone(),
            confidence: manifest
                .confidence
                .map(|confidence| (confidence * PERCENT_SCALE).round() as u8),
            groups: manifest
                .stack_summaries
                .iter()
                .map(|stack| ReviewGroupRow {
                    title: stack.title.clone(),
                    file_count: stack.file_count,
                })
                .collect(),
            all_groups: false,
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
            true => copy::SHOW_FEWER.to_owned(),
            false => copy::show_all(self.groups.len()),
        })
    }

    pub fn toggle_groups(&mut self) {
        self.all_groups = !self.all_groups;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewStackLayer {
    pub branch: String,
    pub number: Option<u64>,
    pub current: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ReviewStackNav {
    #[default]
    Pending,
    Unlinked,
    Absent,
    Failed,
    Layers(Vec<ReviewStackLayer>),
}

impl ReviewStackNav {
    pub fn from_stacks(stacks: &[Stack], target: &ReviewTarget) -> Self {
        let Some(stack) =
            stacks.iter().find(|stack| stack.nodes.iter().any(|node| is_target(node, target)))
        else {
            return Self::Absent;
        };
        Self::Layers(
            stack
                .nodes
                .iter()
                .map(|node| ReviewStackLayer {
                    branch: node.branch_name.clone(),
                    number: node
                        .provider_binding
                        .as_ref()
                        .filter(|binding| binding.remote_repository_id == target.remote_id)
                        .map(|binding| binding.change_request_number),
                    current: is_target(node, target),
                })
                .collect(),
        )
    }

    pub fn layers(&self) -> &[ReviewStackLayer] {
        match self {
            Self::Layers(layers) => layers,
            Self::Pending | Self::Unlinked | Self::Absent | Self::Failed => &[],
        }
    }

    pub fn neighbour(&self, delta: isize, target: &ReviewTarget) -> Option<ReviewTarget> {
        let layers = self.layers();
        let current = layers.iter().position(|layer| layer.current)?;
        std::iter::successors(current.checked_add_signed(delta), |index| {
            index.checked_add_signed(delta)
        })
        .take_while(|index| *index < layers.len())
        .find_map(|index| self.sibling(index, target))
    }

    pub fn sibling(&self, index: usize, target: &ReviewTarget) -> Option<ReviewTarget> {
        let layer = self.layers().get(index).filter(|layer| !layer.current)?;
        Some(ReviewTarget {
            number: layer.number?,
            title: layer.branch.clone(),
            state: None,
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
