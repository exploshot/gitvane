use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Stateful, Window, rgb};

use crate::atoms::{ButtonKind, button, press};
use crate::copy;
use crate::theme;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChipFlags {
    pub negated: bool,
    pub invalid: bool,
}

pub fn filter_chip(
    id: impl Into<ElementId>,
    label: &str,
    flags: ChipFlags,
    on_remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let warning = rgb(theme::query_invalid_color());
    button(ButtonKind::Secondary, id, copy::pr_filter_chip(label), press(on_remove))
        .when(flags.invalid, |chip| chip.border_dashed().border_color(warning).text_color(warning))
        .when(flags.negated, |chip| {
            chip.border_color(warning).text_color(warning).bg(theme::palette().danger_soft.rgba())
        })
}
