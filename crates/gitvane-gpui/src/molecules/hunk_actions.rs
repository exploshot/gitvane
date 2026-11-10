use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Window, div};

use crate::atoms::text_action;
use crate::copy;

pub fn hunk_actions(
    primary_id: impl Into<ElementId>,
    primary_label: &'static str,
    on_primary: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    discard: Option<(ElementId, Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>)>,
) -> Div {
    div().flex().gap_3().child(text_action(primary_id, primary_label, true, on_primary)).children(
        discard.map(|(id, on_discard)| {
            text_action(id, copy::ACTION_DISCARD, true, move |event, window, cx| {
                on_discard(event, window, cx)
            })
        }),
    )
}
