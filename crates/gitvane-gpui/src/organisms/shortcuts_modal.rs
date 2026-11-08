use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Window, div, px, rgb};

use crate::atoms::action_button;
use crate::copy;
use crate::element_ids::{
    SHORTCUTS_CLOSE_ID, SHORTCUTS_CLOSE_SELECTOR, SHORTCUTS_MODAL_SELECTOR, shortcut_row_selector,
};
use crate::shortcuts::{ShortcutEntry, ShortcutRegistry};
use crate::theme;

fn shortcut_row(entry: &ShortcutEntry, registry: &ShortcutRegistry) -> Div {
    let selector = shortcut_row_selector(entry.id);
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .py_1()
        .child(
            div()
                .flex()
                .flex_col()
                .child(div().child(entry.label))
                .child(div().text_xs().text_color(rgb(theme::TEXT_MUTED)).child(entry.group)),
        )
        .child(
            div()
                .font_family(theme::MONO_FONT_FAMILY)
                .child(entry.chord.label(registry.platform())),
        )
}

pub fn shortcuts_modal(
    registry: &ShortcutRegistry,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .debug_selector(|| SHORTCUTS_MODAL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .w(px(theme::SHORTCUTS_MODAL_WIDTH_PX))
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::SURFACE_RAISED))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().child(copy::SHORTCUTS_TITLE))
                .child(
                    action_button(SHORTCUTS_CLOSE_ID, copy::SHORTCUTS_CLOSE, true, close)
                        .debug_selector(|| SHORTCUTS_CLOSE_SELECTOR.to_owned()),
                ),
        )
        .children(registry.entries().into_iter().map(|entry| shortcut_row(entry, registry)))
}
