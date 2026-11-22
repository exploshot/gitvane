use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Window, div};

use crate::atoms::{ClickHandler, text_action};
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
        .child(
            text_action(primary_id, primary_label, true, on_primary)
                .aria_label(copy::hunk_action_name(primary_label, hunk)),
        )
        .children(discard.map(|(id, label, on_discard)| {
            text_action(id, label, true, move |event, window, cx| on_discard(event, window, cx))
                .aria_label(copy::hunk_action_name(label, hunk))
        }))
}
