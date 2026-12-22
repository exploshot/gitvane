use std::collections::{BTreeMap, BTreeSet};

use shared_types::stack::{Stack, StackNode};
use shared_types::{DiffSide, ReviewAnalysisManifest, ReviewAnalysisPage, ReviewFile};

use super::provider_review::ReviewTarget;
use crate::copy;

const PERCENT_SCALE: f64 = 100.0;
const GROUP_VISIBLE_LIMIT: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionNote {
    pub title: String,
    pub explanation: String,
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileNotes {
    pub explanation: String,
    pub sections: Vec<SectionNote>,
}

fn file_notes(file: &ReviewFile) -> FileNotes {
    let sections = file.section_tree.iter().flat_map(|tree| tree.sections.iter());
    FileNotes {
        explanation: file.explanation.clone(),
        sections: sections
            .map(|section| SectionNote {
                title: section.title.clone(),
                explanation: section.explanation.clone(),
                line: section
                    .changed_line_ranges
                    .iter()
                    .find(|anchor| anchor.side == DiffSide::New)
                    .map(|anchor| anchor.line_start),
            })
            .collect(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewGroupRow {
    pub order: u32,
    pub title: String,
    pub why: String,
    pub paths: Vec<String>,
    pub notes: BTreeMap<String, FileNotes>,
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
            notes: page.files.iter().map(|file| (file.path.clone(), file_notes(file))).collect(),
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

    pub fn notes(&self, path: &str) -> Option<&FileNotes> {
        self.groups.get(self.selected_group?)?.notes.get(path)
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
            .flat_map(|group| group.paths.iter())
            .map(String::as_str)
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
