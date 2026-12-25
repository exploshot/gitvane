use std::ops::Deref;
use std::rc::Rc;

use workspace_runtime::graph_rows::{RailLevel, RailSegment, RailStyle, RowRail};

use crate::model::{GraphHover, HALF};
use crate::theme;

const CROSSING_BISECTIONS: usize = 24;
const UNDIMMED: f32 = 1.0;

pub type Vertex = (f32, f32);
pub type Dash = [f32; 2];
pub type Span = (Vertex, Vertex);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayRail {
    rail: RowRail,
    display_row: usize,
    wip_rows: Rc<[usize]>,
    node_color: usize,
}

impl DisplayRail {
    pub fn new(rail: RowRail, display_row: usize, wip_rows: Rc<[usize]>) -> Self {
        let node_color = rail.node_lane;
        Self { rail, display_row, wip_rows, node_color }
    }

    pub fn with_node_color(mut self, color: usize) -> Self {
        self.node_color = color;
        self
    }

    pub fn widest_lane(&self) -> usize {
        let segments = self.rail.segments.iter();
        segments
            .flat_map(|segment| [segment.from_lane, segment.to_lane])
            .fold(self.rail.node_lane, usize::max)
    }

    pub fn node_color(&self) -> u32 {
        lane_color(self.node_color)
    }

    pub fn points(&self, segment: &RailSegment, height: f32) -> Vec<Vertex> {
        let display = |commit| commit + self.wip_rows.partition_point(|ordinal| *ordinal <= commit);
        let segment = RailSegment {
            child_row: display(segment.child_row),
            parent_row: display(segment.parent_row),
            ..*segment
        };
        edge_points(&segment, self.display_row, height)
    }
}

impl Deref for DisplayRail {
    type Target = RowRail;

    fn deref(&self) -> &Self::Target {
        &self.rail
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeShape {
    Circle,
    Diamond,
}

pub fn overflows(lane: usize) -> bool {
    lane >= theme::GRAPH_VISIBLE_LANES
}

pub fn node_shape(lane: usize) -> NodeShape {
    if overflows(lane) { NodeShape::Diamond } else { NodeShape::Circle }
}

pub fn lane_x(lane: usize) -> f32 {
    (lane.min(theme::GRAPH_VISIBLE_LANES) as f32 + HALF) * theme::GRAPH_LANE_WIDTH_PX
}

pub fn level_y(height: f32, level: RailLevel) -> f32 {
    match level {
        RailLevel::Top => 0.0,
        RailLevel::Center => height * HALF,
        RailLevel::Bottom => height,
    }
}

pub fn lane_color(lane: usize) -> u32 {
    theme::GRAPH_LANE_COLORS[lane % theme::GRAPH_LANE_COLORS.len()]
}

pub fn edge_dash(segment: &RailSegment) -> Option<Dash> {
    (segment.style == RailStyle::Pending
        || [segment.from_lane, segment.to_lane, segment.parent_lane].into_iter().any(overflows))
    .then_some(theme::GRAPH_OVERFLOW_DASH_PX)
}

fn lerp(a: Vertex, b: Vertex, t: f32) -> Vertex {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn curve_point(from: Vertex, to: Vertex, t: f32) -> Vertex {
    let middle = (from.1 + to.1) * HALF;
    let first = (from.0, middle);
    let second = (to.0, middle);
    let (a, b, c) = (lerp(from, first, t), lerp(first, second, t), lerp(second, to, t));
    lerp(lerp(a, b, t), lerp(b, c, t), t)
}

fn crossing(from: Vertex, to: Vertex, target: f32) -> f32 {
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    for _ in 0..CROSSING_BISECTIONS {
        let middle = (low + high) * HALF;
        if curve_point(from, to, middle).1 < target {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low + high) * HALF
}

pub fn bezier(from: Vertex, to: Vertex, window: (f32, f32)) -> Vec<Vertex> {
    (0..=theme::GRAPH_CURVE_STEPS)
        .map(|step| {
            let progress = step as f32 / theme::GRAPH_CURVE_STEPS as f32;
            curve_point(from, to, window.0 + (window.1 - window.0) * progress)
        })
        .collect()
}

pub fn spans(points: &[Vertex], dash: Option<Dash>) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut travelled = 0.0;
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let length = (b.0 - a.0).hypot(b.1 - a.1);
        if length <= 0.0 {
            continue;
        }
        let Some([on, off]) = dash else {
            spans.push((a, b));
            continue;
        };
        let mut start = 0.0;
        while start < length {
            let phase = (travelled + start) % (on + off);
            let (lit, remaining) =
                if phase < on { (true, on - phase) } else { (false, on + off - phase) };
            let end = (start + remaining).min(length);
            if lit {
                spans.push((lerp(a, b, start / length), lerp(a, b, end / length)));
            }
            start = end;
        }
        travelled += length;
    }
    spans
}

fn spans_the_edge(segment: &RailSegment) -> bool {
    segment.child_row != segment.parent_row && segment.child_lane != segment.parent_lane
}

pub fn pass_through(segment: &RailSegment, row: usize) -> Option<RailSegment> {
    (segment.child_row < row).then_some(RailSegment {
        from: RailLevel::Top,
        to: RailLevel::Bottom,
        ..*segment
    })
}

pub fn edge_points(segment: &RailSegment, row: usize, height: f32) -> Vec<Vertex> {
    if !spans_the_edge(segment) {
        return vec![
            (lane_x(segment.from_lane), level_y(height, segment.from)),
            (lane_x(segment.to_lane), level_y(height, segment.to)),
        ];
    }
    let row_y = |edge_row: usize| (edge_row as f32 - row as f32 + HALF) * height;
    let from = (lane_x(segment.child_lane), row_y(segment.child_row));
    let to = (lane_x(segment.parent_lane), row_y(segment.parent_row));
    let enter = if from.1 < 0.0 { crossing(from, to, 0.0) } else { 0.0 };
    let leave = if to.1 > height { crossing(from, to, height) } else { 1.0 };
    bezier(from, to, (enter, leave))
}

pub struct Dimming {
    hover: Option<GraphHover>,
    row: usize,
}

impl Dimming {
    pub fn new(hover: Option<GraphHover>, row: usize) -> Self {
        Self { hover, row }
    }

    pub fn edge(&self, segment: &RailSegment) -> f32 {
        let dimmed = self.hover.as_ref().is_some_and(|hover| {
            if segment.style == RailStyle::Pending {
                hover.dims_worktree(segment.child_row)
            } else {
                hover.dims(segment.child_row) || hover.dims(segment.parent_row)
            }
        });
        if dimmed { theme::GRAPH_HOVER_DIM_OPACITY } else { UNDIMMED }
    }

    pub fn worktree_node(&self) -> f32 {
        match &self.hover {
            Some(hover) if hover.dims_worktree(self.row) => theme::GRAPH_HOVER_DIM_OPACITY,
            _ => UNDIMMED,
        }
    }

    pub fn node(&self) -> f32 {
        match &self.hover {
            Some(hover) if hover.dims_row(self.row) => theme::GRAPH_HOVER_DIM_OPACITY,
            _ => UNDIMMED,
        }
    }
}
