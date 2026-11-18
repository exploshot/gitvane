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
    let palette = theme::palette();
    let (crumb, heading_block) = match header {
        Some(header) => (
            Some(header.breadcrumb),
            Some(
                div()
                    .flex()
                    .flex_col()
                    .child(heading(header.title))
                    .child(muted_text(header.description)),
            ),
        ),
        None => (None, None),
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .children(crumb.map(|crumb| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(theme::ROW_H_PX))
                .px_4()
                .border_b_1()
                .border_color(rgb(palette.border))
                .text_size(px(theme::TYPE_CAPTION_PX))
                .text_color(rgb(palette.text_muted))
                .child(crumb)
        }))
        .child(
            div()
                .debug_selector(|| SETTINGS_PAGE_SELECTOR.to_owned())
                .id(SETTINGS_PAGE_ID)
                .flex()
                .flex_col()
                .items_center()
                .flex_1()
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
                ),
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
