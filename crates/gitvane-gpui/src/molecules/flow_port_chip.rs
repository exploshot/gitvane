use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::element_ids::flow_port_id;
use crate::model::{FlowPort, Rect};
use crate::theme;

pub struct FlowPortChip<'a> {
    pub node: &'a str,
    pub port: &'a FlowPort,
    pub rect: Rect,
    pub armed: bool,
}

pub fn flow_port_chip(props: &FlowPortChip<'_>) -> Div {
    let palette = theme::palette();
    let selector = flow_port_id(props.node, props.port.outcome);
    div()
        .debug_selector(move || selector.to_string())
        .absolute()
        .left(px(props.rect.x))
        .top(px(props.rect.y))
        .w(px(props.rect.width))
        .h(px(props.rect.height))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(px(props.rect.height))
        .border_1()
        .border_color(rgb(if props.armed { palette.accent } else { palette.border }))
        .bg(rgb(palette.surface_raised))
        .text_size(px(theme::FLOW_PORT_TEXT_PX))
        .text_color(rgb(palette.text_muted))
        .children(props.port.label.clone().map(SharedString::from))
}
