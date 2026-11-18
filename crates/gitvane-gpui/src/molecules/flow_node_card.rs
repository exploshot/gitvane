use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{BadgeTone, badge, meta_text};
use crate::copy;
use crate::element_ids::flow_step_id;
use crate::model::{Rect, StepCard};
use crate::theme;

pub struct FlowNodeCard<'a> {
    pub card: &'a StepCard,
    pub rect: Rect,
    pub selected: bool,
    pub state: Option<(BadgeTone, &'static str)>,
}

pub fn flow_node_card(props: &FlowNodeCard<'_>) -> Div {
    let palette = theme::palette();
    let selector = flow_step_id(&props.card.id);
    let meta = [props.card.role.as_deref(), props.card.runner.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(copy::FLOW_RUN_SEPARATOR);
    div()
        .debug_selector(move || selector.to_string())
        .absolute()
        .left(px(props.rect.x))
        .top(px(props.rect.y))
        .w(px(props.rect.width))
        .h(px(props.rect.height))
        .flex()
        .flex_col()
        .gap(px(theme::CANVAS_CARD_GAP_PX))
        .overflow_hidden()
        .p(px(theme::CANVAS_CARD_PADDING_PX))
        .rounded(px(theme::CANVAS_CARD_RADIUS_PX))
        .border_1()
        .border_color(rgb(if props.selected { palette.accent } else { palette.border }))
        .bg(rgb(palette.surface_raised))
        .child(meta_text(props.card.kind))
        .child(div().truncate().text_sm().child(SharedString::from(props.card.label.clone())))
        .children((!meta.is_empty()).then(|| meta_text(SharedString::from(meta))))
        .children(props.state.map(|(tone, label)| badge(label, tone)))
}
