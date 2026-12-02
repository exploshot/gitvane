use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Stateful, Window, div, px, rgb};

use crate::atoms::{press_if, pressable};
use crate::theme;

pub fn toggle(
    id: impl Into<ElementId>,
    on: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let track = if on { theme::palette().accent } else { theme::palette().border };
    let knob = div().size(px(theme::TOGGLE_KNOB_PX)).rounded_full().bg(rgb(theme::palette().text));
    let track_row = div()
        .flex()
        .items_center()
        .w(px(theme::TOGGLE_WIDTH_PX))
        .h(px(theme::TOGGLE_HEIGHT_PX))
        .px_0p5()
        .rounded_full()
        .bg(rgb(track));
    pressable(
        if on { track_row.justify_end() } else { track_row }.child(knob),
        id,
        press_if(enabled, on_click),
    )
}
