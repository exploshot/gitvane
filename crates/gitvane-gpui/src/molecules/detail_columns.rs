use gpui::prelude::*;
use gpui::{Div, ElementId, ScrollHandle, div, px};

use crate::atoms::scrollbar_frame;
use crate::element_ids::{ISSUE_DETAIL_SCROLL_ID, SCROLL_FRAME_SUFFIX};
use crate::molecules::IssueDetailSections;
use crate::theme;
use gpui_base::h_flex;

pub fn detail_columns(scroll: &ScrollHandle, sections: IssueDetailSections) -> Div {
    let id = ElementId::from(ISSUE_DETAIL_SCROLL_ID);
    let frame_id = (id.clone(), SCROLL_FRAME_SUFFIX);
    let body = div().id(id).child(sections.read);
    h_flex()
        .items_start()
        .gap(px(theme::SPACE_16_PX))
        .child(
            scrollbar_frame(frame_id, scroll, body)
                .w(px(theme::DETAIL_READING_WIDTH_PX))
                .flex_none(),
        )
        .child(div().flex_none().w(px(theme::DETAIL_SIDE_WIDTH_PX)).child(sections.side))
}
