use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Role, Stateful, Window, div};

use crate::atoms::{ButtonKind, ClickHandler, button, named};
use crate::copy;

fn hunk_button(
    kind: ButtonKind,
    id: ElementId,
    label: &'static str,
    hunk: usize,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    named(
        button(kind, id, label, true, on_click).min_h_0(),
        Role::Button,
        copy::hunk_action_name(label, hunk),
    )
}

pub fn hunk_actions(
    primary_id: impl Into<ElementId>,
    primary_label: &'static str,
    hunk: usize,
    on_primary: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    discard: Option<(ElementId, &'static str, ClickHandler)>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(hunk_button(ButtonKind::Ghost, primary_id.into(), primary_label, hunk, on_primary))
        .children(discard.map(|(id, label, on_discard)| {
            hunk_button(ButtonKind::Danger, id, label, hunk, move |event, window, cx| {
                on_discard(event, window, cx)
            })
        }))
}
