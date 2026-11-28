use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::badge_scaled;
use crate::element_ids::multiplan_row_selector;
use crate::model::{MultiplanRepositoryLabel, MultiplanRowView};
use crate::theme;

pub(crate) fn multiplan_meta_text(text: impl Into<SharedString>, scale: f32) -> Div {
    div()
        .text_size(px(theme::TYPE_META_PX * scale))
        .text_color(rgb(theme::palette().text_muted))
        .child(text.into())
}

pub fn multiplan_repository_label(label: &MultiplanRepositoryLabel, scale: f32) -> Div {
    div()
        .flex()
        .min_w_0()
        .overflow_hidden()
        .items_baseline()
        .gap(px(theme::MULTIPLAN_ROW_INLINE_GAP_PX * scale))
        .child(
            div()
                .text_size(px(theme::TYPE_ROW_SECONDARY_PX * scale))
                .text_color(rgb(theme::palette().text_secondary))
                .flex_none()
                .child(SharedString::from(label.name.clone())),
        )
        .children(label.path.clone().map(|path| {
            multiplan_meta_text(path, scale)
                .font_family(theme::MONO_FONT_FAMILY)
                .min_w_0()
                .truncate()
        }))
}

pub fn multiplan_row(row: &MultiplanRowView, scale: f32) -> Div {
    let selector = multiplan_row_selector(&row.key);
    let meta = |text: &String| multiplan_meta_text(text.clone(), scale);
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
                .children((row.key != row.title).then(|| meta(&row.key).min_w_0().truncate()))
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
                .child(multiplan_repository_label(&row.repository, scale).flex_1())
                .child(meta(&row.group).flex_none()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(theme::MULTIPLAN_ROW_INLINE_GAP_PX * scale))
                .children(
                    row.pills.iter().map(|pill| badge_scaled(pill.label.clone(), pill.tone, scale)),
                ),
        )
}
