use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, ElementId, div, px, rgb};

use crate::atoms::{EdgeTone, Stroke, edge_layer};
use crate::model::{DiagramShape, Flowchart, FlowchartLayout, PlacedNode};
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

fn flowchart_element(id: ElementId, layout: FlowchartLayout) -> AnyElement {
    let strokes: Rc<[Stroke]> =
        layout.edges.iter().map(|edge| (edge.tail, edge.tip, EdgeTone::Faint)).collect();
    let arrows: Rc<[Stroke]> = layout
        .edges
        .iter()
        .filter(|edge| edge.arrow)
        .map(|edge| (edge.tail, edge.tip, EdgeTone::Faint))
        .collect();
    let labels = layout.edges.iter().filter_map(|edge| {
        let middle = ((edge.tail.0 + edge.tip.0) / 2.0, (edge.tail.1 + edge.tip.1) / 2.0);
        edge.label.clone().map(|label| edge_label(middle, label))
    });
    v_flex()
        .id(id)
        .overflow_x_scroll()
        .child(
            div()
                .relative()
                .flex_none()
                .w(px(layout.size.0))
                .h(px(layout.size.1))
                .child(edge_layer(strokes, arrows))
                .children(layout.nodes.iter().map(node_element))
                .children(labels),
        )
        .into_any_element()
}

pub fn diagram_block(id: impl Into<ElementId>, source: &str) -> AnyElement {
    let id = id.into();
    match Flowchart::parse(source) {
        Ok(chart) => flowchart_element(id, chart.layout()),
        Err(_) => diagram_source_block(id, source).into_any_element(),
    }
}
