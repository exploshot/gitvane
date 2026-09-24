use std::collections::HashMap;

use shared_errors::{Error, Result};
use shared_types::{CommitNode, GraphLayoutEdge, GraphLayoutRow};

#[derive(Default)]
pub struct IncrementalGraphLayout {
    lanes: Vec<Option<String>>,
    pending: HashMap<String, Vec<usize>>,
    next_row: usize,
}

trait LayoutInput {
    fn sha(&self) -> &str;
    fn parents(&self) -> &[String];
}

impl LayoutInput for CommitNode {
    fn sha(&self) -> &str {
        &self.sha
    }

    fn parents(&self) -> &[String] {
        &self.parents
    }
}

impl LayoutInput for (String, Vec<String>) {
    fn sha(&self) -> &str {
        &self.0
    }

    fn parents(&self) -> &[String] {
        &self.1
    }
}

impl IncrementalGraphLayout {
    pub fn with_pin(pin: Option<&str>) -> Self {
        Self {
            lanes: match pin {
                Some(sha) => vec![Some(sha.to_owned())],
                None => Vec::new(),
            },
            pending: HashMap::new(),
            next_row: 0,
        }
    }

    pub fn push_batch(
        &mut self,
        start: u64,
        nodes: &[CommitNode],
        contains: &dyn Fn(&str) -> Result<bool>,
    ) -> Result<(Vec<GraphLayoutRow>, Vec<(u64, GraphLayoutEdge)>)> {
        self.push_inputs(start, nodes, contains)
    }

    pub fn push_compact_batch(
        &mut self,
        start: u64,
        nodes: &[(String, Vec<String>)],
        contains: &dyn Fn(&str) -> Result<bool>,
    ) -> Result<(Vec<GraphLayoutRow>, Vec<(u64, GraphLayoutEdge)>)> {
        self.push_inputs(start, nodes, contains)
    }

    fn push_inputs<N: LayoutInput>(
        &mut self,
        start: u64,
        nodes: &[N],
        contains: &dyn Fn(&str) -> Result<bool>,
    ) -> Result<(Vec<GraphLayoutRow>, Vec<(u64, GraphLayoutEdge)>)> {
        let first = usize::try_from(start).map_err(|_| invalid("history layout row overflows"))?;
        if first != self.next_row {
            return Err(invalid("history layout batch is out of order"));
        }
        let mut rows = Vec::with_capacity(nodes.len());
        let mut resolved = Vec::new();
        for node in nodes {
            let sha = node.sha();
            let row = self.next_row;
            let available = self
                .lanes
                .iter()
                .position(|occupant| occupant.as_deref() == Some(sha))
                .or_else(|| self.lanes.iter().position(Option::is_none));
            let lane = match available {
                Some(lane) => lane,
                None => {
                    self.lanes.push(None);
                    self.lanes.len() - 1
                }
            };
            for occupant in &mut self.lanes {
                if occupant.as_deref() == Some(sha) {
                    *occupant = None;
                }
            }
            if let Some(children) = self.pending.remove(sha) {
                for child in children {
                    resolved.push((
                        child as u64,
                        GraphLayoutEdge {
                            parent_sha: sha.to_owned(),
                            parent_lane: lane,
                            parent_row: row,
                        },
                    ));
                }
            }
            for (index, parent) in node.parents().iter().enumerate() {
                if !contains(parent)? {
                    continue;
                }
                self.pending.entry(parent.clone()).or_default().push(row);
                if index == 0 {
                    self.lanes[lane] = Some(parent.clone());
                } else if !self.lanes.iter().any(|occupant| occupant.as_ref() == Some(parent)) {
                    if let Some(free) = self.lanes.iter().position(Option::is_none) {
                        self.lanes[free] = Some(parent.clone());
                    } else {
                        self.lanes.push(Some(parent.clone()));
                    }
                }
            }
            rows.push(GraphLayoutRow { sha: sha.to_owned(), row, lane, edges: Vec::new() });
            self.next_row = self
                .next_row
                .checked_add(1)
                .ok_or_else(|| invalid("history layout row overflows"))?;
        }
        Ok((rows, resolved))
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
