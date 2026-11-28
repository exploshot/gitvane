use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{BadgeTone, badge_scaled};
use crate::copy;
use crate::element_ids::flow_step_id;
use crate::model::{Rect, StepCard};
use crate::theme;
use shared_types::flow::FlowNodeType;

fn kind_accent(palette: &theme::Palette, kind: FlowNodeType) -> u32 {
    match kind {
        FlowNodeType::PackageReceived | FlowNodeType::DeliveryIntegrate => palette.blue,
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
    pub card: &'a StepCard,
    pub rect: Rect,
    pub selected: bool,
    pub state: Option<(BadgeTone, &'static str)>,
    pub scale: f32,
}

pub fn flow_node_card(props: &FlowNodeCard<'_>) -> Div {
    let palette = theme::palette();
    let selector = flow_step_id(&props.card.id);
    let meta = [props.card.role.as_deref(), props.card.runner.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(copy::FLOW_RUN_SEPARATOR);
    let scale = props.scale;
    let accent = kind_accent(&palette, props.card.node_kind);
    let row = |height: f32, text: f32| {
        div().flex_none().flex().items_center().h(px(height * scale)).text_size(px(text * scale))
    };
    let kind_row = row(theme::FLOW_NODE_KIND_ROW_PX, theme::FLOW_NODE_KIND_TEXT_PX)
        .justify_between()
        .child(div().truncate().text_color(rgb(accent)).child(props.card.kind))
        .children(props.state.map(|(tone, label)| badge_scaled(label, tone, scale)));
    let label_row = row(theme::FLOW_NODE_LABEL_ROW_PX, theme::FLOW_NODE_LABEL_TEXT_PX)
        .child(div().truncate().child(SharedString::from(props.card.label.clone())));
    let meta_row = (!meta.is_empty()).then(|| {
        row(theme::FLOW_NODE_META_ROW_PX, theme::FLOW_NODE_META_TEXT_PX).child(
            div().truncate().text_color(rgb(palette.text_muted)).child(SharedString::from(meta)),
        )
    });
    div()
        .debug_selector(move || selector.to_string())
        .absolute()
        .left(px(props.rect.x))
        .top(px(props.rect.y))
        .w(px(props.rect.width))
        .h(px(props.rect.height))
        .flex()
        .flex_col()
        .gap(px(theme::CANVAS_CARD_GAP_PX * scale))
        .overflow_hidden()
        .p(px(theme::CANVAS_CARD_PADDING_PX * scale))
        .rounded(px(theme::CANVAS_CARD_RADIUS_PX * scale))
        .border_1()
        .border_color(rgb(if props.selected { palette.accent } else { palette.border }))
        .bg(rgb(palette.surface_raised))
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(theme::FLOW_NODE_ACCENT_BAR_PX * scale))
                .bg(rgb(accent)),
        )
        .child(kind_row)
        .child(label_row)
        .children(meta_row)
}
