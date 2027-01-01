use std::collections::{BTreeMap, BTreeSet, HashMap};

use shared_errors::{Error, Result};
use shared_types::{CommitNode, GraphLayoutEdge, GraphLayoutRow};

type LayoutBatch = (Vec<GraphLayoutRow>, Vec<(u64, GraphLayoutEdge)>);

#[derive(Default)]
pub struct IncrementalGraphLayout {
    occupied: HashMap<String, BTreeSet<usize>>,
    free: BTreeSet<usize>,
    lane_count: usize,
    pending: HashMap<String, Vec<(usize, usize)>>,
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
        let mut layout = Self::default();
        if let Some(sha) = pin {
            layout.lane_count = 1;
            layout.occupy(0, sha);
        }
        layout
    }

    pub fn open_lanes(
        &self,
        rows: &[GraphLayoutRow],
    ) -> Result<BTreeMap<String, BTreeMap<String, usize>>> {
        let mut lanes = BTreeMap::<String, BTreeMap<String, usize>>::new();
        for (parent, edges) in &self.pending {
            for &(child_row, lane) in edges {
                let child =
                    rows.get(child_row).ok_or_else(|| invalid("open lane child is missing"))?;
                if child.lane != lane {
                    lanes.entry(child.sha.clone()).or_default().insert(parent.clone(), lane);
                }
            }
        }
        Ok(lanes)
    }

    fn take_free_lane(&mut self) -> usize {
        match self.free.pop_first() {
            Some(lane) => lane,
            None => {
                let lane = self.lane_count;
                self.lane_count += 1;
                lane
            }
        }
    }

    fn occupy(&mut self, lane: usize, sha: &str) {
        self.free.remove(&lane);
        self.occupied.entry(sha.to_owned()).or_default().insert(lane);
    }

    pub fn push_batch(
        &mut self,
        start: u64,
        nodes: &[CommitNode],
        contains: &dyn Fn(&str) -> Result<bool>,
    ) -> Result<LayoutBatch> {
        self.push_inputs(start, nodes, contains)
    }

    pub fn push_compact_batch(
        &mut self,
        start: u64,
        nodes: &[(String, Vec<String>)],
        contains: &dyn Fn(&str) -> Result<bool>,
    ) -> Result<LayoutBatch> {
        self.push_inputs(start, nodes, contains)
    }

    fn push_inputs<N: LayoutInput>(
        &mut self,
        start: u64,
        nodes: &[N],
        contains: &dyn Fn(&str) -> Result<bool>,
    ) -> Result<LayoutBatch> {
        let first = usize::try_from(start).map_err(|_| invalid("history layout row overflows"))?;
        if first != self.next_row {
            return Err(invalid("history layout batch is out of order"));
        }
        let mut rows = Vec::with_capacity(nodes.len());
        let mut resolved = Vec::new();
        for node in nodes {
            let sha = node.sha();
            let row = self.next_row;
            let lane = match self.occupied.get(sha).and_then(|lanes| lanes.first().copied()) {
                Some(lane) => lane,
                None => self.take_free_lane(),
            };
            if let Some(lanes) = self.occupied.remove(sha) {
                self.free.extend(lanes);
            }
            self.free.insert(lane);
            if let Some(children) = self.pending.remove(sha) {
                for (child, _) in children {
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
                let edge_lane = if index == 0 {
                    self.occupy(lane, parent);
                    lane
                } else if let Some(reserved) = self.occupied.get(parent) {
                    reserved
                        .first()
                        .copied()
                        .ok_or_else(|| invalid("occupied parent has no lane"))?
                } else {
                    let free = self.take_free_lane();
                    self.occupy(free, parent);
                    free
                };
                self.pending.entry(parent.clone()).or_default().push((row, edge_lane));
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
