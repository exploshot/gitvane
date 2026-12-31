use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Entity, Pixels, SharedString, Window, div, px, rgb};
use gpui_component::input::InputState;

use crate::atoms::{chord_badges, input_field, scroll_column, secondary_button, section_title};
use crate::copy;
use crate::element_ids::{
    SHORTCUTS_BODY_ID, SHORTCUTS_CLOSE_ID, SHORTCUTS_EMPTY_SELECTOR, SHORTCUTS_FILTER_SELECTOR,
    SHORTCUTS_MODAL_SELECTOR, review_fixed_row_id, shortcut_group_selector, shortcut_row_selector,
};
use crate::molecules::content_layout as layout;
use crate::molecules::{empty_state, outlined_card, section_frame};
use crate::shortcuts::ShortcutRegistry;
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

fn section(group: ::texts::Text, rows: impl Iterator<Item = Div>) -> Div {
    let selector = shortcut_group_selector(&group);
    let list = layout::column(layout::COMPACT).children(rows);
    section_frame(section_title(group), None::<Div>, [list]).debug_selector(move || selector)
}

pub fn shortcuts_modal(
    registry: &ShortcutRegistry,
    query: &str,
    filter: &Entity<InputState>,
    max_height: Pixels,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let sections = registry.sections(query);
    let fixed = registry.review_fixed_keys(query);
    let fixed = (!fixed.is_empty()).then(|| {
        let rows = fixed.into_iter().map(|row| {
            shortcut_row(&review_fixed_row_id(row.id), row.label.as_str(), row.tokens())
        });
        section(copy::SHORTCUT_GROUP_REVIEW_FIXED, rows)
    });
    let hints = registry.list_key_hints(query);
    let hints = (!hints.is_empty()).then(|| {
        let rows = hints.into_iter().map(|row| {
            shortcut_row(&review_fixed_row_id(row.id), row.label.as_str(), row.tokens())
        });
        section(copy::SHORTCUT_GROUP_LIST_KEYS, rows)
    });
    let empty = (sections.is_empty() && fixed.is_none() && hints.is_none())
        .then(|| empty_state(copy::SHORTCUTS_NO_MATCHES.as_str(), None, SHORTCUTS_EMPTY_SELECTOR));
    outlined_card()
        .debug_selector(|| SHORTCUTS_MODAL_SELECTOR.to_owned())
        .gap_2()
        .w(px(theme::SHORTCUTS_MODAL_WIDTH_PX))
        .max_h(max_height)
        .p_3()
        .bg(rgb(theme::palette().surface_raised))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().child(copy::SHORTCUTS_TITLE.as_str()))
                .child(
                    secondary_button(SHORTCUTS_CLOSE_ID, copy::SHORTCUTS_CLOSE.as_str(), close)
                        .debug_selector(|| SHORTCUTS_CLOSE_ID.to_owned()),
                ),
        )
        .child(
            div()
                .debug_selector(|| SHORTCUTS_FILTER_SELECTOR.to_owned())
                .child(input_field(filter)),
        )
        .child(
            scroll_column(SHORTCUTS_BODY_ID)
                .debug_selector(|| SHORTCUTS_BODY_ID.to_owned())
                .gap_2()
                .children(empty)
                .children(sections.into_iter().map(|(group, rows)| {
                    section(
                        group,
                        rows.into_iter().map(|entry| {
                            shortcut_row(
                                entry.id,
                                entry.label.as_str(),
                                entry.tokens(registry.platform()),
                            )
                        }),
                    )
                }))
                .children(fixed)
                .children(hints),
        )
}
