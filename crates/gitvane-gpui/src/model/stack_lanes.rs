use std::rc::Rc;

use gitvane_core::stack_plan::{primary_parent, stack_order};
use shared_types::{StackEdge, StackNode};
use workspace_runtime::graph_rows::{RailLevel, RailSegment, RailStyle, RowRail};

use crate::model::DisplayRail;
use crate::theme;

const TRUNK: usize = usize::MAX;
const TRUNK_LANE: usize = 0;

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
        from,
        to,
        child_lane: from_lane,
        color_lane: from_lane.max(to_lane),
        child_row: row,
        parent_row: row,
        parent_lane: to_lane,
    }
}

pub fn stack_rails(
    nodes: &[StackNode],
    edges: &[StackEdge],
    default_branch: Option<&str>,
) -> (Vec<(usize, DisplayRail)>, RowRail) {
    let order = stack_order(nodes, edges);
    let mut waiting: Vec<Option<usize>> = Vec::new();
    let mut rows = Vec::with_capacity(order.len());
    let mut colors: Vec<Option<usize>> = Vec::new();
    for (row, &index) in order.iter().enumerate() {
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
        colors.resize(waiting.len(), None);
        let owner = theme::branch_color_index(&nodes[index].branch_name, default_branch);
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
        for segment in &mut segments {
            if let Some(color) = &colors[segment.color_lane] {
                segment.color_lane = *color;
            }
        }
        colors[node_lane] = Some(owner);
        waiting[node_lane] = primary_parent(nodes, edges, index).or(Some(TRUNK));
        let mut outgoing =
            segment(row, (node_lane, node_lane), RailLevel::Center, RailLevel::Bottom);
        outgoing.color_lane = owner;
        segments.push(outgoing);
        let rail = RowRail { style: RailStyle::Committed, node_lane, segments };
        rows.push((index, DisplayRail::new(rail, row, Rc::default()).with_node_color(owner)));
    }
    (rows, trunk_rail(order.len(), &waiting, &colors))
}

fn trunk_rail(row: usize, waiting: &[Option<usize>], colors: &[Option<usize>]) -> RowRail {
    let mut segments: Vec<RailSegment> = waiting
        .iter()
        .enumerate()
        .filter(|(_, slot)| slot.is_some())
        .flat_map(|(lane, _)| {
            let arrival = segment(row, (lane, lane), RailLevel::Top, RailLevel::Center);
            let shift = (lane != TRUNK_LANE)
                .then(|| segment(row, (lane, TRUNK_LANE), RailLevel::Center, RailLevel::Center));
            std::iter::once(arrival).chain(shift)
        })
        .collect();
    for segment in &mut segments {
        if let Some(Some(color)) = colors.get(segment.color_lane) {
            segment.color_lane = *color;
        }
    }
    RowRail { style: RailStyle::Committed, node_lane: TRUNK_LANE, segments }
}
