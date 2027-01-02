use gpui::prelude::*;
use gpui::{Div, div, px};
use gpui_base::h_flex;

use crate::atoms::mono_text;
use crate::theme;

pub fn timeline_row(time: Option<String>, marker: impl IntoElement, content: Div) -> Div {
    let column = time.map(|time| {
        let time = mono_text(time, theme::palette().text_muted);
        let column = div().flex_none().w(px(theme::AGENT_PAGE_TIME_COLUMN_PX)).whitespace_nowrap();
        column.child(time)
    });
    h_flex()
        .items_start()
        .gap_2()
        .py_1()
        .px(px(theme::SPACE_8_PX))
        .children(column)
        .child(div().flex_none().child(marker))
        .child(content.flex_1().min_w_0())
}
