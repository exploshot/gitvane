use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{BadgeTone, badge};
use crate::element_ids::multiplan_row_selector;
use crate::model::MultiplanRowView;
use crate::theme;

pub fn scaled_badge(label: impl Into<SharedString>, tone: BadgeTone, scale: f32) -> Div {
    badge(label, tone)
        .h(px(theme::STATUS_PILL_HEIGHT_PX * scale))
        .px(px(theme::STATUS_PILL_PADDING_X_PX * scale))
        .text_size(px(theme::STATUS_PILL_TEXT_PX * scale))
}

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
        .gap(px(theme::MULTIPLAN_ROW_GAP_PX * scale))
        .py(px(theme::MULTIPLAN_ROW_GAP_PX * scale))
        .text_size(px(theme::TYPE_ROW_PRIMARY_PX * scale))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(theme::MULTIPLAN_ROW_INLINE_GAP_PX * scale))
                .child(meta(&row.key))
                .child(div().flex_1().min_w_0().truncate().child(SharedString::from(row.title.clone()))),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(theme::MULTIPLAN_ROW_INLINE_GAP_PX * scale))
                .child(meta(&row.repository))
                .child(meta(&row.group))
                .children(row.pills.iter().map(|pill| scaled_badge(pill.label.clone(), pill.tone, scale))),
        )
}
