use std::collections::HashSet;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct GraphHover {
    pub sha: String,
    lineage: Rc<HashSet<usize>>,
}

impl GraphHover {
    pub fn new(sha: String, lineage: HashSet<usize>) -> Self {
        Self { sha, lineage: Rc::new(lineage) }
    }

    pub fn dims(&self, row: usize) -> bool {
        !self.lineage.contains(&row)
    }
}
