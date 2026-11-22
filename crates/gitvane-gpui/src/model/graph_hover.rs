use std::collections::HashSet;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct GraphHover {
    pub sha: String,
    target: usize,
    lineage: Rc<HashSet<usize>>,
    exempt: Option<usize>,
    exempt_worktree: Option<usize>,
}

impl GraphHover {
    pub fn new(sha: String, target: usize, lineage: HashSet<usize>) -> Self {
        Self { sha, target, lineage: Rc::new(lineage), exempt: None, exempt_worktree: None }
    }

    pub fn exempting(&self, row: usize) -> Self {
        Self { exempt: Some(row), ..self.clone() }
    }

    pub fn exempting_worktree(&self, head: usize) -> Self {
        Self { exempt_worktree: Some(head), ..self.clone() }
    }

    pub fn dims(&self, row: usize) -> bool {
        !self.lineage.contains(&row)
    }

    pub fn dims_row(&self, row: usize) -> bool {
        self.exempt != Some(row) && self.dims(row)
    }

    pub fn dims_worktree(&self, head: usize) -> bool {
        self.exempt_worktree != Some(head) && (self.dims(head) || self.target < head)
    }
}
