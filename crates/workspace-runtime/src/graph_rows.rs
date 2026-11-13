use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;

use shared_errors::{Error, Result};
use shared_types::{CommitNode, GraphCursor, GraphLayoutEdge, GraphLayoutRow, GraphPage};

const SNAPSHOT_MOVED: &str = "history page belongs to another snapshot";
const NODE_LIMIT_EXCEEDED: &str = "history page exceeds the node limit";
const DUPLICATE_COMMIT: &str = "history page repeats a loaded commit";
const LAYOUT_MISMATCH: &str = "history page layout does not match its commits";
const ROW_OUTSIDE_PAGE: &str = "history page layout row lies outside its page";
const REACH_BLOCK_ROWS: usize = 256;
const PREPEND_MISALIGNED: &str = "history page does not end where the loaded rows begin";

#[derive(Debug, Default)]
pub struct GraphRows {
    snapshot: Option<String>,
    origin: usize,
    cursor: Option<GraphCursor>,
    has_more: bool,
    nodes: VecDeque<CommitNode>,
    layout: VecDeque<GraphLayoutRow>,
    index: HashMap<String, usize>,
    pending: HashMap<String, Vec<usize>>,
    block_reach: Vec<usize>,
    lane_count: usize,
    scanned: Cell<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailLevel {
    Top,
    Center,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailStyle {
    Committed,
    Pending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RailSegment {
    pub style: RailStyle,
    pub from_lane: usize,
    pub to_lane: usize,
    pub from: RailLevel,
    pub to: RailLevel,
    pub color_lane: usize,
    pub child_row: usize,
    pub parent_row: usize,
    pub parent_lane: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelatedRows {
    pub ancestors: HashSet<usize>,
    pub dimmed: HashSet<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowRail {
    pub style: RailStyle,
    pub node_lane: usize,
    pub segments: Vec<RailSegment>,
}

fn edge_segment(
    child: &GraphLayoutRow,
    edge: &GraphLayoutEdge,
    row: usize,
    origin: usize,
) -> Option<RailSegment> {
    let (from_lane, to_lane, from, to) = if row == child.row && row == edge.parent_row {
        return None;
    } else if row == child.row {
        (child.lane, child.lane, RailLevel::Center, RailLevel::Bottom)
    } else if row == edge.parent_row && child.lane == edge.parent_lane {
        (child.lane, child.lane, RailLevel::Top, RailLevel::Center)
    } else if row == edge.parent_row {
        (child.lane, edge.parent_lane, RailLevel::Center, RailLevel::Center)
    } else {
        (child.lane, child.lane, RailLevel::Top, RailLevel::Bottom)
    };
    Some(RailSegment {
        style: RailStyle::Committed,
        from_lane,
        to_lane,
        from,
        to,
        color_lane: child.lane,
        child_row: child.row - origin,
        parent_row: edge.parent_row - origin,
        parent_lane: edge.parent_lane,
    })
}

fn placed(row: GraphLayoutRow, row_number: usize, floor: usize) -> Result<GraphLayoutRow> {
    if row.edges.iter().any(|edge| edge.parent_row < floor) {
        return Err(Error::Validation { reason: ROW_OUTSIDE_PAGE.to_owned() });
    }
    Ok(GraphLayoutRow { row: row_number, ..row })
}

fn raise_reach(reach: &mut Vec<usize>, row: usize, parent_row: usize) {
    let block = row / REACH_BLOCK_ROWS;
    if reach.len() <= block {
        reach.resize(block + 1, 0);
    }
    reach[block] = reach[block].max(parent_row);
}

impl GraphRows {
    pub fn starting_at(origin: usize) -> Self {
        Self { origin, ..Self::default() }
    }

    pub fn origin(&self) -> usize {
        self.origin
    }

    pub fn snapshot(&self) -> Option<&str> {
        self.snapshot.as_deref()
    }

    pub fn nodes(&self) -> &VecDeque<CommitNode> {
        &self.nodes
    }

    pub fn cursor(&self) -> Option<&GraphCursor> {
        self.cursor.as_ref()
    }

    pub fn has_more(&self) -> bool {
        self.snapshot.is_none() || self.has_more
    }

    pub fn lane_count(&self) -> usize {
        self.lane_count
    }

    pub fn index_of(&self, sha: &str) -> Option<usize> {
        self.index.get(sha).map(|absolute| absolute - self.origin)
    }

    pub fn lane_of(&self, index: usize) -> Option<usize> {
        self.layout.get(index).map(|row| row.lane)
    }

    pub fn take_scanned(&self) -> usize {
        self.scanned.take()
    }

    pub fn related_rows(&self, sha: &str, limit: usize) -> Option<RelatedRows> {
        let target = self.index_of(sha)?;
        let mut ancestors = HashSet::new();
        let mut pending = vec![target];
        let mut complete = true;
        while let Some(row) = pending.pop() {
            if ancestors.len() >= limit {
                complete = false;
                break;
            }
            if !ancestors.insert(row) {
                continue;
            }
            let loaded: Vec<usize> = self.layout[row]
                .edges
                .iter()
                .map(|edge| edge.parent_row - self.origin)
                .filter(|parent| *parent < self.layout.len())
                .collect();
            complete &= loaded.len() == self.nodes[row].parents.len();
            pending.extend(loaded);
        }
        let dimmed = if complete {
            (0..self.nodes.len()).filter(|row| !ancestors.contains(row)).collect()
        } else {
            self.dimmed_descendants(target, &ancestors, limit)
        };
        Some(RelatedRows { ancestors, dimmed })
    }

    fn dimmed_descendants(
        &self,
        target: usize,
        ancestors: &HashSet<usize>,
        limit: usize,
    ) -> HashSet<usize> {
        let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
        for row in &self.layout {
            for edge in &row.edges {
                children
                    .entry(edge.parent_row - self.origin)
                    .or_default()
                    .push(row.row - self.origin);
            }
        }
        let mut visited = HashSet::new();
        let mut dimmed = HashSet::new();
        let mut pending = vec![target];
        while let Some(row) = pending.pop() {
            if visited.len() >= limit {
                break;
            }
            if !visited.insert(row) {
                continue;
            }
            if row != target && !ancestors.contains(&row) {
                dimmed.insert(row);
            }
            pending.extend(children.get(&row).into_iter().flatten());
        }
        dimmed
    }

    pub fn rails(&self, window: Range<usize>) -> Vec<RowRail> {
        let end = window.end.min(self.layout.len());
        let start = window.start.min(end);
        let origin = self.origin;
        let mut rails: Vec<RowRail> = self
            .layout
            .range(start..end)
            .map(|row| RowRail {
                style: RailStyle::Committed,
                node_lane: row.lane,
                segments: Vec::new(),
            })
            .collect();
        let first_row = origin + start;
        let last_row = (origin + end).saturating_sub(1);
        let blocks = self.block_reach.len().min(first_row.div_ceil(REACH_BLOCK_ROWS));
        let reaching = (0..blocks)
            .filter(|block| self.block_reach[*block] >= first_row)
            .flat_map(|block| {
                let first = block * REACH_BLOCK_ROWS;
                first.max(origin)..(first + REACH_BLOCK_ROWS).min(first_row)
            })
            .chain(first_row..origin + end);
        for child_row in reaching {
            self.scanned.set(self.scanned.get() + 1);
            let child = &self.layout[child_row - origin];
            for edge in &child.edges {
                for row in child.row.max(first_row)..=edge.parent_row.min(last_row) {
                    rails[row - first_row].segments.extend(edge_segment(child, edge, row, origin));
                }
            }
        }
        rails
    }

    fn admit(&self, page: &GraphPage, node_limit: usize) -> Result<()> {
        if self.snapshot.as_ref().is_some_and(|loaded| *loaded != page.snapshot_id) {
            return Err(Error::GraphCursorRejected {
                snapshot_id: page.snapshot_id.clone(),
                detail: SNAPSHOT_MOVED.to_owned(),
            });
        }
        if self.nodes.len() + page.nodes.len() > node_limit {
            return Err(Error::Validation { reason: NODE_LIMIT_EXCEEDED.to_owned() });
        }
        if page.layout.len() != page.nodes.len() {
            return Err(Error::Validation { reason: LAYOUT_MISMATCH.to_owned() });
        }
        let mut incoming = HashSet::new();
        if page
            .nodes
            .iter()
            .any(|node| self.index.contains_key(&node.sha) || !incoming.insert(&node.sha))
        {
            return Err(Error::Validation { reason: DUPLICATE_COMMIT.to_owned() });
        }
        Ok(())
    }

    fn widen(&mut self, rows: &[GraphLayoutRow]) {
        for row in rows {
            self.lane_count = self.lane_count.max(row.lane + 1);
        }
    }

    pub fn prepend(&mut self, page: GraphPage, node_limit: usize) -> Result<()> {
        self.admit(&page, node_limit)?;
        let count = page.nodes.len();
        let start = self
            .origin
            .checked_sub(count)
            .filter(|start| page.layout.first().is_none_or(|row| row.row == *start))
            .ok_or_else(|| Error::Validation { reason: PREPEND_MISALIGNED.to_owned() })?;
        let rows = page
            .layout
            .into_iter()
            .enumerate()
            .map(|(offset, row)| placed(row, start + offset, start))
            .collect::<Result<Vec<_>>>()?;
        self.widen(&rows);
        for row in &rows {
            for edge in &row.edges {
                raise_reach(&mut self.block_reach, row.row, edge.parent_row);
            }
        }
        for (offset, (row, node)) in rows.into_iter().zip(page.nodes).enumerate().rev() {
            self.index.insert(node.sha.clone(), start + offset);
            self.layout.push_front(row);
            self.nodes.push_front(node);
        }
        self.origin = start;
        self.scanned.set(self.scanned.get() + count);
        Ok(())
    }

    pub fn append(&mut self, page: GraphPage, node_limit: usize) -> Result<()> {
        self.admit(&page, node_limit)?;
        let first = self.nodes.len();
        let origin = self.origin;
        let rows = page
            .layout
            .into_iter()
            .enumerate()
            .map(|(offset, row)| placed(row, origin + first + offset, origin))
            .collect::<Result<Vec<_>>>()?;
        self.widen(&rows);
        for row in &rows {
            for edge in &row.edges {
                raise_reach(&mut self.block_reach, row.row, edge.parent_row);
            }
        }
        for (index, node) in page.nodes.iter().enumerate() {
            for parent in &node.parents {
                if !rows[index].edges.iter().any(|edge| edge.parent_sha == *parent) {
                    self.pending.entry(parent.clone()).or_default().push(origin + first + index);
                }
            }
        }
        self.layout.extend(rows);
        for (index, node) in page.nodes.iter().enumerate() {
            let parent_row = origin + first + index;
            let parent_lane = self.layout[first + index].lane;
            if let Some(children) = self.pending.remove(&node.sha) {
                for child in children {
                    raise_reach(&mut self.block_reach, child, parent_row);
                    self.layout[child - origin].edges.push(GraphLayoutEdge {
                        parent_sha: node.sha.clone(),
                        parent_lane,
                        parent_row,
                    });
                }
            }
        }
        self.index.extend(
            page.nodes
                .iter()
                .enumerate()
                .map(|(offset, node)| (node.sha.clone(), origin + first + offset)),
        );
        self.scanned.set(self.scanned.get() + page.nodes.len());
        self.nodes.extend(page.nodes);
        self.snapshot = Some(page.snapshot_id);
        self.cursor = page.next_cursor;
        self.has_more = page.has_more;
        Ok(())
    }
}
