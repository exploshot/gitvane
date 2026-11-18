use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div};

use crate::atoms::{control_chrome, pressable, toolbar_tab};

pub fn selectable_tab(
    id: SharedString,
    label: &'static str,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = id.clone();
    control_chrome(
        pressable(
            toolbar_tab(div().debug_selector(move || selector.to_string()), selected).child(label),
            id,
            true,
            on_click,
        ),
        !selected,
    )
}
