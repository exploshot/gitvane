use gpui::prelude::*;
use gpui::{Div, div, px};

use crate::atoms::{ActionHandler, ButtonKind, action_click, button, muted_text};
use crate::copy;
use crate::element_ids::{FLOW_PALETTE_SELECTOR, flow_action_id};
use crate::model::{FLOW_NODE_KINDS, FlowAction, flow_kind_label};
use crate::theme;

const ADD_ACTION: &str = "add";

pub fn flow_palette(enabled: bool, on_action: &ActionHandler<FlowAction>) -> Div {
    div()
        .debug_selector(|| FLOW_PALETTE_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(px(theme::FLOW_PALETTE_GAP_PX))
        .child(muted_text(copy::FLOW_PALETTE_TITLE))
        .children(FLOW_NODE_KINDS.into_iter().map(|kind| {
            let label = flow_kind_label(kind);
            button(
                ButtonKind::Secondary,
                flow_action_id(label, ADD_ACTION),
                label,
                enabled,
                action_click(on_action, FlowAction::AddNode(kind)),
            )
        }))
}
