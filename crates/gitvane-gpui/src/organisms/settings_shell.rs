use gpui::prelude::*;
use gpui::{AnyElement, Div, div, rgb};

use crate::atoms::heading;
use crate::element_ids::{SETTINGS_PAGE_ID, SETTINGS_PAGE_SELECTOR};
use crate::theme;

pub fn settings_rows(rows: impl IntoIterator<Item = impl IntoElement>) -> Div {
    div().flex().flex_col().children(rows)
}

pub fn settings_page(body: impl IntoElement) -> AnyElement {
    div()
        .debug_selector(|| SETTINGS_PAGE_SELECTOR.to_owned())
        .id(SETTINGS_PAGE_ID)
        .flex_1()
        .min_w_0()
        .p_4()
        .overflow_y_scroll()
        .child(body)
        .into_any_element()
}

pub fn settings_shell(
    title: &'static str,
    controls: Option<impl IntoIterator<Item = AnyElement>>,
    tree: impl IntoElement,
    page: impl IntoElement,
) -> Div {
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .p_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(heading(title))
        .children(controls.into_iter().flatten());
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(header)
        .child(div().flex().flex_1().min_h_0().child(tree).child(page))
}

pub fn scope_pills(pills: impl IntoIterator<Item = impl IntoElement>) -> Div {
    div().flex().gap_2().children(pills)
}
