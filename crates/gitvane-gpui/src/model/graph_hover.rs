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

#[derive(Debug, Default)]
pub struct HoverTrack {
    shown: Option<GraphHover>,
    target: Option<String>,
    epoch: u64,
}

impl HoverTrack {
    pub fn shown(&self) -> Option<&GraphHover> {
        self.shown.as_ref()
    }

    pub fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    pub fn aim(&mut self, target: Option<String>) -> Option<u64> {
        self.epoch += 1;
        self.target = target;
        (self.target.is_some() || self.shown.is_some()).then_some(self.epoch)
    }

    pub fn show(&mut self, epoch: u64, hover: Option<GraphHover>) -> bool {
        let current = epoch == self.epoch;
        if current {
            self.shown = hover;
        }
        current
    }

    pub fn leave(&mut self) {
        self.aim(None);
        self.shown = None;
    }

    pub fn refresh(&mut self, hover_for: impl Fn(&str) -> Option<GraphHover>) {
        if self.shown.is_some() {
            self.shown = self.target.as_deref().and_then(hover_for);
        }
    }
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
