use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Window, div};

use crate::atoms::{ClickHandler, named_text_action};
use crate::copy;

pub fn hunk_actions(
    primary_id: impl Into<ElementId>,
    primary_label: &'static str,
    hunk: usize,
    on_primary: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    discard: Option<(ElementId, &'static str, ClickHandler)>,
) -> Div {
    div()
        .flex()
        .gap_3()
        .child(named_text_action(
            primary_id,
            copy::hunk_action_name(primary_label, hunk),
            primary_label,
            true,
            on_primary,
        ))
        .children(discard.map(|(id, label, on_discard)| {
            named_text_action(
                id,
                copy::hunk_action_name(label, hunk),
                label,
                true,
                move |event, window, cx| on_discard(event, window, cx),
            )
        }))
}
