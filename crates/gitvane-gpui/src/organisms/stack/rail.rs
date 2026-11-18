use gpui::prelude::*;
use gpui::{Div, Stateful, div, px, rgb};

use super::StackHandler;
use super::common::stack_button;
use crate::atoms::{action_click, caps_title, count_badge};
use crate::copy;
use crate::element_ids::{
    STACK_CREATE_ID, STACK_IMPORT_ID, STACK_RAIL_COLUMN_ID, STACK_RAIL_SELECTOR,
};
use crate::model::{StackAction, StackSections};
use crate::molecules::stack_card;
use crate::theme;

fn rail_buttons(sections: &StackSections, on_action: &StackHandler) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::STACK_RAIL_BUTTON_GAP_PX))
        .child(
            stack_button(
                STACK_CREATE_ID,
                copy::STACK_ACTION_CREATE,
                true,
                action_click(on_action, StackAction::OpenCreate),
            )
            .flex_1(),
        )
        .children(sections.empty.can_import.then(|| {
            stack_button(
                STACK_IMPORT_ID,
                copy::STACK_ACTION_IMPORT,
                true,
                action_click(on_action, StackAction::OpenImport),
            )
            .flex_1()
        }))
}

fn rail_list(sections: &StackSections, on_action: &StackHandler) -> Stateful<Div> {
    div()
        .id(STACK_RAIL_COLUMN_ID)
        .flex()
        .flex_col()
        .gap_2()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .children(
            sections
                .stacks
                .iter()
                .enumerate()
                .map(|(index, card)| stack_card(index, card, on_action)),
        )
}

pub fn stack_rail(sections: &StackSections, on_action: &StackHandler) -> Div {
    div()
        .debug_selector(|| STACK_RAIL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .flex_none()
        .w(px(theme::STACK_RAIL_WIDTH_PX))
        .h_full()
        .min_h_0()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
        .pr_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(caps_title(copy::STACK_RAIL_TITLE))
                .child(count_badge(sections.stacks.len().to_string())),
        )
        .child(rail_list(sections, on_action))
        .children((!sections.stacks.is_empty()).then(|| rail_buttons(sections, on_action)))
}
