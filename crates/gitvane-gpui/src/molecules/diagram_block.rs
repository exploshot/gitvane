use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, FocusHandle, IntoElement, RenderOnce, SharedString, Window,
    anchored, deferred, div, px, rgb,
};

use crate::atoms::{
    ClickHandler, EdgeTone, IconButtonKind, IconName, ScrollRegion, Stroke, edge_layer,
    icon_button, press,
};
use crate::copy;
use crate::messages::report_diagram_failure;
use crate::model::{
    DiagramLayout, DiagramShape, Flowchart, FlowchartLayout, MermaidError, PlacedEdge, PlacedNode,
    SequenceDiagram, Vertex, class_layout, gantt_layout, label_size, parse_state_diagram,
    pie_layout,
};
use crate::molecules::{FocusTrap, diagram_source_block, dismissable_overlay};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn positioned_text(top_left: Vertex, size: Vertex, label: String) -> Div {
    div()
        .absolute()
        .left(px(top_left.0))
        .top(px(top_left.1))
        .w(px(size.0))
        .h(px(size.1))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .type_secondary()
        .whitespace_nowrap()
        .children(
            label
                .lines()
                .map(|line| div().h(px(theme::DIAGRAM_LABEL_HEIGHT_PX)).child(line.to_owned())),
        )
}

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
    positioned_text(
        (node.center.0 - width / 2.0, node.center.1 - height / 2.0),
        node.size,
        node.label.clone(),
    )
    .bg(rgb(palette.surface_raised))
    .border_1()
    .border_color(rgb(border))
    .rounded(px(radius))
    .text_color(rgb(palette.text))
}

fn edge_label(top_left: Vertex, label: String) -> impl IntoElement {
    let palette = theme::palette();
    positioned_text(top_left, label_size(&label), label)
        .bg(rgb(palette.surface))
        .text_color(rgb(palette.text_muted))
}

fn tone(segments: &[(Vertex, Vertex)]) -> Rc<[Stroke]> {
    segments.iter().map(|&(tail, tip)| (tail, tip, EdgeTone::Faint)).collect()
}

fn canvas(diagram: &DiagramLayout) -> Div {
    div()
        .relative()
        .flex_none()
        .w(px(diagram.size.0))
        .h(px(diagram.size.1))
        .child(edge_layer(tone(&diagram.strokes), tone(&diagram.arrows)))
        .children(diagram.nodes.iter().map(node_element))
        .children(diagram.labels.iter().cloned().map(|(at, label)| edge_label(at, label)))
}

fn flowchart_diagram(layout: FlowchartLayout) -> DiagramLayout {
    let segment = |edge: &PlacedEdge| (edge.tail, edge.tip);
    let labels = layout
        .edges
        .iter()
        .filter_map(|edge| {
            let label = edge.label.clone()?;
            let (width, height) = label_size(&label);
            Some(((edge.label_center.0 - width / 2.0, edge.label_center.1 - height / 2.0), label))
        })
        .collect();
    DiagramLayout {
        size: layout.size,
        strokes: layout.edges.iter().map(segment).collect(),
        arrows: layout.edges.iter().filter(|edge| edge.arrow).map(segment).collect(),
        nodes: layout.nodes,
        labels,
    }
}

type DiagramKind = fn(&str) -> Result<DiagramLayout, MermaidError>;

const DIAGRAM_KINDS: [DiagramKind; 6] = [
    |source| Flowchart::parse(source).map(|chart| flowchart_diagram(chart.layout())),
    |source| parse_state_diagram(source).map(|chart| flowchart_diagram(chart.layout())),
    |source| SequenceDiagram::parse(source)?.layout(),
    class_layout,
    pie_layout,
    gantt_layout,
];

#[derive(IntoElement)]
struct DiagramView {
    id: ElementId,
    diagram: DiagramLayout,
}

type ViewerFocus = Option<(FocusHandle, Option<FocusHandle>)>;

fn close_viewer(state: &gpui::Entity<ViewerFocus>, window: &mut Window, cx: &mut App) {
    state.update(cx, |focus, cx| {
        match focus.take().and_then(|(_, previous)| previous) {
            Some(previous) => window.focus(&previous, cx),
            None => window.blur(cx),
        }
        cx.notify();
    });
    window.refresh();
}

fn corner_button(
    id: SharedString,
    icon: IconName,
    label: &'static str,
    on_click: Option<ClickHandler>,
) -> impl IntoElement {
    div()
        .absolute()
        .top(px(theme::DIAGRAM_EXPAND_ICON_INSET_PX))
        .right(px(theme::DIAGRAM_EXPAND_ICON_INSET_PX))
        .child(icon_button(id, icon, label, IconButtonKind::Compact, on_click))
}

impl RenderOnce for DiagramView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = theme::palette();
        let state =
            window.use_keyed_state((self.id.clone(), "viewer"), cx, |_, _| ViewerFocus::None);
        let open = state.clone();
        let show = Rc::new(move |window: &mut Window, cx: &mut App| {
            open.update(cx, |focus, cx| {
                let handle = cx.focus_handle();
                let previous = window.focused(cx);
                window.focus(&handle, cx);
                *focus = Some((handle, previous));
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
                    .child(canvas(&self.diagram))
                    .into_any_element(),
            )
            .child(corner_button(
                expand,
                IconName::Maximize2,
                copy::DIAGRAM_EXPAND,
                press(move |_, window, cx| {
                    cx.stop_propagation();
                    show(window, cx);
                }),
            ));
        let Some((focus, _)) = state.read(cx).clone() else { return inline.into_any_element() };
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
                v_flex().scroll_xy((self.id.clone(), "viewer-scroll")).child(canvas(&self.diagram)),
            ))
            .child(corner_button(
                close_id,
                IconName::X,
                copy::DIAGRAM_CLOSE,
                press(move |_, window, cx| close_viewer(&close, window, cx)),
            ));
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

#[derive(IntoElement)]
struct DiagramFallback {
    id: ElementId,
    source: String,
}

impl RenderOnce for DiagramFallback {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let bytes = self.source.len();
        let notice = if bytes > theme::DIAGRAM_MAX_SOURCE_BYTES {
            copy::diagram_too_large_notice(bytes, theme::DIAGRAM_MAX_SOURCE_BYTES)
        } else {
            copy::DIAGRAM_UNSUPPORTED_NOTICE.to_owned()
        };
        report_diagram_failure(&self.source, notice, cx);
        diagram_source_block(self.id, &self.source)
    }
}

pub fn diagram_block(id: impl Into<ElementId>, source: &str) -> AnyElement {
    let id = id.into();
    let drawn = (source.len() <= theme::DIAGRAM_MAX_SOURCE_BYTES)
        .then(|| DIAGRAM_KINDS.iter().find_map(|kind| kind(source).ok()))
        .flatten();
    match drawn {
        Some(diagram) => DiagramView { id, diagram }.into_any_element(),
        None => DiagramFallback { id, source: source.to_owned() }.into_any_element(),
    }
}
