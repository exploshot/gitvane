use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::atoms::{heading, muted_text};
use crate::element_ids::{SETTINGS_PAGE_ID, SETTINGS_PAGE_SELECTOR};
use crate::theme;

pub fn settings_page(body: impl IntoElement) -> AnyElement {
    div()
        .debug_selector(|| SETTINGS_PAGE_SELECTOR.to_owned())
        .id(SETTINGS_PAGE_ID)
        .flex_1()
        .min_w_0()
        .p_4()
        .overflow_y_scroll()
        .child(div().w_full().max_w(px(theme::SETTINGS_PAGE_MAX_WIDTH_PX)).child(body))
        .into_any_element()
}

pub fn settings_section(
    title: &'static str,
    description: &'static str,
    body: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(div().flex().flex_col().child(heading(title)).child(muted_text(description)))
        .child(body)
}

pub fn settings_shell(
    title: &'static str,
    subtitle: Option<SharedString>,
    controls: Option<impl IntoIterator<Item = AnyElement>>,
    close: impl IntoElement,
    tree: impl IntoElement,
    page: impl IntoElement,
    aside: impl IntoElement,
) -> Div {
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .p_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(div().flex().items_center().gap_3().child(close).child(
            div().flex().flex_col().child(heading(title)).children(subtitle.map(muted_text)),
        ))
        .child(div().flex().items_center().gap_2().children(controls.into_iter().flatten()));
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(header)
        .child(div().flex().flex_1().min_h_0().child(tree).child(page).child(aside))
}
