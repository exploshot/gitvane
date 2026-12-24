use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ElementId, IntoElement, RenderOnce, Window, div, px, rgb};

use crate::atoms::{EdgeTone, ScrollRegion, Stroke, diamond_layer, edge_layer_scaled};
use crate::copy;
use crate::messages::report_diagram_failure;
use crate::model::{
    DiagramLayout, DiagramShape, Flowchart, MermaidError, PlacedNode, SequenceDiagram, Vertex,
    gantt_layout, label_size, parse_class_diagram, parse_state_diagram, pie_layout,
};
use crate::molecules::diagram_source_block;
use crate::organisms::FullSizeView;
use crate::theme;
use gpui_base::v_flex;

fn positioned_text(top_left: Vertex, size: Vertex, label: String, scale: f32) -> Div {
    v_flex()
        .absolute()
        .left(px(top_left.0))
        .top(px(top_left.1))
        .w(px(size.0))
        .h(px(size.1))
        .items_center()
        .justify_center()
        .text_size(px(theme::TYPE_ROW_SECONDARY_PX * scale))
        .whitespace_nowrap()
        .children(
            label.lines().map(|line| {
                div().h(px(theme::DIAGRAM_LABEL_HEIGHT_PX * scale)).child(line.to_owned())
            }),
        )
}

fn table_rows(label: &str, header: usize, scale: f32) -> Vec<Div> {
    let palette = theme::palette();
    let rows = label.lines().count();
    label
        .lines()
        .enumerate()
        .map(|(index, line)| {
            div()
                .w_full()
                .h(px(theme::DIAGRAM_LABEL_HEIGHT_PX * scale))
                .px(px(theme::DIAGRAM_NODE_PAD_PX * scale))
                .when(index < header, |row| row.flex().justify_center())
                .when(index + 1 == header && header < rows, |row| {
                    row.border_b_1().border_color(rgb(palette.border))
                })
                .child(line.to_owned())
        })
        .collect()
}

fn node_element(node: &PlacedNode, scale: f32) -> Div {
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
    let label = |text: String| positioned_text(top_left, node.size, text, scale).text_color(ink);
    let framed = |frame: Div, radius: f32| {
        frame.bg(surface).border_1().border_color(border).rounded(px(radius * scale))
    };
    match node.shape {
        DiagramShape::Decision => positioned_text(top_left, node.size, String::new(), scale)
            .child(diamond_layer(surface.into(), border.into()))
            .child(
                positioned_text((0.0, 0.0), node.size, node.label.clone(), scale).text_color(ink),
            ),
        DiagramShape::Table { header } => framed(
            label(String::new()).children(table_rows(&node.label, header, scale)),
            theme::RADIUS_MD_PX,
        ),
        DiagramShape::Group => framed(label(String::new()), theme::RADIUS_MD_PX),
        DiagramShape::Bar => framed(label(String::new()), theme::RADIUS_SM_PX).bg(ink),
        DiagramShape::Rounded | DiagramShape::Circle => {
            framed(label(node.label.clone()), theme::RADIUS_FULL_PX)
        }
        DiagramShape::Box => framed(label(node.label.clone()), theme::RADIUS_MD_PX),
    }
}

fn edge_label(top_left: Vertex, label: String, scale: f32) -> impl IntoElement {
    let palette = theme::palette();
    positioned_text(top_left, scaled(label_size(&label), scale), label, scale)
        .bg(rgb(palette.surface_sunken))
        .text_color(rgb(palette.text_muted))
}

fn tone(segments: &[(Vertex, Vertex)], scale: f32) -> Rc<[Stroke]> {
    segments
        .iter()
        .map(|&(tail, tip)| (scaled(tail, scale), scaled(tip, scale), EdgeTone::Faint))
        .collect()
}

fn scaled(at: Vertex, scale: f32) -> Vertex {
    (at.0 * scale, at.1 * scale)
}

fn canvas(diagram: &DiagramLayout, scale: f32) -> Div {
    let node = |node: &PlacedNode| {
        node_element(
            &PlacedNode {
                center: scaled(node.center, scale),
                size: scaled(node.size, scale),
                ..node.clone()
            },
            scale,
        )
    };
    div()
        .relative()
        .flex_none()
        .w(px(diagram.size.0 * scale))
        .h(px(diagram.size.1 * scale))
        .children(diagram.groups.iter().map(node))
        .child(edge_layer_scaled(
            tone(&diagram.strokes, scale),
            tone(&diagram.arrows, scale),
            scale,
        ))
        .children(diagram.groups.iter().map(|group| {
            let at = group.group_title_origin(diagram.strokes.iter().copied());
            positioned_text(
                scaled(at, scale),
                scaled(label_size(&group.label), scale),
                group.label.clone(),
                scale,
            )
            .items_start()
            .text_color(group.style.ink().map_or(rgb(theme::palette().text), rgb))
        }))
        .children(diagram.nodes.iter().map(node))
        .children(
            diagram
                .labels
                .iter()
                .cloned()
                .map(|(at, label)| edge_label(scaled(at, scale), label, scale)),
        )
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
        let inline = v_flex()
            .rounded(px(theme::RADIUS_MD_PX))
            .bg(rgb(theme::palette().surface_sunken))
            .scroll_x((self.id.clone(), "inline"))
            .child(canvas(&diagram, 1.0));
        let title = Flowchart::title(&self.source)
            .map_or_else(|| copy::FULL_SIZE_TITLE.into(), |title| title.to_owned().into());
        FullSizeView {
            id: self.id,
            inline: inline.into_any_element(),
            size: diagram.size,
            title,
            source: Some(self.source.into()),
            content: Rc::new(move |scale| canvas(&diagram, scale).into_any_element()),
            opens_on_click: true,
            open_on_mount: false,
            inset_px: theme::DIAGRAM_EXPAND_ICON_INSET_PX,
            on_close: None,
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
