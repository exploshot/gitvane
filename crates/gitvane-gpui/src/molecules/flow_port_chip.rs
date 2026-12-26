use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::element_ids::flow_port_id;
use crate::model::FlowPort;
use crate::theme;

pub struct FlowPortChip<'a> {
    pub node: &'a str,
    pub port: &'a FlowPort,
    pub armed: bool,
}

pub fn flow_port_chip(props: &FlowPortChip<'_>) -> Div {
    let palette = theme::palette();
    let selector = flow_port_id(props.node, props.port.outcome);
    let rect = props.port.rect;
    div()
        .debug_selector(move || selector.to_string())
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.width))
        .h(px(rect.height))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(px(rect.height))
        .border_1()
        .border_color(rgb(if props.armed { palette.accent } else { palette.border }))
        .bg(rgb(palette.surface_raised))
        .text_size(px(theme::sized(theme::TEXT_10_PX)))
        .text_color(rgb(palette.text_muted))
        .children(props.port.label.clone().map(SharedString::from))
}
