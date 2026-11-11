use std::time::Instant;

use gpui::prelude::*;
use gpui::{Bounds, Canvas, Hsla, Path, Pixels, Point, Window, canvas, fill, point, px, rgb, size};
use workspace_runtime::graph_rows::{RailLevel, RailSegment, RowRail};

use crate::model::GraphHover;
use crate::theme;

const HALF: f32 = 0.5;
const DIAMETER_PER_RADIUS: f32 = 2.0;
const SOLID_FILL: (f32, f32) = (0.0, 1.0);

type Vertex = (f32, f32);
type Dash = [f32; 2];

fn lane_x(origin: f32, lane: usize) -> f32 {
    origin + (lane.min(theme::GRAPH_VISIBLE_LANES) as f32 + HALF) * theme::GRAPH_LANE_WIDTH_PX
}

fn level_y(origin: f32, height: f32, level: RailLevel) -> f32 {
    match level {
        RailLevel::Top => origin,
        RailLevel::Center => origin + height * HALF,
        RailLevel::Bottom => origin + height,
    }
}

fn lane_color(lane: usize) -> u32 {
    theme::GRAPH_LANE_COLORS[lane % theme::GRAPH_LANE_COLORS.len()]
}

fn overflows(lane: usize) -> bool {
    lane >= theme::GRAPH_VISIBLE_LANES
}

fn pixel_point((x, y): Vertex) -> Point<Pixels> {
    point(px(x), px(y))
}

fn lerp(a: Vertex, b: Vertex, t: f32) -> Vertex {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn bezier(from: Vertex, to: Vertex) -> Vec<Vertex> {
    let middle = (from.1 + to.1) * HALF;
    let first = (from.0, middle);
    let second = (to.0, middle);
    (0..=theme::GRAPH_CURVE_STEPS)
        .map(|step| {
            let t = step as f32 / theme::GRAPH_CURVE_STEPS as f32;
            let (a, b, c) = (lerp(from, first, t), lerp(first, second, t), lerp(second, to, t));
            lerp(lerp(a, b, t), lerp(b, c, t), t)
        })
        .collect()
}

fn spans(points: &[Vertex], dash: Option<Dash>) -> Vec<(Vertex, Vertex)> {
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

fn solid() -> (Point<f32>, Point<f32>, Point<f32>) {
    let (s, t) = SOLID_FILL;
    (point(s, t), point(s, t), point(s, t))
}

fn stroke(points: &[Vertex], dash: Option<Dash>) -> Option<Path<Pixels>> {
    let half = theme::GRAPH_EDGE_WIDTH_PX * HALF;
    let covered = spans(points, dash);
    let (first, _) = covered.first()?;
    let mut path = Path::new(pixel_point(*first));
    for (a, b) in covered {
        let length = (b.0 - a.0).hypot(b.1 - a.1);
        let normal = (-(b.1 - a.1) / length * half, (b.0 - a.0) / length * half);
        let corner = |vertex: Vertex, sign: f32| {
            pixel_point((vertex.0 + normal.0 * sign, vertex.1 + normal.1 * sign))
        };
        path.push_triangle((corner(a, 1.0), corner(a, -1.0), corner(b, 1.0)), solid());
        path.push_triangle((corner(a, -1.0), corner(b, -1.0), corner(b, 1.0)), solid());
    }
    Some(path)
}

fn diamond(center: Vertex, radius: f32) -> Path<Pixels> {
    let top = pixel_point((center.0, center.1 - radius));
    let right = pixel_point((center.0 + radius, center.1));
    let bottom = pixel_point((center.0, center.1 + radius));
    let left = pixel_point((center.0 - radius, center.1));
    let mut path = Path::new(top);
    path.push_triangle((top, right, bottom), solid());
    path.push_triangle((top, bottom, left), solid());
    path
}

struct Dimming {
    hover: Option<GraphHover>,
    row: usize,
    now: Instant,
}

impl Dimming {
    fn edge(&self, segment: &RailSegment) -> f32 {
        match &self.hover {
            Some(hover) if hover.dims(segment.child_row) || hover.dims(segment.parent_row) => {
                hover.opacity(self.now)
            }
            _ => 1.0,
        }
    }

    fn node(&self) -> f32 {
        match &self.hover {
            Some(hover) if hover.dims(self.row) => hover.opacity(self.now),
            _ => 1.0,
        }
    }

    fn fading(&self) -> bool {
        self.hover.as_ref().is_some_and(|hover| hover.fading(self.now))
    }
}

fn tinted(lane: usize, opacity: f32) -> Hsla {
    Hsla::from(rgb(lane_color(lane))).opacity(opacity)
}

fn paint_segment(segment: &RailSegment, opacity: f32, area: Bounds<Pixels>, window: &mut Window) {
    let origin_x = f32::from(area.origin.x);
    let origin_y = f32::from(area.origin.y);
    let height = f32::from(area.size.height);
    let from_x = lane_x(origin_x, segment.from_lane);
    let from = (from_x, level_y(origin_y, height, segment.from));
    let to = (lane_x(origin_x, segment.to_lane), level_y(origin_y, height, segment.to));
    let points = if segment.from_lane == segment.to_lane {
        vec![from, to]
    } else {
        bezier((from_x, level_y(origin_y, height, RailLevel::Top)), to)
    };
    let dash = (overflows(segment.from_lane)
        || overflows(segment.to_lane)
        || overflows(segment.parent_lane))
    .then_some(theme::GRAPH_OVERFLOW_DASH_PX);
    if let Some(path) = stroke(&points, dash) {
        window.paint_path(path, tinted(segment.color_lane, opacity));
    }
}

fn paint_node(lane: usize, opacity: f32, area: Bounds<Pixels>, window: &mut Window) {
    let radius = theme::GRAPH_NODE_RADIUS_PX;
    let center_x = lane_x(f32::from(area.origin.x), lane);
    let center_y = f32::from(area.origin.y) + f32::from(area.size.height) * HALF;
    let color = tinted(lane, opacity);
    if overflows(lane) {
        window.paint_path(diamond((center_x, center_y), radius), color);
        return;
    }
    let bounds = Bounds::new(
        point(px(center_x - radius), px(center_y - radius)),
        size(px(DIAMETER_PER_RADIUS * radius), px(DIAMETER_PER_RADIUS * radius)),
    );
    window.paint_quad(fill(bounds, color).corner_radii(px(radius)));
}

pub fn lane_canvas(rail: RowRail, width: f32, row: usize, hover: Option<GraphHover>) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |area, (), window, _| {
            let dimming = Dimming { hover: hover.clone(), row, now: Instant::now() };
            for segment in &rail.segments {
                paint_segment(segment, dimming.edge(segment), area, window);
            }
            paint_node(rail.node_lane, dimming.node(), area, window);
            if dimming.fading() {
                window.request_animation_frame();
            }
        },
    )
    .flex_none()
    .w(px(width))
    .h(px(theme::COMMIT_ROW_HEIGHT_PX))
}
