use std::collections::{HashMap, HashSet};
use std::ops::Range;

use shared_errors::{Error, Result};
use shared_types::{CommitNode, GraphCursor, GraphLayoutEdge, GraphLayoutRow, GraphPage};

const SNAPSHOT_MOVED: &str = "history page belongs to another snapshot";
const NODE_LIMIT_EXCEEDED: &str = "history page exceeds the node limit";
const DUPLICATE_COMMIT: &str = "history page repeats a loaded commit";
const LAYOUT_MISMATCH: &str = "history page layout does not match its commits";

#[derive(Debug, Default)]
pub struct GraphRows {
    snapshot: Option<String>,
    cursor: Option<GraphCursor>,
    has_more: bool,
    nodes: Vec<CommitNode>,
    layout: Vec<GraphLayoutRow>,
    loaded: HashSet<String>,
    pending: HashMap<String, Vec<usize>>,
    longest_edge: usize,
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
    Some(RailSegment { from_lane, to_lane, from, to, color_lane: child.lane })
}

impl GraphRows {
    pub fn nodes(&self) -> &[CommitNode] {
        &self.nodes
    }

    pub fn layout(&self) -> &[GraphLayoutRow] {
        &self.layout
    }

    pub fn cursor(&self) -> Option<&GraphCursor> {
        self.cursor.as_ref()
    }

    pub fn has_more(&self) -> bool {
        self.snapshot.is_none() || self.has_more
    }

    pub fn rails(&self, window: Range<usize>) -> Vec<RowRail> {
        let end = window.end.min(self.layout.len());
        let start = window.start.min(end);
        let mut rails: Vec<RowRail> = self.layout[start..end]
            .iter()
            .map(|row| RowRail { node_lane: row.lane, segments: Vec::new() })
            .collect();
        let first_child = start.saturating_sub(self.longest_edge);
        for child in &self.layout[first_child..end] {
            for edge in &child.edges {
                for row in child.row.max(start)..=edge.parent_row.min(end - 1) {
                    rails[row - start].segments.extend(edge_segment(child, edge, row));
                }
            }
        }
        rails
    }

    pub fn append(&mut self, page: GraphPage, node_limit: usize) -> Result<()> {
        if self.snapshot.as_ref().is_some_and(|loaded| *loaded != page.snapshot_id) {
            return Err(Error::GraphCursorRejected {
                snapshot_id: page.snapshot_id,
                detail: SNAPSHOT_MOVED.to_owned(),
            });
        }
        let first = self.nodes.len();
        if first + page.nodes.len() > node_limit {
            return Err(Error::Validation { reason: NODE_LIMIT_EXCEEDED.to_owned() });
        }
        if page.layout.len() != page.nodes.len() {
            return Err(Error::Validation { reason: LAYOUT_MISMATCH.to_owned() });
        }
        let mut incoming = HashSet::new();
        if page
            .nodes
            .iter()
            .any(|node| self.loaded.contains(&node.sha) || !incoming.insert(&node.sha))
        {
            return Err(Error::Validation { reason: DUPLICATE_COMMIT.to_owned() });
        }
        let mut rows: Vec<GraphLayoutRow> = page
            .layout
            .into_iter()
            .enumerate()
            .map(|(index, row)| GraphLayoutRow { row: first + index, ..row })
            .collect();
        for row in &rows {
            for edge in &row.edges {
                self.longest_edge = self.longest_edge.max(edge.parent_row.saturating_sub(row.row));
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
                    self.longest_edge = self.longest_edge.max(parent_row - child);
                    self.layout[child].edges.push(GraphLayoutEdge {
                        parent_sha: node.sha.clone(),
                        parent_lane,
                        parent_row,
                    });
                }
            }
        }
        self.loaded.extend(page.nodes.iter().map(|node| node.sha.clone()));
        self.nodes.extend(page.nodes);
        self.snapshot = Some(page.snapshot_id);
        self.cursor = page.next_cursor;
        self.has_more = page.has_more;
        Ok(())
    }
}
