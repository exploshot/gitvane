use std::collections::HashSet;
use std::rc::Rc;

use shared_types::GraphHoverLineage;

#[derive(Debug, Clone)]
pub struct GraphHover {
    pub sha: String,
    target: usize,
    lineage: Rc<HashSet<usize>>,
    exempt: Option<usize>,
    exempt_worktree: bool,
    mode: GraphHoverLineage,
}

impl GraphHover {
    pub fn new(
        sha: String,
        target: usize,
        lineage: HashSet<usize>,
        mode: GraphHoverLineage,
    ) -> Self {
        Self { sha, target, lineage: Rc::new(lineage), exempt: None, exempt_worktree: false, mode }
    }

    pub fn exempting(&self, row: usize) -> Self {
        Self { exempt: Some(row), ..self.clone() }
    }

    pub fn exempting_worktree(&self) -> Self {
        Self { exempt_worktree: true, ..self.clone() }
    }

    pub fn dims(&self, row: usize) -> bool {
        !self.lineage.contains(&row)
    }

    pub fn dims_row(&self, row: usize) -> bool {
        self.exempt != Some(row) && self.dims(row)
    }

    pub fn dims_worktree(&self, head: usize) -> bool {
        let unrelated = match self.mode {
            GraphHoverLineage::Off => false,
            GraphHoverLineage::Ancestors => self.target != head,
            GraphHoverLineage::Descendants | GraphHoverLineage::Both => self.target < head,
        };
        !self.exempt_worktree && (self.dims(head) || unrelated)
    }
}
