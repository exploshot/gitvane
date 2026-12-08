use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div};

use crate::atoms::{press, pressable, tab_pill};
use crate::theme::ThemeStyle;

pub fn mode_pill(
    id: &'static str,
    label: &'static str,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    pressable(
        tab_pill(div().type_secondary().child(SharedString::from(label)), selected),
        id,
        press(on_click),
    )
}
