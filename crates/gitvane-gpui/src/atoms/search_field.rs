use gpui::prelude::*;
use gpui::{ElementId, SharedString, Stateful, div, rgb};

use crate::atoms::{IconName, icon};
use crate::theme;

pub fn search_field(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
) -> Stateful<gpui::Div> {
    let border = if focused { theme::TEXT_MUTED } else { theme::BORDER };
    let shown = if text.is_empty() {
        div().text_color(rgb(theme::TEXT_MUTED)).child(placeholder)
    } else {
        div().child(SharedString::from(text.to_owned()))
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .w_full()
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(theme::SURFACE))
        .text_sm()
        .child(icon(IconName::Search, theme::TEXT_MUTED))
        .child(shown)
}
