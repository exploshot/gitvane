use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, Stateful, div, rgb};

use crate::atoms::{
    ActionHandler, SurfaceVariant, action_click, badge, count_badge, muted_text, pressable,
    status_dot, surface,
};
use crate::element_ids::{stack_card_part_id, stack_row_id};
use crate::model::{StackAction, StackCard};
use crate::theme;

fn marked(index: usize, part: &str, element: Div) -> Div {
    let selector = stack_card_part_id(index, part);
    element.debug_selector(move || selector)
}

fn card_body(index: usize, card: &StackCard) -> Div {
    let palette = theme::palette();
    let selector = stack_row_id(index);
    surface(SurfaceVariant::Standard)
        .debug_selector(move || selector)
        .gap_1()
        .p_2()
        .when(card.selected, |element| {
            element.border_color(rgb(palette.accent)).bg(palette.accent_bg.rgba())
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(marked(index, "health", div().child(status_dot(card.health.color()))))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(SharedString::from(card.name.clone())),
                )
                .child(marked(index, "count", div().child(count_badge(card.count.clone())))),
        )
        .child(muted_text(card.trunk.clone()))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(marked(
                    index,
                    "provenance",
                    div().child(badge(card.provenance.label.clone(), card.provenance.tone)),
                ))
                .child(marked(
                    index,
                    "shape",
                    div().child(badge(card.shape.label.clone(), card.shape.tone)),
                ))
                .children(card.latest_operation.as_ref().map(|operation| {
                    marked(
                        index,
                        "operation",
                        div().child(badge(operation.label.clone(), operation.tone)),
                    )
                })),
        )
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
