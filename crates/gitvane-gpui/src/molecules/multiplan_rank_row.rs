use gpui::prelude::*;
use gpui::{Div, div, px};

use crate::atoms::{BadgeTone, ClickHandler, badge, muted_text};
use crate::element_ids::multiplan_next_open_id;
use crate::model::MultiplanNextView;
use crate::molecules::multiplan_board_row;
use crate::theme;

pub fn multiplan_rank_row(next: &MultiplanNextView, on_open: ClickHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(muted_text(next.reasons.join(crate::copy::MULTIPLAN_REASON_SEPARATOR)))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .w(px(theme::MULTIPLAN_RANK_BADGE_WIDTH_PX))
                        .child(badge(next.rank.to_string(), BadgeTone::Accent)),
                )
                .child(div().flex_1().min_w_0().child(multiplan_board_row(
                    &next.row,
                    next.action,
                    multiplan_next_open_id(&next.row.id),
                    on_open,
                ))),
        )
}
