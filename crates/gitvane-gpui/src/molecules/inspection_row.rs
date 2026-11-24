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
        .child(
            div()
                .truncate()
                .flex_none()
                .w(px(theme::INSPECTION_AUTHOR_WIDTH_PX))
                .child(row.author.clone()),
        )
        .child(muted_text(row.date.clone()).flex_none().w(px(theme::INSPECTION_DATE_WIDTH_PX)))
        .child(
            div()
                .truncate()
                .when(row.content.is_some(), |summary| {
                    summary.flex_none().w(px(theme::INSPECTION_SUMMARY_WIDTH_PX))
                })
                .when(row.content.is_none(), |summary| summary.flex_1().min_w_0())
                .child(row.summary.clone()),
        )
        .children(row.content.clone().map(|content| {
            div().flex_1().min_w_0().truncate().font_family(theme::MONO_FONT_FAMILY).child(content)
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
