use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ops::Range;

use shared_errors::{Error, Result};
use shared_types::{
    CommitNode, GraphCursor, GraphHoverLineage, GraphLayoutEdge, GraphLayoutRow, GraphPage,
};

const SNAPSHOT_MOVED: &str = "history page belongs to another snapshot";
const NODE_LIMIT_EXCEEDED: &str = "history page exceeds the node limit";
const DUPLICATE_COMMIT: &str = "history page repeats a loaded commit";
const LAYOUT_MISMATCH: &str = "history page layout does not match its commits";
const ROW_OUTSIDE_PAGE: &str = "history page layout row lies outside its page";
const REACH_BLOCK_ROWS: usize = 256;
const MAX_GRAPH_LANES: usize = u16::MAX as usize;
const LANE_OVERFLOW: &str = "history page lane exceeds the graph lane limit";
const OPEN_LANES_INVALID: &str = "history page open lanes do not match its commits";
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
    open_lanes: BTreeMap<usize, BTreeMap<String, usize>>,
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

fn open_segment(
    child: &GraphLayoutRow,
    lane: usize,
    row: usize,
    origin: usize,
    parent_row: usize,
) -> RailSegment {
    let at_child = row == child.row;
    RailSegment {
        style: RailStyle::Committed,
        from_lane: if at_child { child.lane } else { lane },
        to_lane: lane,
        from: if at_child { RailLevel::Center } else { RailLevel::Top },
        to: RailLevel::Bottom,
        color_lane: child.lane,
        child_row: child.row - origin,
        parent_row: parent_row - origin,
        parent_lane: lane,
    }
}

pub(crate) fn open_lanes_valid(page: &GraphPage) -> bool {
    if page.open_lanes.is_empty() {
        return true;
    }
    let parent_total: usize = page.nodes.iter().map(|node| node.parents.len()).sum();
    let rows: HashMap<&str, (&CommitNode, &GraphLayoutRow)> =
        page.nodes.iter().zip(&page.layout).map(|pair| (pair.0.sha.as_str(), pair)).collect();
    page.open_lanes.iter().all(|(child, parents)| {
        rows.get(child.as_str()).is_some_and(|(node, row)| {
            parents.iter().all(|(parent, lane)| {
                node.parents.iter().skip(1).any(|candidate| candidate == parent)
                    && !row.edges.iter().any(|edge| edge.parent_sha == *parent)
                    && *lane <= parent_total
            })
        })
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

    pub fn lineage_rows(&self, sha: &str, mode: GraphHoverLineage) -> Option<HashSet<usize>> {
        if mode == GraphHoverLineage::Off {
            return None;
        }
        let target = self.index_of(sha)?;
        let mut lineage = HashSet::from([target]);
        if mode != GraphHoverLineage::Descendants {
            for row in target..self.layout.len() {
                if lineage.contains(&row) {
                    lineage.extend(self.parent_rows(row));
                }
            }
        }
        if mode != GraphHoverLineage::Ancestors {
            let mut descendants = HashSet::from([target]);
            for row in (0..target).rev() {
                if self.parent_rows(row).any(|parent| descendants.contains(&parent)) {
                    descendants.insert(row);
                }
            }
            lineage.extend(descendants);
        }
        let open_rows: HashSet<usize> =
            self.open_edges().map(|(child_row, _)| child_row - self.origin).collect();
        if lineage.iter().any(|row| open_rows.contains(row)) {
            lineage.insert(self.layout.len());
        }
        Some(lineage)
    }

    fn parent_rows(&self, row: usize) -> impl Iterator<Item = usize> + '_ {
        self.layout[row].edges.iter().map(|edge| edge.parent_row - self.origin)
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
        if !rails.is_empty() {
            self.extend_open_lanes(&mut rails, first_row, last_row);
        }
        rails
    }

    fn open_edges(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let first_parent = self.pending.iter().flat_map(move |(sha, children)| {
            children
                .iter()
                .filter(move |child| self.nodes[**child - self.origin].parents.first() == Some(sha))
                .map(|child| (*child, self.layout[*child - self.origin].lane))
        });
        let later_parent = self
            .open_lanes
            .iter()
            .flat_map(|(row, parents)| parents.values().map(|lane| (*row, *lane)));
        first_parent.chain(later_parent)
    }

    fn extend_open_lanes(&self, rails: &mut [RowRail], first_row: usize, last_row: usize) {
        let beyond = self.origin + self.layout.len();
        for (child_row, lane) in self.open_edges().filter(|(child, _)| *child <= last_row) {
            let child = &self.layout[child_row - self.origin];
            let free_rows = (child_row + 1..=last_row).take_while(|row| {
                self.scanned.set(self.scanned.get() + 1);
                self.layout[row - self.origin].lane != lane
            });
            for row in (child_row..child_row + 1).chain(free_rows).filter(|row| *row >= first_row) {
                rails[row - first_row].segments.push(open_segment(
                    child,
                    lane,
                    row,
                    self.origin,
                    beyond,
                ));
            }
        }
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

    fn widen(&mut self, rows: &[GraphLayoutRow]) -> Result<()> {
        for row in rows {
            let widest = row.edges.iter().map(|edge| edge.parent_lane).fold(row.lane, usize::max);
            if widest >= MAX_GRAPH_LANES {
                return Err(Error::Validation { reason: LANE_OVERFLOW.to_owned() });
            }
            self.lane_count = self.lane_count.max(widest + 1);
        }
        Ok(())
    }

    pub fn prepend(&mut self, page: GraphPage, node_limit: usize) -> Result<()> {
        self.admit(&page, node_limit)?;
        if !open_lanes_valid(&page) {
            return Err(Error::Validation { reason: OPEN_LANES_INVALID.to_owned() });
        }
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
        self.widen(&rows)?;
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

    pub fn append(&mut self, mut page: GraphPage, node_limit: usize) -> Result<()> {
        self.admit(&page, node_limit)?;
        if !open_lanes_valid(&page) {
            return Err(Error::Validation { reason: OPEN_LANES_INVALID.to_owned() });
        }
        let first = self.nodes.len();
        let origin = self.origin;
        let rows = page
            .layout
            .into_iter()
            .enumerate()
            .map(|(offset, row)| placed(row, origin + first + offset, origin))
            .collect::<Result<Vec<_>>>()?;
        self.widen(&rows)?;
        for row in &rows {
            for edge in &row.edges {
                raise_reach(&mut self.block_reach, row.row, edge.parent_row);
            }
        }
        for (index, node) in page.nodes.iter().enumerate() {
            if let Some(parents) = page.open_lanes.remove(&node.sha) {
                for lane in parents.values() {
                    self.lane_count = self.lane_count.max(lane + 1);
                }
                self.open_lanes.insert(origin + first + index, parents);
            }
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
                    if let Some(parents) = self.open_lanes.get_mut(&child) {
                        parents.remove(&node.sha);
                    }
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
