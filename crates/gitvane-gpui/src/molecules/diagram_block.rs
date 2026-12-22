use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ElementId, IntoElement, RenderOnce, Window, div, px, rgb};

use crate::atoms::{EdgeTone, ScrollRegion, Stroke, diamond_layer, edge_layer};
use crate::copy;
use crate::messages::report_diagram_failure;
use crate::model::{
    DiagramLayout, DiagramShape, Flowchart, MermaidError, PlacedNode, SequenceDiagram, Vertex,
    gantt_layout, label_size, parse_class_diagram, parse_state_diagram, pie_layout,
};
use crate::molecules::{FullSizeView, diagram_source_block};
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

fn table_rows(label: &str, header: usize) -> Vec<Div> {
    let palette = theme::palette();
    let rows = label.lines().count();
    label
        .lines()
        .enumerate()
        .map(|(index, line)| {
            div()
                .w_full()
                .h(px(theme::DIAGRAM_LABEL_HEIGHT_PX))
                .px(px(theme::DIAGRAM_NODE_PAD_PX))
                .when(index < header, |row| row.flex().justify_center())
                .when(index + 1 == header && header < rows, |row| {
                    row.border_b_1().border_color(rgb(palette.border))
                })
                .child(line.to_owned())
        })
        .collect()
}

fn node_element(node: &PlacedNode) -> Div {
    let palette = theme::palette();
    let (width, height) = node.size;
    let top_left = (node.center.0 - width / 2.0, node.center.1 - height / 2.0);
    let backdrop = match node.shape {
        DiagramShape::Group => palette.surface_sunken,
        _ => palette.surface_raised,
    };
    let surface = node.style.fill.map_or(rgb(backdrop), rgb);
    let border = node.style.stroke.map_or(rgb(palette.border), rgb);
    let ink = node.style.ink().map_or(rgb(palette.text), rgb);
    let label = |text: String| positioned_text(top_left, node.size, text).text_color(ink);
    let framed = |frame: Div, radius: f32| {
        frame.bg(surface).border_1().border_color(border).rounded(px(radius))
    };
    match node.shape {
        DiagramShape::Decision => positioned_text(top_left, node.size, String::new())
            .child(diamond_layer(surface.into(), border.into()))
            .child(positioned_text((0.0, 0.0), node.size, node.label.clone()).text_color(ink)),
        DiagramShape::Table { header } => framed(
            label(String::new()).children(table_rows(&node.label, header)),
            theme::RADIUS_MD_PX,
        ),
        DiagramShape::Group => {
            framed(label(node.label.clone()).justify_start(), theme::RADIUS_MD_PX)
        }
        DiagramShape::Bar => framed(label(String::new()), theme::RADIUS_SM_PX).bg(ink),
        DiagramShape::Rounded | DiagramShape::Circle => {
            framed(label(node.label.clone()), theme::RADIUS_FULL_PX)
        }
        DiagramShape::Box => framed(label(node.label.clone()), theme::RADIUS_MD_PX),
    }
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
        .children(diagram.groups.iter().map(node_element))
        .child(edge_layer(tone(&diagram.strokes), tone(&diagram.arrows)))
        .children(diagram.nodes.iter().map(node_element))
        .children(diagram.labels.iter().cloned().map(|(at, label)| edge_label(at, label)))
}

type DiagramKind = fn(&str) -> Result<DiagramLayout, MermaidError>;

const DIAGRAM_KINDS: [DiagramKind; 6] = [
    |source| Flowchart::parse(source).map(|chart| chart.layout().into()),
    |source| parse_state_diagram(source).map(|chart| chart.layout().into()),
    |source| SequenceDiagram::parse(source)?.layout(),
    |source| parse_class_diagram(source).map(|chart| chart.layout().into()),
    pie_layout,
    gantt_layout,
];

fn draw(source: &str) -> Option<DiagramLayout> {
    (source.len() <= theme::DIAGRAM_MAX_SOURCE_BYTES)
        .then(|| DIAGRAM_KINDS.iter().find_map(|kind| kind(source).ok()))
        .flatten()
}

#[derive(IntoElement)]
struct DiagramView {
    id: ElementId,
    source: String,
}

struct Drawing {
    source: String,
    diagram: Option<Rc<DiagramLayout>>,
}

impl Drawing {
    fn new(source: &str) -> Self {
        Self { source: source.to_owned(), diagram: draw(source).map(Rc::new) }
    }
}

impl RenderOnce for DiagramView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window
            .use_keyed_state((self.id.clone(), "drawing"), cx, |_, _| Drawing::new(&self.source));
        if state.read(cx).source != self.source {
            state.update(cx, |drawing, _| *drawing = Drawing::new(&self.source));
        }
        let Some(diagram) = state.read(cx).diagram.clone() else {
            report_undrawn(&self.source, cx);
            return diagram_source_block(self.id, &self.source).into_any_element();
        };
        let inline = v_flex().scroll_x((self.id.clone(), "inline")).child(canvas(&diagram));
        let scroll = self.id.clone();
        FullSizeView {
            id: self.id,
            inline: inline.into_any_element(),
            content: Rc::new(move || {
                v_flex()
                    .scroll_xy((scroll.clone(), "viewer-scroll"))
                    .child(canvas(&diagram))
                    .into_any_element()
            }),
            opens_on_click: true,
            inset_px: theme::DIAGRAM_EXPAND_ICON_INSET_PX,
        }
        .into_any_element()
    }
}

fn report_undrawn(source: &str, cx: &mut App) {
    let bytes = source.len();
    let notice = if bytes > theme::DIAGRAM_MAX_SOURCE_BYTES {
        copy::diagram_too_large_notice(bytes, theme::DIAGRAM_MAX_SOURCE_BYTES)
    } else {
        copy::DIAGRAM_UNSUPPORTED_NOTICE.to_owned()
    };
    report_diagram_failure(source, notice, cx);
}

pub fn diagram_block(id: impl Into<ElementId>, source: &str) -> AnyElement {
    DiagramView { id: id.into(), source: source.to_owned() }.into_any_element()
}
