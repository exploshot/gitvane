use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    BorderStyle, Bounds, Canvas, Hsla, Path, Pixels, Point, Window, canvas, fill, outline, point,
    px, rgb, size,
};
use workspace_runtime::graph_rows::{RailLevel, RailSegment, RailStyle};

use crate::model::{
    Dimming, DisplayRail, GraphHover, HALF, NodeShape, Vertex, edge_dash, lane_color, lane_x,
    node_shape, spans,
};
use crate::theme;

const DIAMETER_PER_RADIUS: f32 = 2.0;
const SOLID_FILL: (f32, f32) = (0.0, 1.0);

fn pixel_point((x, y): Vertex) -> Point<Pixels> {
    point(px(x), px(y))
}

fn solid() -> (Point<f32>, Point<f32>, Point<f32>) {
    let (s, t) = SOLID_FILL;
    (point(s, t), point(s, t), point(s, t))
}

pub(crate) fn stroke(a: Vertex, b: Vertex, width: f32) -> Option<Path<Pixels>> {
    let half = width * HALF;
    let length = (b.0 - a.0).hypot(b.1 - a.1);
    if length <= 0.0 {
        return None;
    }
    let normal = (-(b.1 - a.1) / length * half, (b.0 - a.0) / length * half);
    let corner = |vertex: Vertex, sign: f32| {
        pixel_point((vertex.0 + normal.0 * sign, vertex.1 + normal.1 * sign))
    };
    let mut path = Path::new(pixel_point(a));
    path.push_triangle((corner(a, 1.0), corner(a, -1.0), corner(b, 1.0)), solid());
    path.push_triangle((corner(a, -1.0), corner(b, -1.0), corner(b, 1.0)), solid());
    Some(path)
}

pub(crate) fn arrowhead(
    tip: Vertex,
    from: Vertex,
    length: f32,
    half_width: f32,
) -> Option<Path<Pixels>> {
    let span = (tip.0 - from.0).hypot(tip.1 - from.1);
    if span <= 0.0 {
        return None;
    }
    let direction = ((tip.0 - from.0) / span, (tip.1 - from.1) / span);
    let base = (tip.0 - direction.0 * length, tip.1 - direction.1 * length);
    let side = (-direction.1 * half_width, direction.0 * half_width);
    let mut path = Path::new(pixel_point(tip));
    path.push_triangle(
        (
            pixel_point(tip),
            pixel_point((base.0 + side.0, base.1 + side.1)),
            pixel_point((base.0 - side.0, base.1 - side.1)),
        ),
        solid(),
    );
    Some(path)
}

fn diamond(center: Vertex, (across, down): Vertex) -> Path<Pixels> {
    let top = pixel_point((center.0, center.1 - down));
    let right = pixel_point((center.0 + across, center.1));
    let bottom = pixel_point((center.0, center.1 + down));
    let left = pixel_point((center.0 - across, center.1));
    let mut path = Path::new(top);
    path.push_triangle((top, right, bottom), solid());
    path.push_triangle((top, bottom, left), solid());
    path
}

fn tinted(lane: usize, opacity: f32) -> Hsla {
    Hsla::from(rgb(lane_color(lane))).opacity(opacity)
}

fn translated(origin: Bounds<Pixels>, (x, y): Vertex) -> Vertex {
    (f32::from(origin.origin.x) + x, f32::from(origin.origin.y) + y)
}

fn paint_segment(
    rail: &DisplayRail,
    segment: &RailSegment,
    opacity: f32,
    area: Bounds<Pixels>,
    window: &mut Window,
) {
    let height = f32::from(area.size.height);
    for (a, b) in spans(&rail.points(segment, height), edge_dash(segment)) {
        if let Some(path) =
            stroke(translated(area, a), translated(area, b), theme::GRAPH_EDGE_WIDTH_PX)
        {
            window.paint_path(path, tinted(segment.color_lane, opacity));
        }
    }
}

fn paint_node(
    (lane, style): (usize, RailStyle),
    color: u32,
    opacity: f32,
    area: Bounds<Pixels>,
    window: &mut Window,
) {
    let radius = theme::RADIUS_SM_PX;
    let height = f32::from(area.size.height);
    let center = translated(area, (lane_x(lane), height * HALF));
    let color = Hsla::from(rgb(color)).opacity(opacity);
    match node_shape(lane) {
        NodeShape::Diamond => window.paint_path(diamond(center, (radius, radius)), color),
        NodeShape::Circle => {
            let bounds = Bounds::new(
                point(px(center.0 - radius), px(center.1 - radius)),
                size(px(DIAMETER_PER_RADIUS * radius), px(DIAMETER_PER_RADIUS * radius)),
            );
            match style {
                RailStyle::Committed => {
                    window.paint_quad(fill(bounds, color).corner_radii(px(radius)))
                }
                RailStyle::Pending => window.paint_quad(
                    outline(bounds, color, BorderStyle::Solid).corner_radii(px(radius)),
                ),
            }
        }
    }
}

pub fn lane_canvas(
    rail: DisplayRail,
    width: f32,
    row: usize,
    hover: Option<GraphHover>,
) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |area, (), window, _| {
            let dimming = Dimming::new(hover.clone(), row);
            for segment in &rail.segments {
                paint_segment(&rail, segment, dimming.edge(segment), area, window);
            }
            let node = match rail.style {
                RailStyle::Pending => dimming.worktree_node(),
                RailStyle::Committed => dimming.node(),
            };
            paint_node((rail.node_lane, rail.style), rail.node_color(), node, area, window);
        },
    )
    .flex_none()
    .w(px(width))
    .h(px(theme::sized(theme::COMMIT_ROW_HEIGHT_PX)))
}

pub fn lane_tail(rail: DisplayRail) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |area, (), window, _| {
            let height = f32::from(area.size.height);
            for segment in rail.segments.iter().filter(|segment| segment.to == RailLevel::Bottom) {
                let x = lane_x(segment.to_lane);
                for (a, b) in spans(&[(x, 0.0), (x, height)], edge_dash(segment)) {
                    if let Some(path) =
                        stroke(translated(area, a), translated(area, b), theme::GRAPH_EDGE_WIDTH_PX)
                    {
                        window.paint_path(path, tinted(segment.color_lane, 1.0));
                    }
                }
            }
        },
    )
    .absolute()
    .top(px(theme::sized(theme::COMMIT_ROW_HEIGHT_PX)))
    .bottom_0()
    .left_0()
    .w(px(theme::GRAPH_RAIL_WIDTH_PX))
}

pub fn diamond_layer(surface: Hsla, border: Hsla) -> impl IntoElement + use<> {
    canvas(
        |_, _, _| (),
        move |area, (), window, _| {
            let half = (f32::from(area.size.width) * HALF, f32::from(area.size.height) * HALF);
            let center = translated(area, half);
            let shrink =
                1.0 - theme::CANVAS_EDGE_WIDTH_PX / half.1.max(theme::CANVAS_EDGE_WIDTH_PX);
            window.paint_path(diamond(center, half), border);
            window.paint_path(diamond(center, (half.0 * shrink, half.1 * shrink)), surface);
        },
    )
    .absolute()
    .size_full()
}

#[derive(Clone, Copy, PartialEq)]
pub enum EdgeTone {
    Dimmed,
    Faint,
    Lit,
}

pub type Stroke = (Vertex, Vertex, EdgeTone);

pub fn edge_layer(segments: Rc<[Stroke]>, arrows: Rc<[Stroke]>) -> impl IntoElement + use<> {
    edge_layer_scaled(segments, arrows, 1.0)
}

pub fn edge_layer_scaled(
    segments: Rc<[Stroke]>,
    arrows: Rc<[Stroke]>,
    scale: f32,
) -> impl IntoElement + use<> {
    let palette = theme::palette();
    let faint = Hsla::from(rgb(palette.text_faint)).opacity(theme::CANVAS_EDGE_OPACITY);
    let dimmed = faint.opacity(theme::MULTIPLAN_DIMMED_EDGE_OPACITY);
    let accent = Hsla::from(rgb(palette.accent));
    canvas(
        |area, _, _| area,
        move |_, area, window, _| {
            let (ox, oy) = (f32::from(area.origin.x), f32::from(area.origin.y));
            for (pass, color) in
                [(EdgeTone::Dimmed, dimmed), (EdgeTone::Faint, faint), (EdgeTone::Lit, accent)]
            {
                for (a, b, _) in segments.iter().filter(|segment| segment.2 == pass) {
                    if let Some(path) = stroke(
                        (a.0 + ox, a.1 + oy),
                        (b.0 + ox, b.1 + oy),
                        theme::CANVAS_EDGE_WIDTH_PX * scale,
                    ) {
                        window.paint_path(path, color);
                    }
                }
                for (tail, tip, _) in arrows.iter().filter(|arrow| arrow.2 == pass) {
                    if let Some(path) = arrowhead(
                        (tip.0 + ox, tip.1 + oy),
                        (tail.0 + ox, tail.1 + oy),
                        theme::CANVAS_ARROW_LENGTH_PX * scale,
                        theme::CANVAS_ARROW_HALF_WIDTH_PX * scale,
                    ) {
                        window.paint_path(path, color);
                    }
                }
            }
        },
    )
    .absolute()
    .size_full()
}

pub fn canvas_background() -> impl IntoElement {
    canvas(
        |area, _, _| area,
        |_, area, window, _| {
            let gap = theme::FLOW_GRID_PX;
            let columns = (f32::from(area.size.width) / gap).ceil() as usize;
            let rows = (f32::from(area.size.height) / gap).ceil() as usize;
            for column in 0..columns.min(theme::CANVAS_GRID_MAX_STEPS) {
                for row in 0..rows.min(theme::CANVAS_GRID_MAX_STEPS) {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(
                                area.origin.x + px(column as f32 * gap),
                                area.origin.y + px(row as f32 * gap),
                            ),
                            size(px(theme::SPACE_HAIRLINE_PX), px(theme::SPACE_HAIRLINE_PX)),
                        ),
                        rgb(theme::palette().border),
                    ));
                }
            }
        },
    )
    .absolute()
    .size_full()
}
