use gpui::prelude::*;
use gpui::{Bounds, Canvas, Pixels, Window, canvas, fill, point, px, rgb, size};
use workspace_runtime::graph_rows::{RailLevel, RailSegment, RowRail};

use crate::theme;

const HALF: f32 = 0.5;
const DIAMETER_PER_RADIUS: f32 = 2.0;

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

fn paint_segment(segment: &RailSegment, area: Bounds<Pixels>, window: &mut Window) {
    let half = theme::GRAPH_EDGE_WIDTH_PX * HALF;
    let origin_x = f32::from(area.origin.x);
    let origin_y = f32::from(area.origin.y);
    let height = f32::from(area.size.height);
    let (x0, x1) = (lane_x(origin_x, segment.from_lane), lane_x(origin_x, segment.to_lane));
    let (y0, y1) = (level_y(origin_y, height, segment.from), level_y(origin_y, height, segment.to));
    let bounds = Bounds::new(
        point(px(x0.min(x1) - half), px(y0.min(y1) - half)),
        size(
            px((x1 - x0).abs() + theme::GRAPH_EDGE_WIDTH_PX),
            px((y1 - y0).abs() + theme::GRAPH_EDGE_WIDTH_PX),
        ),
    );
    window.paint_quad(fill(bounds, rgb(lane_color(segment.color_lane))));
}

fn paint_node(lane: usize, area: Bounds<Pixels>, window: &mut Window) {
    let radius = theme::GRAPH_NODE_RADIUS_PX;
    let center_x = lane_x(f32::from(area.origin.x), lane);
    let center_y = f32::from(area.origin.y) + f32::from(area.size.height) * HALF;
    let bounds = Bounds::new(
        point(px(center_x - radius), px(center_y - radius)),
        size(px(DIAMETER_PER_RADIUS * radius), px(DIAMETER_PER_RADIUS * radius)),
    );
    window.paint_quad(fill(bounds, rgb(lane_color(lane))).corner_radii(px(radius)));
}

pub fn lane_canvas(rail: RowRail) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |area, (), window, _| {
            for segment in &rail.segments {
                paint_segment(segment, area, window);
            }
            paint_node(rail.node_lane, area, window);
        },
    )
    .flex_none()
    .w(px(theme::GRAPH_RAIL_WIDTH_PX))
    .h(px(theme::COMMIT_ROW_HEIGHT_PX))
}
