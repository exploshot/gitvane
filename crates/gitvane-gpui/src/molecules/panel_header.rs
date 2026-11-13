use gpui::prelude::*;
use gpui::{Div, SharedString, div};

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

pub fn panel_header(title: impl Into<SharedString>) -> Div {
    untitled_panel_header().child(section_title(title).flex_1().min_w_0().truncate())
}
