use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Stateful, Window, div};

use crate::atoms::{ButtonKind, ClickHandler, button, press};

fn hunk_button(
    kind: ButtonKind,
    id: ElementId,
    label: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(kind, id, label, press(on_click)).min_h_0()
}

pub fn hunk_actions(
    primary_id: impl Into<ElementId>,
    primary_label: &'static str,
    on_primary: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    discard: Option<(ElementId, &'static str, ClickHandler)>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(hunk_button(ButtonKind::Ghost, primary_id.into(), primary_label, on_primary))
        .children(discard.map(|(id, label, on_discard)| {
            hunk_button(ButtonKind::Danger, id, label, move |event, window, cx| {
                on_discard(event, window, cx)
            })
        }))
}
