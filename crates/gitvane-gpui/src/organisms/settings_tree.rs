use gpui::prelude::*;
use gpui::{Div, IntoElement, div, px, rgb};
use shared_types::settings_schema::SettingCategory;

use crate::atoms::{ActionHandler, action_click, muted_text, pressable};
use crate::copy;
use crate::element_ids::{SETTINGS_EMPTY_SELECTOR, SETTINGS_TREE_SELECTOR, settings_category_id};
use crate::model::CategoryEntry;
use crate::molecules::empty_state;
use crate::theme;

pub fn settings_tree(
    search: impl IntoElement,
    entries: &[CategoryEntry],
    selected: Option<SettingCategory>,
    on_select: &ActionHandler<SettingCategory>,
) -> Div {
    let rows = entries.iter().map(|entry| {
        let label = copy::category_label(entry.category);
        let active = Some(entry.category) == selected;
        pressable(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px_3()
                .py_1()
                .rounded_md()
                .text_sm()
                .bg(rgb(if active {
                    theme::palette().surface_raised
                } else {
                    theme::palette().surface
                }))
                .child(label)
                .child(muted_text(entry.count.to_string())),
            settings_category_id(label),
            true,
            action_click(on_select, entry.category),
        )
    });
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
        .child(search)
        .children(rows)
        .children(
            entries
                .is_empty()
                .then(|| empty_state(copy::SETTINGS_NO_MATCHES, None, SETTINGS_EMPTY_SELECTOR)),
        )
}
