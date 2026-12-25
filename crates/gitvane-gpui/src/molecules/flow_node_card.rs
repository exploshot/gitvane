use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{BadgeTone, TooltipExt, badge_scaled, status_dot};
use crate::copy;
use crate::element_ids::{flow_node_label_id, flow_step_id};
use crate::model::{Rect, StepCard};
use crate::theme;
use shared_types::flow::FlowNodeType;

fn kind_accent(palette: &theme::Palette, kind: FlowNodeType) -> u32 {
    match kind {
        FlowNodeType::PackageReceived | FlowNodeType::DeliveryIntegrate => palette.blue,
        FlowNodeType::ReleaseFetch
        | FlowNodeType::ReleasePromote
        | FlowNodeType::ReleaseTag
        | FlowNodeType::ReleasePush
        | FlowNodeType::ReleaseCommand => palette.teal,
        FlowNodeType::AgentsPlan => palette.teal,
        FlowNodeType::AgentsRun => palette.accent,
        FlowNodeType::AgentsReview => palette.pink,
        FlowNodeType::ControlRetry => palette.warning,
        FlowNodeType::ControlAttention => palette.danger,
        FlowNodeType::DeliveryHarvest => palette.success,
        FlowNodeType::DeliveryCleanup => palette.text_muted,
    }
}

pub struct FlowNodeCard<'a> {
    pub selector: SharedString,
    pub kind: &'a str,
    pub label: &'a str,
    pub meta: String,
    pub accent: u32,
    pub bar: bool,
    pub rect: Rect,
    pub selected: bool,
    pub state: Option<(BadgeTone, &'a str)>,
    pub scale: f32,
    pub label_lines: usize,
    pub compact: bool,
}

impl<'a> FlowNodeCard<'a> {
    pub fn step(
        card: &'a StepCard,
        rect: Rect,
        selected: bool,
        state: Option<(BadgeTone, &'a str)>,
        scale: f32,
    ) -> Self {
        let meta = [card.role.as_deref(), card.runner.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(copy::FLOW_RUN_SEPARATOR);
        Self {
            selector: flow_step_id(&card.id),
            kind: card.kind,
            label: &card.label,
            meta,
            accent: kind_accent(&theme::palette(), card.node_kind),
            bar: true,
            rect,
            selected,
            state,
            scale,
            label_lines: theme::FLOW_NODE_LABEL_LINES,
            compact: false,
        }
    }
}

pub fn flow_node_card(props: &FlowNodeCard<'_>) -> Div {
    let palette = theme::palette();
    let selector = props.selector.clone();
    let scale = props.scale;
    let row = |height: f32, text: f32| {
        div().flex_none().flex().items_center().h(px(height * scale)).text_size(px(text * scale))
    };
    let kind_row = row(theme::FLOW_NODE_KIND_ROW_PX, theme::TYPE_CAPTION_PX)
        .justify_between()
        .child(
            div()
                .truncate()
                .text_color(rgb(props.accent))
                .child(SharedString::from(props.kind.to_owned())),
        )
        .children(props.state.map(|(tone, label)| badge_scaled(label.to_owned(), tone, scale)));
    let label_row =
        row(theme::FLOW_NODE_LABEL_ROW_PX * props.label_lines as f32, theme::TYPE_TITLE_PX)
            .child(
                div()
                    .id(flow_node_label_id(&props.selector))
                    .w_full()
                    .when(props.label_lines > 1, |label| {
                        label.line_clamp(props.label_lines).text_ellipsis()
                    })
                    .when(props.label_lines <= 1, |label| label.truncate())
                    .child(SharedString::from(props.label.to_owned()))
                    .hint(props.label.to_owned()),
            )
            .children(props.state.filter(|_| props.compact).map(|(tone, state)| {
                status_dot(tone.color())
                    .id(props.selector.clone())
                    .flex_none()
                    .hint(state.to_owned())
            }));
    let meta_row = (!props.meta.is_empty()).then(|| {
        row(theme::FLOW_NODE_META_ROW_PX, theme::TEXT_10_PX).child(
            div()
                .truncate()
                .text_color(rgb(palette.text_muted))
                .child(SharedString::from(props.meta.clone())),
        )
    });
    layout::column(px(theme::SPACE_4_PX * scale))
        .debug_selector(move || selector.to_string())
        .absolute()
        .left(px(props.rect.x))
        .top(px(props.rect.y))
        .w(px(props.rect.width))
        .h(px(props.rect.height))
        .overflow_hidden()
        .p(px(theme::SPACE_8_PX * scale))
        .rounded(px(theme::RADIUS_MD_PX * scale))
        .border_1()
        .border_color(rgb(if props.selected { palette.accent } else { palette.border }))
        .bg(rgb(palette.surface_raised))
        .children(props.bar.then(|| {
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(theme::FLOW_NODE_ACCENT_BAR_PX * scale))
                .bg(rgb(props.accent))
        }))
        .children((!props.compact).then_some(kind_row))
        .child(label_row)
        .children(meta_row.filter(|_| !props.compact))
}
