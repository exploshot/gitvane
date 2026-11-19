use std::collections::{BTreeSet, HashMap};

use shared_types::review_marks::ReviewMarkSet;
use shared_types::{ReviewAnalysisScope, ReviewNodeId};

use super::NodeProgress;

pub type MarkChange = (ReviewNodeId, bool);

pub struct ReviewMarksSnapshot {
    pub scope: ReviewAnalysisScope,
    pub file_ids: HashMap<String, String>,
    pub marks: ReviewMarkSet,
}

#[derive(Debug, Default)]
pub struct ReviewMarks {
    scope: Option<ReviewAnalysisScope>,
    file_ids: HashMap<String, String>,
    reviewed: BTreeSet<ReviewNodeId>,
}

impl ReviewMarks {
    pub fn available(&self) -> bool {
        self.scope.is_some()
    }

    pub fn scope(&self) -> Option<&ReviewAnalysisScope> {
        self.scope.as_ref()
    }

    pub fn file_id(&self, path: &str) -> Option<&str> {
        self.file_ids.get(path).map(String::as_str)
    }

    pub fn is_reviewed(&self, path: &str) -> bool {
        self.file_id(path).is_some_and(|file_id| self.file_marked(file_id))
    }

    pub fn progress(&self, nodes: &[ReviewNodeId]) -> NodeProgress {
        NodeProgress {
            reviewed: nodes.iter().filter(|node| self.covers(node)).count(),
            total: nodes.len(),
        }
    }

    pub fn file_changes(&self, file_id: &str) -> Vec<MarkChange> {
        if !self.file_marked(file_id) {
            return vec![(file_node(file_id), true)];
        }
        self.reviewed
            .iter()
            .filter(|node| node_file(node) == file_id)
            .map(|node| (node.clone(), false))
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
            .filter(|node| self.reviewed.contains(*node) != reviewed)
            .map(|node| (node.clone(), reviewed))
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
                    changes.push((file_node(file_id), true));
                }
            } else if self.file_marked(file_id) {
                changes.push((file_node(file_id), false));
                changes.extend(
                    siblings
                        .into_iter()
                        .filter(|sibling| {
                            !nodes.contains(sibling) && !self.reviewed.contains(sibling)
                        })
                        .map(|sibling| (sibling, true)),
                );
            }
        }
        changes
    }

    pub fn apply_snapshot(&mut self, snapshot: ReviewMarksSnapshot) {
        self.scope = Some(snapshot.scope);
        self.file_ids = snapshot.file_ids;
        self.apply_set(&snapshot.marks);
    }

    pub fn apply_set(&mut self, marks: &ReviewMarkSet) {
        self.reviewed = marks.current.iter().map(|mark| mark.node_id.clone()).collect();
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn file_marked(&self, file_id: &str) -> bool {
        self.reviewed.contains(&file_node(file_id))
    }

    fn covers(&self, node: &ReviewNodeId) -> bool {
        self.reviewed.contains(node) || self.file_marked(node_file(node))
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
