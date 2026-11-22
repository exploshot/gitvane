use std::collections::HashSet;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct GraphHover {
    pub sha: String,
    lineage: Rc<HashSet<usize>>,
    exempt: Option<usize>,
}

impl GraphHover {
    pub fn new(sha: String, lineage: HashSet<usize>) -> Self {
        Self { sha, lineage: Rc::new(lineage), exempt: None }
    }

    pub fn exempting(&self, row: usize) -> Self {
        Self { exempt: Some(row), ..self.clone() }
    }

    pub fn dims(&self, row: usize) -> bool {
        self.exempt != Some(row) && !self.lineage.contains(&row)
    }
}
