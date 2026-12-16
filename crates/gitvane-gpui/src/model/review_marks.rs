use std::collections::{BTreeSet, HashMap};

use shared_types::review_marks::ReviewMarkSet;
use shared_types::{ReviewAnalysisScope, ReviewNodeId};

use super::NodeProgress;

pub type MarkChange = (ReviewNodeId, bool);

pub struct ReviewMarksSnapshot {
    pub scope: ReviewAnalysisScope,
    pub paths: HashMap<String, String>,
    pub marks: ReviewMarkSet,
}

#[derive(Debug, Default)]
pub struct ReviewMarks {
    scope: Option<ReviewAnalysisScope>,
    paths: HashMap<String, String>,
    reviewed: BTreeSet<ReviewNodeId>,
}

impl ReviewMarks {
    pub fn available(&self) -> bool {
        self.scope.is_some()
    }

    pub fn scope(&self) -> Option<&ReviewAnalysisScope> {
        self.scope.as_ref()
    }

    pub fn is_reviewed(&self, path: &str) -> bool {
        self.reviewed.contains(&file_node(path))
    }

    pub fn progress(&self, nodes: &[ReviewNodeId]) -> NodeProgress {
        NodeProgress {
            reviewed: nodes.iter().filter(|node| self.covers(node)).count(),
            total: nodes.len(),
        }
    }

    pub fn file_changes(&self, path: &str) -> Vec<MarkChange> {
        if !self.is_reviewed(path) {
            return vec![(file_node(path), true)];
        }
        let sections = self
            .reviewed
            .iter()
            .filter(|node| self.paths.get(node_file(node)).is_some_and(|owner| owner == path));
        std::iter::once(file_node(path))
            .chain(sections.cloned())
            .map(|node| (node, false))
            .collect()
    }

    pub fn card_changes(
        &self,
        nodes: &[ReviewNodeId],
        file_sections: &dyn Fn(&str) -> Vec<ReviewNodeId>,
    ) -> Vec<MarkChange> {
        let reviewed = !self.progress(nodes).complete();
        let mut changes: Vec<MarkChange> = nodes
            .iter()
            .filter(|node| self.reviewed.contains(&self.canonical(node)) != reviewed)
            .map(|node| (self.canonical(node), reviewed))
            .collect();
        let files: BTreeSet<&str> = nodes
            .iter()
            .map(node_file)
            .filter(|file_id| !nodes.contains(&file_node(file_id)))
            .collect();
        for file_id in files {
            let siblings = file_sections(file_id);
            if reviewed {
                let complete =
                    siblings.iter().all(|sibling| nodes.contains(sibling) || self.covers(sibling));
                if complete && !self.file_marked(file_id) {
                    changes.push((self.canonical_file(file_id), true));
                }
            } else if self.file_marked(file_id) {
                changes.extend(
                    siblings
                        .into_iter()
                        .filter(|sibling| {
                            !nodes.contains(sibling) && !self.reviewed.contains(sibling)
                        })
                        .map(|sibling| (sibling, true)),
                );
                changes.push((self.canonical_file(file_id), false));
            }
        }
        changes
    }

    pub fn apply_snapshot(&mut self, snapshot: ReviewMarksSnapshot) {
        self.scope = Some(snapshot.scope);
        self.paths = snapshot.paths;
        self.apply_set(&snapshot.marks);
    }

    pub fn apply_set(&mut self, marks: &ReviewMarkSet) {
        self.reviewed = marks.current.iter().map(|mark| mark.node_id.clone()).collect();
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn canonical_file(&self, file_id: &str) -> ReviewNodeId {
        file_node(self.paths.get(file_id).map_or(file_id, String::as_str))
    }

    fn canonical(&self, node: &ReviewNodeId) -> ReviewNodeId {
        match node {
            ReviewNodeId::File { file_id } => self.canonical_file(file_id),
            ReviewNodeId::Section { .. } => node.clone(),
        }
    }

    fn file_marked(&self, file_id: &str) -> bool {
        self.reviewed.contains(&self.canonical_file(file_id))
    }

    fn covers(&self, node: &ReviewNodeId) -> bool {
        self.reviewed.contains(&self.canonical(node)) || self.file_marked(node_file(node))
    }
}

fn file_node(file_id: &str) -> ReviewNodeId {
    ReviewNodeId::File { file_id: file_id.to_owned() }
}

pub fn node_file(node: &ReviewNodeId) -> &str {
    match node {
        ReviewNodeId::File { file_id } | ReviewNodeId::Section { file_id, .. } => file_id,
    }
}
