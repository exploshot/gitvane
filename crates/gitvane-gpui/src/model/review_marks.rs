use std::collections::{HashMap, HashSet};

use shared_types::review_marks::ReviewMarkSet;
use shared_types::{ReviewAnalysisScope, ReviewNodeId};

pub struct ReviewMarksSnapshot {
    pub scope: ReviewAnalysisScope,
    pub file_ids: HashMap<String, String>,
    pub marks: ReviewMarkSet,
}

#[derive(Debug, Default)]
pub struct ReviewMarks {
    scope: Option<ReviewAnalysisScope>,
    file_ids: HashMap<String, String>,
    reviewed_ids: HashSet<String>,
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
        self.file_id(path).is_some_and(|id| self.reviewed_ids.contains(id))
    }

    pub fn apply_snapshot(&mut self, snapshot: ReviewMarksSnapshot) {
        self.scope = Some(snapshot.scope);
        self.file_ids = snapshot.file_ids;
        self.apply_set(&snapshot.marks);
    }

    pub fn apply_set(&mut self, marks: &ReviewMarkSet) {
        self.reviewed_ids = marks
            .current
            .iter()
            .filter_map(|mark| match &mark.node_id {
                ReviewNodeId::File { file_id } => Some(file_id.clone()),
                ReviewNodeId::Section { .. } => None,
            })
            .collect();
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}
