use shared_types::ReviewAnalysisManifest;
use shared_types::stack::{Stack, StackNode};

use super::provider_review::{ReviewSection, ReviewTarget};

const PERCENT_SCALE: f64 = 100.0;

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
}

impl ReviewIntent {
    pub fn from_manifest(manifest: &ReviewAnalysisManifest) -> Self {
        Self {
            intent: manifest.intent.clone(),
            summary: manifest.summary.clone(),
            confidence: manifest.confidence.and_then(confidence_percent),
            groups: manifest
                .stack_summaries
                .iter()
                .map(|stack| ReviewGroupRow {
                    title: stack.title.clone(),
                    file_count: stack.file_count,
                })
                .collect(),
        }
    }
}

fn confidence_percent(confidence: f64) -> Option<u8> {
    (0.0..=1.0).contains(&confidence).then(|| (confidence * PERCENT_SCALE).round() as u8)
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
            Self::Pending | Self::Unlinked | Self::Absent => &[],
        }
    }

    pub fn sibling(&self, index: usize, target: &ReviewTarget) -> Option<ReviewTarget> {
        let layer = self.layers().get(index).filter(|layer| !layer.current)?;
        Some(ReviewTarget {
            number: layer.number?,
            title: layer.branch.clone(),
            state: None,
            verdict: None,
            section: ReviewSection::Changes,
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
