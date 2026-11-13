use std::cell::Cell;
use std::collections::{HashMap, HashSet};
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
    nodes: Vec<CommitNode>,
    layout: Vec<GraphLayoutRow>,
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
pub struct RailSegment {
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
    pub node_lane: usize,
    pub segments: Vec<RailSegment>,
}

fn edge_segment(child: &GraphLayoutRow, edge: &GraphLayoutEdge, row: usize) -> Option<RailSegment> {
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
        from_lane,
        to_lane,
        from,
        to,
        color_lane: child.lane,
        child_row: child.row,
        parent_row: edge.parent_row,
        parent_lane: edge.parent_lane,
    })
}

fn localize(row: GraphLayoutRow, local_row: usize, origin: usize) -> Result<GraphLayoutRow> {
    let edges = row
        .edges
        .into_iter()
        .map(|edge| {
            let parent_row = edge
                .parent_row
                .checked_sub(origin)
                .ok_or_else(|| Error::Validation { reason: ROW_OUTSIDE_PAGE.to_owned() })?;
            Ok(GraphLayoutEdge { parent_row, ..edge })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(GraphLayoutRow { row: local_row, edges, ..row })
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

    pub fn nodes(&self) -> &[CommitNode] {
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
                .map(|edge| edge.parent_row)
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
                children.entry(edge.parent_row).or_default().push(row.row);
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
        let mut rails: Vec<RowRail> = self.layout[start..end]
            .iter()
            .map(|row| RowRail { node_lane: row.lane, segments: Vec::new() })
            .collect();
        let blocks = self.block_reach.len().min(start.div_ceil(REACH_BLOCK_ROWS));
        let reaching = (0..blocks)
            .filter(|block| self.block_reach[*block] >= start)
            .flat_map(|block| {
                let first = block * REACH_BLOCK_ROWS;
                first..(first + REACH_BLOCK_ROWS).min(start)
            })
            .chain(start..end);
        for child_row in reaching {
            self.scanned.set(self.scanned.get() + 1);
            let child = &self.layout[child_row];
            for edge in &child.edges {
                for row in child.row.max(start)..=edge.parent_row.min(end - 1) {
                    rails[row - start].segments.extend(edge_segment(child, edge, row));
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

    fn rebuild_reach(&mut self) {
        self.block_reach.clear();
        for row in &self.layout {
            for edge in &row.edges {
                raise_reach(&mut self.block_reach, row.row, edge.parent_row);
            }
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
            .map(|(index, row)| localize(row, index, start))
            .collect::<Result<Vec<_>>>()?;
        self.widen(&rows);
        for row in &mut self.layout {
            row.row += count;
            for edge in &mut row.edges {
                edge.parent_row += count;
            }
        }
        for child in self.pending.values_mut().flatten() {
            *child += count;
        }
        self.layout.splice(0..0, rows);
        self.nodes.splice(0..0, page.nodes);
        self.origin = start;
        self.index.extend(
            self.nodes[..count]
                .iter()
                .enumerate()
                .map(|(local, node)| (node.sha.clone(), start + local)),
        );
        self.rebuild_reach();
        Ok(())
    }

    pub fn append(&mut self, page: GraphPage, node_limit: usize) -> Result<()> {
        self.admit(&page, node_limit)?;
        let first = self.nodes.len();
        let mut rows = page
            .layout
            .into_iter()
            .enumerate()
            .map(|(index, row)| localize(row, first + index, self.origin))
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
                    self.pending.entry(parent.clone()).or_default().push(first + index);
                }
            }
        }
        self.layout.append(&mut rows);
        for (index, node) in page.nodes.iter().enumerate() {
            let parent_row = first + index;
            let parent_lane = self.layout[parent_row].lane;
            if let Some(children) = self.pending.remove(&node.sha) {
                for child in children {
                    raise_reach(&mut self.block_reach, child, parent_row);
                    self.layout[child].edges.push(GraphLayoutEdge {
                        parent_sha: node.sha.clone(),
                        parent_lane,
                        parent_row,
                    });
                }
            }
        }
        let origin = self.origin;
        self.index.extend(
            page.nodes
                .iter()
                .enumerate()
                .map(|(offset, node)| (node.sha.clone(), origin + first + offset)),
        );
        self.nodes.extend(page.nodes);
        self.snapshot = Some(page.snapshot_id);
        self.cursor = page.next_cursor;
        self.has_more = page.has_more;
        Ok(())
    }
}
