use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Role, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{named, pressable};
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
    let palette = theme::palette();
    let id: ElementId = id.into();
    let selector = id.clone();
    let text = SharedString::from(copy::pr_filter_chip(label));
    let (foreground, background) = if flags.negated {
        (palette.danger, palette.danger_soft.rgba())
    } else {
        (palette.text, rgb(palette.surface_raised))
    };
    let border = if flags.negated || flags.invalid { palette.danger } else { palette.border };
    named(
        pressable(
            div()
                .flex()
                .items_center()
                .min_h(px(theme::CONTROL_H_PX))
                .px(px(theme::CONTROL_PAD_X_PX))
                .rounded(px(theme::RADIUS_MD_PX))
                .border_1()
                .when(flags.invalid, |chip| chip.border_dashed())
                .text_sm()
                .border_color(rgb(border))
                .bg(background)
                .text_color(rgb(foreground))
                .child(text.clone()),
            id,
            true,
            on_remove,
        ),
        Role::Button,
        text,
    )
    .debug_selector(move || selector.to_string())
}
