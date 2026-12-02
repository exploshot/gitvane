use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div};

use crate::atoms::{press, pressable, tab_pill};

pub fn mode_pill(
    id: &'static str,
    label: &'static str,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    pressable(
        tab_pill(div().text_xs().child(SharedString::from(label)), selected),
        id,
        press(on_click),
    )
}
