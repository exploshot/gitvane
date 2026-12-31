use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window};

use crate::atoms::{ButtonKind, ClickHandler, TooltipExt, button, press};

fn hunk_button(
    kind: ButtonKind,
    id: ElementId,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(kind, id, label, press(on_click)).min_h_0()
}

pub fn blocked_hunk_action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    reason: impl Into<SharedString>,
) -> Div {
    layout::inline(layout::NORMAL)
        .child(button(ButtonKind::Ghost, id, label, None).min_h_0().hint(reason))
}

pub fn hunk_actions<L: Into<SharedString>>(
    primary_id: impl Into<ElementId>,
    primary_label: L,
    on_primary: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    discard: Option<(ElementId, L, ClickHandler)>,
    clear: Option<(ElementId, L, ClickHandler)>,
) -> Div {
    layout::inline(layout::NORMAL)
        .children(clear.map(|(id, label, on_clear)| {
            hunk_button(ButtonKind::Ghost, id, label, move |event, window, cx| {
                on_clear(event, window, cx)
            })
        }))
        .child(hunk_button(ButtonKind::Ghost, primary_id.into(), primary_label, on_primary))
        .children(discard.map(|(id, label, on_discard)| {
            hunk_button(ButtonKind::Danger, id, label, move |event, window, cx| {
                on_discard(event, window, cx)
            })
        }))
}
