use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::atoms::{heading, muted_text};
use crate::element_ids::{SETTINGS_PAGE_ID, SETTINGS_PAGE_SELECTOR};
use crate::theme;

pub struct SettingsPageHeader {
    pub breadcrumb: SharedString,
    pub title: &'static str,
    pub description: &'static str,
}

pub fn settings_page(header: Option<SettingsPageHeader>, body: impl IntoElement) -> AnyElement {
    let heading_block = header.map(|header| {
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(theme::TYPE_CAPTION_PX))
                    .text_color(rgb(theme::palette().text_muted))
                    .child(header.breadcrumb),
            )
            .child(heading(header.title))
            .child(muted_text(header.description))
    });
    div()
        .debug_selector(|| SETTINGS_PAGE_SELECTOR.to_owned())
        .id(SETTINGS_PAGE_ID)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .p_4()
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_4()
                .w_full()
                .max_w(px(theme::SETTINGS_PAGE_MAX_WIDTH_PX))
                .children(heading_block)
                .child(body),
        )
        .into_any_element()
}

pub fn settings_shell(
    title: &'static str,
    subtitle: Option<SharedString>,
    controls: Option<impl IntoIterator<Item = AnyElement>>,
    close: impl IntoElement,
    tree: impl IntoElement,
    page: impl IntoElement,
    aside: Option<impl IntoElement>,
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
    div().flex().flex_col().size_full().child(header).child(
        div().flex().flex_1().min_h_0().child(tree).child(page).child(match aside {
            Some(aside) => aside.into_any_element(),
            None => div().flex_none().w(px(theme::SETTINGS_ASIDE_WIDTH_PX)).into_any_element(),
        }),
    )
}
