use gpui::prelude::*;
use gpui::{Div, Stateful, div, rgb};

use crate::atoms::{TooltipExt, avatar, icon, meta_text};
use crate::copy;
use crate::element_ids::review_timeline_row_id;
use crate::model::ReviewTimelineRow;
use crate::theme;
use gpui_base::v_flex;

fn timeline_row(index: usize, row: &ReviewTimelineRow) -> Stateful<Div> {
    div()
        .id(review_timeline_row_id(index))
        .hint(row.absolute.clone())
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .child(icon(row.icon, theme::palette().text_muted))
        .child(avatar(row.initials.clone(), theme::TIMELINE_AVATAR_PX).image(row.picture.clone()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(rgb(theme::palette().text))
                .child(copy::review_event_line(&row.actor, row.summary)),
        )
        .child(meta_text(row.relative.clone()))
}

pub fn timeline_list(rows: &[ReviewTimelineRow]) -> Div {
    v_flex().gap_1().children(rows.iter().enumerate().map(|(index, row)| timeline_row(index, row)))
}
