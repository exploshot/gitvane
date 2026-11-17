use gpui::prelude::*;
use gpui::{SharedString, Stateful, div, rgb};

use crate::atoms::{IconName, IconSize, icon_sized, text_tooltip};
use crate::element_ids::FOOTER_BRANCH_SELECTOR;
use crate::theme;

pub fn branch_chip(name: impl Into<SharedString>) -> Stateful<gpui::Div> {
    identified_branch_chip(FOOTER_BRANCH_SELECTOR.to_owned(), name)
}

pub fn identified_branch_chip(id: String, name: impl Into<SharedString>) -> Stateful<gpui::Div> {
    let name = name.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .min_w_0()
        .gap_1()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_color(rgb(theme::palette().teal))
        .tooltip(text_tooltip(name.clone()))
        .child(icon_sized(IconName::GitBranch, IconSize::Branch, theme::palette().teal))
        .child(div().truncate().child(name))
}
