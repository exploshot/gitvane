use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{IconName, icon};
use crate::element_ids::FOOTER_BRANCH_SELECTOR;
use crate::theme;

pub fn branch_chip(name: impl Into<SharedString>) -> Div {
    div()
        .debug_selector(|| FOOTER_BRANCH_SELECTOR.to_owned())
        .flex()
        .items_center()
        .min_w_0()
        .gap_1()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_color(rgb(theme::TEAL))
        .child(icon(IconName::GitBranch, theme::TEAL))
        .child(div().truncate().child(name.into()))
}
