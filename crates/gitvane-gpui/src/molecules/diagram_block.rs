use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ElementId, FocusHandle, IntoElement, RenderOnce, SharedString, Window,
    anchored, deferred, div, px, rgb,
};

use crate::atoms::{
    EdgeTone, IconButtonKind, IconName, ScrollRegion, Stroke, edge_layer, icon_button, press,
};
use crate::copy;
use crate::model::{
    DiagramLayout, DiagramShape, Flowchart, FlowchartLayout, PlacedNode, SequenceDiagram, Vertex,
    class_layout, gantt_layout, label_size, parse_state_diagram, pie_layout,
};
use crate::molecules::{FocusTrap, diagram_source_block, dismissable_overlay};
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
        .flex_col()
        .items_center()
        .justify_center()
        .bg(rgb(palette.surface_raised))
        .border_1()
        .border_color(rgb(border))
        .rounded(px(radius))
        .type_secondary()
        .text_color(rgb(palette.text))
        .whitespace_nowrap()
        .children(
            node.label
                .lines()
                .map(|line| div().h(px(theme::DIAGRAM_LABEL_HEIGHT_PX)).child(line.to_owned())),
        )
}

fn edge_label(top_left: Vertex, label: String) -> impl IntoElement {
    let palette = theme::palette();
    let (width, height) = label_size(&label);
    div()
        .absolute()
        .left(px(top_left.0))
        .top(px(top_left.1))
        .w(px(width))
        .h(px(height))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(palette.surface))
        .type_secondary()
        .text_color(rgb(palette.text_muted))
        .whitespace_nowrap()
        .child(label)
}

#[derive(Clone)]
struct Canvas {
    size: (f32, f32),
    nodes: Vec<PlacedNode>,
    strokes: Rc<[Stroke]>,
    arrows: Rc<[Stroke]>,
    labels: Vec<(Vertex, String)>,
}

impl Canvas {
    fn content(&self) -> impl IntoElement {
        div()
            .relative()
            .flex_none()
            .w(px(self.size.0))
            .h(px(self.size.1))
            .child(edge_layer(self.strokes.clone(), self.arrows.clone()))
            .children(self.nodes.iter().map(node_element))
            .children(self.labels.iter().cloned().map(|(at, label)| edge_label(at, label)))
    }
}

fn tone(segments: impl Iterator<Item = (Vertex, Vertex)>) -> Rc<[Stroke]> {
    segments.map(|(tail, tip)| (tail, tip, EdgeTone::Faint)).collect()
}

fn flowchart_canvas(layout: FlowchartLayout) -> Canvas {
    let strokes = tone(layout.edges.iter().map(|edge| (edge.tail, edge.tip)));
    let arrows =
        tone(layout.edges.iter().filter(|edge| edge.arrow).map(|edge| (edge.tail, edge.tip)));
    let labels = layout
        .edges
        .iter()
        .filter_map(|edge| {
            let label = edge.label.clone()?;
            let (width, height) = label_size(&label);
            Some(((edge.label_center.0 - width / 2.0, edge.label_center.1 - height / 2.0), label))
        })
        .collect();
    Canvas { size: layout.size, nodes: layout.nodes, strokes, arrows, labels }
}

fn strokes_canvas(layout: DiagramLayout) -> Canvas {
    Canvas {
        size: layout.size,
        nodes: layout.nodes,
        strokes: tone(layout.strokes.iter().copied()),
        arrows: tone(layout.arrows.iter().copied()),
        labels: layout.labels,
    }
}

fn parse_canvas(source: &str) -> Option<Canvas> {
    if let Ok(chart) = Flowchart::parse(source).or_else(|_| parse_state_diagram(source)) {
        return Some(flowchart_canvas(chart.layout()));
    }
    SequenceDiagram::parse(source)
        .and_then(|diagram| diagram.layout())
        .or_else(|_| class_layout(source))
        .or_else(|_| pie_layout(source))
        .or_else(|_| gantt_layout(source))
        .ok()
        .map(strokes_canvas)
}

#[derive(IntoElement)]
struct DiagramView {
    id: ElementId,
    canvas: Canvas,
}

fn close_viewer(state: &gpui::Entity<Option<FocusHandle>>, window: &mut Window, cx: &mut App) {
    state.update(cx, |focus, cx| {
        *focus = None;
        cx.notify();
    });
    window.refresh();
}

impl RenderOnce for DiagramView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = theme::palette();
        let state =
            window.use_keyed_state((self.id.clone(), "viewer"), cx, |_, _| None::<FocusHandle>);
        let open = state.clone();
        let show = Rc::new(move |window: &mut Window, cx: &mut App| {
            open.update(cx, |focus, cx| {
                let handle = cx.focus_handle();
                window.focus(&handle, cx);
                *focus = Some(handle);
                cx.notify();
            });
        });
        let open_inline = show.clone();
        let expand: SharedString = format!("{}-expand", self.id).into();
        let inline = div()
            .id((self.id.clone(), "inline-frame"))
            .relative()
            .cursor_pointer()
            .on_click(move |_, window, cx| open_inline(window, cx))
            .child(
                v_flex()
                    .scroll_x((self.id.clone(), "inline"))
                    .child(self.canvas.content())
                    .into_any_element(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(theme::DIAGRAM_EXPAND_ICON_INSET_PX))
                    .right(px(theme::DIAGRAM_EXPAND_ICON_INSET_PX))
                    .child(icon_button(
                        expand,
                        IconName::Maximize2,
                        copy::DIAGRAM_EXPAND,
                        IconButtonKind::Compact,
                        press(move |_, window, cx| show(window, cx)),
                    )),
            );
        let Some(focus) = state.read(cx).clone() else { return inline.into_any_element() };
        let viewport = window.viewport_size();
        let inset = px(theme::DIAGRAM_VIEWER_INSET_PX);
        let dismiss = state.clone();
        let keyboard = state.clone();
        let close_id: SharedString = format!("{}-close", self.id).into();
        let close = state.clone();
        let panel = v_flex()
            .relative()
            .w(viewport.width - inset * 2.0)
            .h(viewport.height - inset * 2.0)
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .rounded(px(theme::RADIUS_MD_PX))
            .child(div().flex_1().min_h_0().child(
                v_flex().scroll_xy((self.id.clone(), "viewer-scroll")).child(self.canvas.content()),
            ))
            .child(
                div()
                    .absolute()
                    .top(px(theme::DIAGRAM_EXPAND_ICON_INSET_PX))
                    .right(px(theme::DIAGRAM_EXPAND_ICON_INSET_PX))
                    .child(icon_button(
                        close_id,
                        IconName::X,
                        copy::DIAGRAM_CLOSE,
                        IconButtonKind::Compact,
                        press(move |_, window, cx| close_viewer(&close, window, cx)),
                    )),
            );
        let overlay =
            dismissable_overlay(panel, move |_, window, cx| close_viewer(&dismiss, window, cx))
                .relative()
                .w(viewport.width)
                .h(viewport.height)
                .trap_focus(&focus)
                .on_escape(move |_, window, cx| close_viewer(&keyboard, window, cx));
        div()
            .child(inline)
            .child(
                deferred(anchored().position(Default::default()).snap_to_window().child(overlay))
                    .with_priority(theme::DIAGRAM_VIEWER_PRIORITY),
            )
            .into_any_element()
    }
}

pub fn diagram_block(id: impl Into<ElementId>, source: &str) -> AnyElement {
    let id = id.into();
    if source.len() > theme::DIAGRAM_MAX_SOURCE_BYTES {
        return diagram_source_block(id, source).into_any_element();
    }
    match parse_canvas(source) {
        Some(canvas) => DiagramView { id, canvas }.into_any_element(),
        None => diagram_source_block(id, source).into_any_element(),
    }
}
