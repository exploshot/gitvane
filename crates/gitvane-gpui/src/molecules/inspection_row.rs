use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};

use crate::atoms::{ClickHandler, muted_text, text_action};
use crate::copy;
use crate::element_ids::{inspection_before_id, inspection_sha_id};
use crate::model::InspectionRow;
use crate::theme;

pub struct InspectionRowHandlers {
    pub navigate: ClickHandler,
    pub before: Option<ClickHandler>,
}

fn shrinking(column: Div, width_px: f32) -> Div {
    column.truncate().flex_shrink_1().min_w_0().w(px(width_px))
}

pub fn inspection_row(index: usize, row: &InspectionRow, handlers: InspectionRowHandlers) -> Div {
    div()
        .flex()
        .size_full()
        .items_center()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .text_xs()
        .children(
            row.number.clone().map(|number| {
                muted_text(number).flex_none().w(px(theme::INSPECTION_NUMBER_WIDTH_PX))
            }),
        )
        .child(
            text_action(inspection_sha_id(index), row.short.clone(), true, handlers.navigate)
                .flex_none()
                .w(px(theme::INSPECTION_SHA_WIDTH_PX))
                .font_family(theme::MONO_FONT_FAMILY),
        )
        .child(shrinking(div().child(row.author.clone()), theme::INSPECTION_AUTHOR_WIDTH_PX))
        .child(shrinking(muted_text(row.date.clone()), theme::INSPECTION_DATE_WIDTH_PX))
        .child(
            shrinking(div().child(row.summary.clone()), theme::INSPECTION_SUMMARY_WIDTH_PX)
                .when(row.content.is_none(), |summary| summary.flex_1()),
        )
        .children(row.content.clone().map(|content| {
            div()
                .flex_1()
                .min_w(px(theme::INSPECTION_CONTENT_MIN_WIDTH_PX))
                .truncate()
                .font_family(theme::MONO_FONT_FAMILY)
                .child(content)
        }))
        .children(handlers.before.map(|before| {
            text_action(
                inspection_before_id(index),
                SharedString::from(copy::INSPECTION_BEFORE),
                true,
                before,
            )
            .flex_none()
        }))
}
