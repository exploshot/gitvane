use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Entity, Pixels, SharedString, Window, div, px, rgb};
use gpui_component::input::InputState;

use crate::atoms::{ButtonKind, button, chord_badges, input_field, section_title};
use crate::copy;
use crate::element_ids::{
    SHORTCUTS_BODY_ID, SHORTCUTS_CLOSE_ID, SHORTCUTS_CLOSE_SELECTOR, SHORTCUTS_EMPTY_SELECTOR,
    SHORTCUTS_FILTER_SELECTOR, SHORTCUTS_MODAL_SELECTOR, shortcut_group_selector,
    shortcut_row_selector,
};
use crate::molecules::empty_state;
use crate::shortcuts::{Platform, ReviewFixedRow, ShortcutEntry, ShortcutRegistry};
use crate::theme;

fn shortcut_row(id: &str, label: &'static str, tokens: Vec<SharedString>) -> Div {
    let selector = shortcut_row_selector(id);
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .py_1()
        .child(div().child(label))
        .child(chord_badges(tokens))
}

fn shortcut_section(group: &'static str, rows: Vec<&ShortcutEntry>, platform: Platform) -> Div {
    let selector = shortcut_group_selector(group);
    div()
        .debug_selector(move || selector)
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(group))
        .children(
            rows.into_iter()
                .map(|entry| shortcut_row(entry.id, entry.label, entry.tokens(platform))),
        )
}

fn fixed_section(rows: Vec<ReviewFixedRow>) -> Option<Div> {
    let selector = shortcut_group_selector(copy::SHORTCUT_GROUP_REVIEW_FIXED);
    (!rows.is_empty()).then(|| {
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_col()
            .gap_1()
            .child(section_title(copy::SHORTCUT_GROUP_REVIEW_FIXED))
            .children(rows.into_iter().map(|row| shortcut_row(row.label, row.label, row.tokens)))
    })
}

pub fn shortcuts_modal(
    registry: &ShortcutRegistry,
    query: &str,
    filter: &Entity<InputState>,
    max_height: Pixels,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let sections = registry.sections(query);
    let fixed = fixed_section(registry.review_fixed_rows(query));
    let empty = (sections.is_empty() && fixed.is_none())
        .then(|| empty_state(copy::SHORTCUTS_NO_MATCHES, None, SHORTCUTS_EMPTY_SELECTOR));
    div()
        .debug_selector(|| SHORTCUTS_MODAL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .w(px(theme::SHORTCUTS_MODAL_WIDTH_PX))
        .max_h(max_height)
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
        .child(
            div()
                .debug_selector(|| SHORTCUTS_FILTER_SELECTOR.to_owned())
                .child(input_field(filter)),
        )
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
                )
                .children(fixed),
        )
}
