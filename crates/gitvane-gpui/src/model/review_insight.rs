use std::collections::BTreeMap;

use shared_types::stack::{Stack, StackNode};
use shared_types::{NormalizedPullRequest, ReviewAnalysisManifest, ReviewAnalysisPage};

use super::provider_review::ReviewTarget;
use crate::copy;

const PERCENT_SCALE: f64 = 100.0;
const GROUP_VISIBLE_LIMIT: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewGroupRow {
    pub order: u32,
    pub title: String,
    pub why: String,
    pub paths: Vec<String>,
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
            paths: page.files.iter().map(|file| file.path.clone()).collect(),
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

    pub fn select_group(&mut self, index: usize) {
        self.selected_group = (self.selected_group != Some(index)).then_some(index);
    }

    pub fn selected_group(&self) -> Option<usize> {
        self.selected_group
    }

    pub fn selected_paths(&self) -> impl Iterator<Item = &str> {
        self.selected_group
            .and_then(|index| self.groups.get(index))
            .into_iter()
            .flat_map(|group| group.paths.iter())
            .map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewStackLayer {
    pub branch: String,
    pub title: String,
    pub state: Option<&'static str>,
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
                    title: node.branch_name.clone(),
                    state: None,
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

    pub fn from_pull_requests(items: &[NormalizedPullRequest], number: u64) -> Option<Self> {
        let current = items.iter().find(|item| u64::try_from(item.number) == Ok(number))?;
        let below =
            walk(items, current, |last, item| head(item).is_some() && head(item) == base(last));
        let above =
            walk(items, current, |last, item| head(item).is_some() && base(item) == head(last));
        let layers: Vec<ReviewStackLayer> = below
            .into_iter()
            .rev()
            .chain(above.into_iter().skip(1))
            .filter_map(|item| {
                Some(ReviewStackLayer {
                    branch: head(item)?.to_owned(),
                    title: item.title.clone(),
                    state: Some(copy::REVIEW_STACK_STATE_OPEN),
                    number: u64::try_from(item.number).ok(),
                    current: item.number == current.number,
                })
            })
            .collect();
        (layers.len() > 1).then_some(Self::Layers(layers))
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
            summary: None,
            ..target.clone()
        })
    }
}

fn head(item: &NormalizedPullRequest) -> Option<&str> {
    item.display.head_branch.as_deref()
}

fn base(item: &NormalizedPullRequest) -> Option<&str> {
    item.display.base_branch.as_deref()
}

fn walk<'a>(
    items: &'a [NormalizedPullRequest],
    start: &'a NormalizedPullRequest,
    adjacent: impl Fn(&NormalizedPullRequest, &NormalizedPullRequest) -> bool,
) -> Vec<&'a NormalizedPullRequest> {
    let mut path = vec![start];
    while let Some(next) = path.last().and_then(|last| {
        items
            .iter()
            .find(|item| adjacent(last, item) && path.iter().all(|seen| seen.number != item.number))
    }) {
        path.push(next);
    }
    path
}

fn is_target(node: &StackNode, target: &ReviewTarget) -> bool {
    node.provider_binding.as_ref().is_some_and(|binding| {
        binding.change_request_number == target.number
            && binding.remote_repository_id == target.remote_id
    })
}
