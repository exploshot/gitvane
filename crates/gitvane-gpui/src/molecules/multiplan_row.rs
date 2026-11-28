use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::badge_scaled;
use crate::element_ids::multiplan_row_selector;
use crate::model::MultiplanRowView;
use crate::theme;

pub fn multiplan_row(row: &MultiplanRowView, scale: f32) -> Div {
    let selector = multiplan_row_selector(&row.key);
    let meta = |text: &String| {
        div()
            .text_size(px(theme::TYPE_META_PX * scale))
            .text_color(rgb(theme::palette().text_muted))
            .child(SharedString::from(text.clone()))
    };
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(theme::MULTIPLAN_ROW_GAP_PX * scale))
        .py(px(theme::MULTIPLAN_ROW_GAP_PX * scale))
        .text_size(px(theme::TYPE_ROW_PRIMARY_PX * scale))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(theme::MULTIPLAN_ROW_INLINE_GAP_PX * scale))
                .child(meta(&row.key).min_w_0().truncate())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(row.title.clone())),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(theme::MULTIPLAN_ROW_INLINE_GAP_PX * scale))
                .child(meta(&row.repository).min_w_0().truncate())
                .child(meta(&row.group).min_w_0().truncate()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(theme::MULTIPLAN_ROW_INLINE_GAP_PX * scale))
                .children(
                    row.pills
                        .iter()
                        .take(theme::MULTIPLAN_NODE_MAX_PILLS)
                        .map(|pill| badge_scaled(pill.label.clone(), pill.tone, scale)),
                ),
        )
}
