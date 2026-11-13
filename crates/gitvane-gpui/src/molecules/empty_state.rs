use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{IconName, IconSize, icon, icon_sized, muted_text};
use crate::theme;

pub fn empty_state(
    line: &'static str,
    detail: Option<&'static str>,
    selector: impl Into<String>,
) -> Div {
    let selector = selector.into();
    div()
        .debug_selector(move || selector.clone())
        .py_4()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().child(SharedString::from(line)))
        .children(detail.map(muted_text))
}

pub fn truncation_notice(
    truncated: bool,
    line: &'static str,
    selector: &'static str,
) -> Option<Div> {
    truncated.then(|| empty_state(line, None, selector))
}

pub fn searched_empty_state(line: &'static str, selector: &'static str) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .py_4()
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .child(icon(IconName::Search, theme::palette().text_muted))
        .child(div().child(SharedString::from(line)))
}

pub fn icon_empty_state(name: IconName, line: &'static str, selector: &'static str) -> Div {
    let palette = theme::palette();
    div()
        .debug_selector(move || selector.to_owned())
        .flex()
        .items_start()
        .gap(px(theme::MESSAGE_EMPTY_GAP_PX))
        .px(px(theme::MESSAGE_EMPTY_PADDING_X_PX))
        .py(px(theme::MESSAGE_EMPTY_PADDING_Y_PX))
        .text_size(px(theme::MESSAGE_EMPTY_TEXT_PX))
        .text_color(rgb(palette.text_secondary))
        .child(icon_sized(name, IconSize::Row, palette.text_muted))
        .child(div().child(SharedString::from(line)))
}
