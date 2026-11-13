use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, Stateful, div, rgb};

use crate::atoms::{ActionHandler, SurfaceVariant, action_click, muted_text, pressable, surface};
use crate::element_ids::stack_row_id;
use crate::model::{StackAction, StackCard};
use crate::theme;

fn card_body(index: usize, card: &StackCard) -> Div {
    let palette = theme::palette();
    let selector = stack_row_id(index);
    surface(SurfaceVariant::Standard)
        .debug_selector(move || selector)
        .gap_1()
        .p_2()
        .when(card.selected, |element| {
            element.border_color(rgb(palette.accent)).bg(rgb(palette.accent_bg))
        })
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(SharedString::from(card.name.clone())),
        )
        .child(muted_text(card.trunk.clone()))
        .child(muted_text(card.branches.clone()))
}

pub fn stack_card(
    index: usize,
    card: &StackCard,
    on_action: &ActionHandler<StackAction>,
) -> Stateful<Div> {
    let body = card_body(index, card);
    let id = SharedString::from(stack_row_id(index));
    if card.selected {
        body.id(id)
    } else {
        pressable(body, id, true, action_click(on_action, card.action))
    }
}
