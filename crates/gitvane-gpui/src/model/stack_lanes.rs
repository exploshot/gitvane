use std::collections::HashMap;
use std::rc::Rc;

use shared_types::{StackEdge, StackNode};
use workspace_runtime::graph_rows::{RailLevel, RailSegment, RailStyle, RowRail};

use crate::model::{BranchColor, DisplayRail};

fn primary_parent(nodes: &[StackNode], edges: &[StackEdge], index: usize) -> Option<usize> {
    let name = &nodes[index].branch_name;
    let edge = edges.iter().find(|edge| edge.primary && &edge.child_branch == name)?;
    nodes.iter().position(|node| node.branch_name == edge.parent_branch)
}

fn preorder(nodes: &[StackNode], edges: &[StackEdge]) -> Vec<usize> {
    let parents: Vec<Option<usize>> =
        (0..nodes.len()).map(|index| primary_parent(nodes, edges, index)).collect();
    let mut order = Vec::with_capacity(parents.len());
    let mut pending: Vec<usize> =
        (0..parents.len()).rev().filter(|index| parents[*index].is_none()).collect();
    while let Some(index) = pending.pop() {
        order.push(index);
        pending.extend((0..parents.len()).rev().filter(|child| parents[*child] == Some(index)));
    }
    let seen = order.clone();
    order.extend((0..parents.len()).filter(|index| !seen.contains(index)));
    order
}

fn flip(level: RailLevel) -> RailLevel {
    match level {
        RailLevel::Top => RailLevel::Bottom,
        RailLevel::Center => RailLevel::Center,
        RailLevel::Bottom => RailLevel::Top,
    }
}

fn segment(
    row: usize,
    (from_lane, to_lane): (usize, usize),
    from: RailLevel,
    to: RailLevel,
) -> RailSegment {
    RailSegment {
        style: RailStyle::Committed,
        from_lane,
        to_lane,
        from: flip(from),
        to: flip(to),
        color_lane: from_lane.max(to_lane),
        child_row: row,
        parent_row: row,
        parent_lane: to_lane,
    }
}

pub fn stack_rails(nodes: &[StackNode], edges: &[StackEdge]) -> Vec<(usize, RowRail)> {
    let order = preorder(nodes, edges);
    let mut waiting: Vec<Option<usize>> = Vec::new();
    let mut rows: Vec<(usize, RowRail)> = Vec::with_capacity(order.len());
    for (position, &index) in order.iter().rev().enumerate() {
        let row = order.len() - 1 - position;
        let arrivals: Vec<usize> = waiting
            .iter()
            .enumerate()
            .filter(|(_, slot)| **slot == Some(index))
            .map(|(lane, _)| lane)
            .collect();
        let node_lane = match arrivals.first() {
            Some(lane) => *lane,
            None => match waiting.iter().position(Option::is_none) {
                Some(lane) => lane,
                None => {
                    waiting.push(None);
                    waiting.len() - 1
                }
            },
        };
        let mut segments: Vec<RailSegment> = waiting
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.is_some_and(|waited| waited != index))
            .map(|(lane, _)| segment(row, (lane, lane), RailLevel::Top, RailLevel::Bottom))
            .collect();
        for &lane in &arrivals {
            segments.push(segment(row, (lane, lane), RailLevel::Top, RailLevel::Center));
            if lane != node_lane {
                segments.push(segment(
                    row,
                    (lane, node_lane),
                    RailLevel::Center,
                    RailLevel::Center,
                ));
            }
            waiting[lane] = None;
        }
        if let Some(parent) = primary_parent(nodes, edges, index) {
            waiting[node_lane] = Some(parent);
            segments.push(segment(
                row,
                (node_lane, node_lane),
                RailLevel::Center,
                RailLevel::Bottom,
            ));
        }
        rows.push((index, RowRail { style: RailStyle::Committed, node_lane, segments }));
    }
    rows.reverse();
    rows
}

pub fn stack_display_rails(
    nodes: &[StackNode],
    edges: &[StackEdge],
    default_branch: Option<&str>,
) -> Vec<(usize, DisplayRail)> {
    let mut active: HashMap<usize, BranchColor> = HashMap::new();
    let colors: Vec<BranchColor> =
        nodes.iter().map(|node| BranchColor::new(&node.branch_name, default_branch)).collect();
    let mut rows: Vec<_> = stack_rails(nodes, edges)
        .into_iter()
        .enumerate()
        .rev()
        .map(|(row, (index, rail))| {
            let node = colors[index].clone();
            let segments = rail
                .segments
                .iter()
                .map(|segment| {
                    if segment.color_lane == rail.node_lane {
                        Some(node.clone())
                    } else {
                        active.get(&segment.color_lane).cloned()
                    }
                })
                .collect();
            active.insert(rail.node_lane, node.clone());
            let display =
                DisplayRail::new(rail, row, Rc::default()).with_colors(Some(node), segments);
            (index, display)
        })
        .collect();
    rows.reverse();
    rows
}
