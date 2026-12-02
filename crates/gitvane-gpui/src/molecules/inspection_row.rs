use gpui::prelude::*;
use gpui::{Div, div, px};

use crate::atoms::{ClickHandler, muted_text, press, text_action};
use crate::element_ids::inspection_sha_id;
use crate::model::InspectionRow;
use crate::theme;

fn shrinking(column: Div, width_px: f32) -> Div {
    column.truncate().flex_shrink_1().min_w_0().w(px(width_px))
}

pub fn inspection_row(index: usize, row: &InspectionRow, navigate: ClickHandler) -> Div {
    div()
        .flex()
        .size_full()
        .items_center()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .text_xs()
        .child(
            text_action(inspection_sha_id(index), row.short.clone(), press(navigate))
                .flex_none()
                .w(px(theme::INSPECTION_SHA_WIDTH_PX))
                .font_family(theme::MONO_FONT_FAMILY),
        )
        .child(shrinking(div().child(row.author.clone()), theme::INSPECTION_AUTHOR_WIDTH_PX))
        .child(shrinking(muted_text(row.date.clone()), theme::INSPECTION_DATE_WIDTH_PX))
        .child(
            shrinking(div().child(row.summary.clone()), theme::INSPECTION_SUMMARY_WIDTH_PX)
                .flex_1(),
        )
}
