use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Window, div, px, relative, rgb};

use crate::atoms::{BadgeTone, ButtonKind, badge, button, search_field, section_title};
use crate::copy;
use crate::element_ids::{
    SHORTCUTS_BODY_ID, SHORTCUTS_CLOSE_ID, SHORTCUTS_CLOSE_SELECTOR, SHORTCUTS_EMPTY_SELECTOR,
    SHORTCUTS_FILTER_ID, SHORTCUTS_FILTER_SELECTOR, SHORTCUTS_MODAL_SELECTOR,
    shortcut_group_selector, shortcut_row_selector,
};
use crate::molecules::empty_state;
use crate::shortcuts::{Platform, ShortcutEntry, ShortcutRegistry};
use crate::theme;

fn shortcut_row(entry: &ShortcutEntry, platform: Platform) -> Div {
    let selector = shortcut_row_selector(entry.id);
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .py_1()
        .child(div().child(entry.label))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .font_family(theme::MONO_FONT_FAMILY)
                .children(
                    entry
                        .tokens(platform)
                        .into_iter()
                        .map(|token| badge(token, BadgeTone::Neutral)),
                ),
        )
}

fn shortcut_section(group: &'static str, rows: Vec<&ShortcutEntry>, platform: Platform) -> Div {
    let selector = shortcut_group_selector(group);
    div()
        .debug_selector(move || selector)
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(group))
        .children(rows.into_iter().map(|entry| shortcut_row(entry, platform)))
}

pub fn shortcuts_modal(
    registry: &ShortcutRegistry,
    query: &str,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let sections = registry.sections(query);
    let empty = sections
        .is_empty()
        .then(|| empty_state(copy::SHORTCUTS_NO_MATCHES, None, SHORTCUTS_EMPTY_SELECTOR));
    div()
        .debug_selector(|| SHORTCUTS_MODAL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .w(px(theme::SHORTCUTS_MODAL_WIDTH_PX))
        .max_h(relative(theme::SHORTCUTS_MODAL_MAX_HEIGHT_FRACTION))
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface_raised))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().child(copy::SHORTCUTS_TITLE))
                .child(
                    button(
                        ButtonKind::Secondary,
                        SHORTCUTS_CLOSE_ID,
                        copy::SHORTCUTS_CLOSE,
                        true,
                        close,
                    )
                    .debug_selector(|| SHORTCUTS_CLOSE_SELECTOR.to_owned()),
                ),
        )
        .child(div().debug_selector(|| SHORTCUTS_FILTER_SELECTOR.to_owned()).child(search_field(
            SHORTCUTS_FILTER_ID,
            query,
            copy::SHORTCUTS_FILTER_PLACEHOLDER,
            true,
        )))
        .child(
            div()
                .id(SHORTCUTS_BODY_ID)
                .flex()
                .flex_col()
                .gap_2()
                .overflow_y_scroll()
                .children(empty)
                .children(
                    sections
                        .into_iter()
                        .map(|(group, rows)| shortcut_section(group, rows, registry.platform())),
                ),
        )
}
