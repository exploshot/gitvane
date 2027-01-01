use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, div, px};

use crate::atoms::{ClickHandler, muted_text, text_action};
use crate::copy;
use crate::element_ids::{inspection_explain_id, inspection_sha_id};
use crate::model::InspectionRow;
use crate::theme::{self, ThemeStyle};

fn shrinking(column: Div, width_px: f32) -> Div {
    column.truncate().flex_shrink_1().min_w_0().w(px(width_px))
}

pub fn inspection_row(
    index: usize,
    row: &InspectionRow,
    navigate: ClickHandler,
    explain: ClickHandler,
) -> Div {
    layout::inline(layout::NORMAL)
        .size_full()
        .px(px(theme::SPACE_16_PX))
        .type_secondary()
        .child(
            text_action(inspection_sha_id(index), row.short.clone(), Some(navigate))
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
        .child(
            text_action(inspection_explain_id(index), copy::COMMON_EXPLAIN.as_str(), Some(explain))
                .flex_none(),
        )
}
