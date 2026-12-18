use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, ElementId, div, px, rgb};

use crate::atoms::{EdgeTone, ScrollRegion, Stroke, edge_layer};
use crate::model::{
    DiagramLayout, DiagramShape, Flowchart, FlowchartLayout, PlacedNode, SequenceDiagram, Vertex,
    class_layout, gantt_layout, parse_state_diagram, pie_layout,
};
use crate::molecules::diagram_source_block;
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn node_element(node: &PlacedNode) -> impl IntoElement {
    let palette = theme::palette();
    let (width, height) = node.size;
    let border = match node.shape {
        DiagramShape::Decision => palette.accent,
        DiagramShape::Box | DiagramShape::Rounded => palette.border,
    };
    let radius = match node.shape {
        DiagramShape::Rounded => theme::RADIUS_FULL_PX,
        DiagramShape::Box | DiagramShape::Decision => theme::RADIUS_MD_PX,
    };
    div()
        .absolute()
        .left(px(node.center.0 - width / 2.0))
        .top(px(node.center.1 - height / 2.0))
        .w(px(width))
        .h(px(height))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(palette.surface_raised))
        .border_1()
        .border_color(rgb(border))
        .rounded(px(radius))
        .type_secondary()
        .text_color(rgb(palette.text))
        .child(node.label.clone())
}

fn edge_label(center: (f32, f32), label: String) -> impl IntoElement {
    let palette = theme::palette();
    div()
        .absolute()
        .left(px(center.0))
        .top(px(center.1))
        .px_1()
        .bg(rgb(palette.surface))
        .type_secondary()
        .text_color(rgb(palette.text_muted))
        .child(label)
}

fn diagram_canvas(
    id: ElementId,
    size: (f32, f32),
    nodes: &[PlacedNode],
    strokes: Rc<[Stroke]>,
    arrows: Rc<[Stroke]>,
    labels: Vec<(Vertex, String)>,
) -> AnyElement {
    v_flex()
        .scroll_x(id)
        .child(
            div()
                .relative()
                .flex_none()
                .w(px(size.0))
                .h(px(size.1))
                .child(edge_layer(strokes, arrows))
                .children(nodes.iter().map(node_element))
                .children(labels.into_iter().map(|(at, label)| edge_label(at, label))),
        )
        .into_any_element()
}

fn tone(segments: impl Iterator<Item = (Vertex, Vertex)>) -> Rc<[Stroke]> {
    segments.map(|(tail, tip)| (tail, tip, EdgeTone::Faint)).collect()
}

fn flowchart_element(id: ElementId, layout: FlowchartLayout) -> AnyElement {
    let strokes = tone(layout.edges.iter().map(|edge| (edge.tail, edge.tip)));
    let arrows =
        tone(layout.edges.iter().filter(|edge| edge.arrow).map(|edge| (edge.tail, edge.tip)));
    let labels = layout
        .edges
        .iter()
        .filter_map(|edge| {
            let middle = ((edge.tail.0 + edge.tip.0) / 2.0, (edge.tail.1 + edge.tip.1) / 2.0);
            edge.label.clone().map(|label| (middle, label))
        })
        .collect();
    diagram_canvas(id, layout.size, &layout.nodes, strokes, arrows, labels)
}

fn strokes_element(id: ElementId, layout: DiagramLayout) -> AnyElement {
    let strokes = tone(layout.strokes.iter().copied());
    let arrows = tone(layout.arrows.iter().copied());
    diagram_canvas(id, layout.size, &layout.nodes, strokes, arrows, layout.labels)
}

pub fn diagram_block(id: impl Into<ElementId>, source: &str) -> AnyElement {
    let id = id.into();
    if source.len() > theme::DIAGRAM_MAX_SOURCE_BYTES {
        return diagram_source_block(id, source).into_any_element();
    }
    if let Ok(chart) = Flowchart::parse(source).or_else(|_| parse_state_diagram(source)) {
        return flowchart_element(id, chart.layout());
    }
    let layout = SequenceDiagram::parse(source)
        .and_then(|diagram| diagram.layout())
        .or_else(|_| class_layout(source))
        .or_else(|_| pie_layout(source))
        .or_else(|_| gantt_layout(source));
    match layout {
        Ok(layout) => strokes_element(id, layout),
        Err(_) => diagram_source_block(id, source).into_any_element(),
    }
}
