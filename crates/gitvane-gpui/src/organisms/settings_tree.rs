use gpui::prelude::*;
use gpui::{Div, IntoElement, div, px, rgb};
use shared_types::settings_schema::SettingCategory;

use crate::atoms::{ActionHandler, action_click, muted_text, pressable, section_title};
use crate::copy;
use crate::element_ids::{
    SETTINGS_EMPTY_SELECTOR, SETTINGS_SEARCH_ID, SETTINGS_TREE_SELECTOR, managed_page_id,
    settings_category_id, settings_category_selector,
};
use crate::model::{CategoryEntry, ManagedPage};
use crate::molecules::empty_state;
use crate::theme;

pub fn settings_tree_row(label: &'static str, active: bool, count: Option<usize>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .px_3()
        .py_1()
        .rounded_md()
        .text_sm()
        .bg(rgb(if active { theme::palette().surface_raised } else { theme::palette().surface }))
        .child(label)
        .children(count.map(|count| muted_text(count.to_string())))
}

pub fn settings_tree_frame() -> Div {
    div()
        .debug_selector(|| SETTINGS_TREE_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .w(px(theme::SETTINGS_TREE_WIDTH_PX))
        .p_3()
        .h_full()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
}

pub fn settings_tree(
    search: impl IntoElement,
    entries: &[CategoryEntry],
    selected: Option<SettingCategory>,
    on_select: &ActionHandler<SettingCategory>,
    pages: &[ManagedPage],
    managed: Option<ManagedPage>,
    on_managed: &ActionHandler<ManagedPage>,
) -> Div {
    let rows = entries.iter().map(|entry| {
        let label = copy::category_label(entry.category);
        let active = managed.is_none() && Some(entry.category) == selected;
        pressable(
            settings_tree_row(label, active, Some(entry.count))
                .debug_selector(|| settings_category_selector(label)),
            settings_category_id(label),
            true,
            action_click(on_select, entry.category),
        )
    });
    let managed_rows = pages.iter().copied().map(|page| {
        let label = copy::page_label(page);
        pressable(
            settings_tree_row(label, managed == Some(page), None),
            managed_page_id(label),
            true,
            action_click(on_managed, page),
        )
    });
    settings_tree_frame()
        .child(div().debug_selector(|| SETTINGS_SEARCH_ID.to_owned()).child(search))
        .children(rows)
        .children((!pages.is_empty()).then(|| section_title(copy::MANAGED_SECTION)))
        .children(managed_rows)
        .children(
            (entries.is_empty() && pages.is_empty())
                .then(|| empty_state(copy::SETTINGS_NO_MATCHES, None, SETTINGS_EMPTY_SELECTOR)),
        )
}
