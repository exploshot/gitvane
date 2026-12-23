use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, px, rgb};

use crate::atoms::section_title;
use crate::theme;

pub fn untitled_panel_header() -> Div {
    layout::inline(layout::LOOSE).justify_between().px(gpui::px(theme::SPACE_16_PX)).py_3()
}

pub fn panel_frame(selector: &'static str) -> Div {
    layout::column(layout::NORMAL)
        .debug_selector(|| selector.to_owned())
        .px(px(theme::SPACE_16_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
}

pub fn panel_header(title: impl Into<SharedString>) -> Div {
    untitled_panel_header().child(section_title(title).flex_1().min_w_0().truncate())
}
