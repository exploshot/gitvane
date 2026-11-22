use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Role, Stateful, Window, div, px, rgb};

use crate::atoms::{ClickHandler, named, pressable};
use crate::copy;
use crate::theme;

fn bordered_action(
    id: ElementId,
    label: &'static str,
    hunk: usize,
    color: u32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = id.clone();
    named(
        pressable(
            div()
                .px(px(theme::DIFF_HUNK_BUTTON_PADDING_X_PX))
                .rounded(px(theme::RADIUS_MD_PX))
                .border_1()
                .border_color(rgb(theme::palette().border))
                .text_xs()
                .text_color(rgb(color))
                .hover(|hover| hover.bg(rgb(theme::palette().wash_hover)))
                .child(label),
            id,
            true,
            on_click,
        ),
        Role::Button,
        copy::hunk_action_name(label, hunk),
    )
    .debug_selector(move || selector.to_string())
}

pub fn hunk_actions(
    primary_id: impl Into<ElementId>,
    primary_label: &'static str,
    hunk: usize,
    on_primary: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    discard: Option<(ElementId, &'static str, ClickHandler)>,
) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(bordered_action(
            primary_id.into(),
            primary_label,
            hunk,
            palette.text_secondary,
            on_primary,
        ))
        .children(discard.map(|(id, label, on_discard)| {
            bordered_action(id, label, hunk, palette.danger, move |event, window, cx| {
                on_discard(event, window, cx)
            })
        }))
}
