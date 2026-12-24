use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, div, px};

use crate::theme;
use gpui_base::h_flex;

pub struct DetailColumns {
    pub read: Div,
    pub side: Div,
    pub late: Option<Div>,
}

impl DetailColumns {
    pub fn stacked(self) -> Div {
        layout::column(layout::NORMAL).child(self.side).child(self.read).children(self.late)
    }
}

pub fn detail_columns(sections: DetailColumns, stacked: bool) -> Div {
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
        .child(
            layout::column(layout::NORMAL)
                .flex_none()
                .w(px(theme::DETAIL_SIDE_WIDTH_PX))
                .child(sections.side)
                .children(sections.late),
        )
}
