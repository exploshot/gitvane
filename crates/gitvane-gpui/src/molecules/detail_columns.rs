use gpui::prelude::*;
use gpui::{Div, div, px};

use crate::molecules::IssueDetailSections;
use crate::theme;
use gpui_base::h_flex;

pub fn detail_columns(sections: IssueDetailSections, stacked: bool) -> Div {
    if stacked {
        return sections.stacked();
    }
    h_flex()
        .items_start()
        .justify_center()
        .gap(px(theme::SPACE_16_PX))
        .child(
            div().flex_1().min_w_0().max_w(px(theme::DETAIL_READING_WIDTH_PX)).child(sections.read),
        )
        .child(div().flex_none().w(px(theme::DETAIL_SIDE_WIDTH_PX)).child(sections.side))
}
