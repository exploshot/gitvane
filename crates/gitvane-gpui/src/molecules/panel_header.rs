use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::section_title;
use crate::theme;

pub fn untitled_panel_header() -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px(gpui::px(theme::PANEL_PADDING_X_PX))
        .py_3()
}

pub fn panel_frame(selector: &'static str) -> Div {
    div()
        .debug_selector(|| selector.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
}

pub fn panel_header(title: impl Into<SharedString>) -> Div {
    untitled_panel_header().child(section_title(title).flex_1().min_w_0().truncate())
}
