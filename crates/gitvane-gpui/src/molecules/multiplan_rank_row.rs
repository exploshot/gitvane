use gpui::prelude::*;
use gpui::{Div, div, px};

use crate::atoms::{BadgeTone, ClickHandler, badge, muted_text};
use crate::model::MultiplanNextView;
use crate::molecules::multiplan_board_row;
use crate::theme;

pub fn multiplan_rank_row(
    next: &MultiplanNextView,
    id: impl Into<gpui::ElementId>,
    on_open: ClickHandler,
) -> Div {
    div().flex().flex_col().gap_1().child(muted_text(next.reason_line.clone())).child(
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
                id,
                on_open,
            ))),
    )
}
