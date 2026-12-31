use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::atoms::{ScrollRegion, heading, muted_text};
use crate::copy::About;
use crate::element_ids::{SETTINGS_PAGE_HEADER_SELECTOR, SETTINGS_PAGE_ID, SETTINGS_PAGE_SELECTOR};
use crate::molecules::explained_title;
use crate::theme;
use gpui_base::v_flex;

pub struct SettingsPageHeader {
    pub breadcrumb: SharedString,
    pub title: ::texts::Caption,
    pub about: Option<&'static About>,
    pub action: Option<AnyElement>,
}

pub fn settings_page(
    header: Option<SettingsPageHeader>,
    body: impl IntoElement,
    actions: Option<AnyElement>,
) -> AnyElement {
    let heading_block = header.map(|header| {
        let titles = v_flex()
            .child(
                div()
                    .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                    .text_color(rgb(theme::palette().text_muted))
                    .child(header.breadcrumb),
            )
            .child(match header.about {
                Some(about) => {
                    explained_title(heading(header.title), SETTINGS_PAGE_ID, header.title, about)
                }
                None => div().child(heading(header.title)),
            });
        layout::row(layout::LOOSE)
            .items_end()
            .justify_between()
            .child(titles)
            .children(header.action)
    });
    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .children(heading_block.map(|block| {
            div()
                .debug_selector(|| SETTINGS_PAGE_HEADER_SELECTOR.to_owned())
                .flex_shrink_0()
                .px_4()
                .py_4()
                .border_b_1()
                .border_color(rgb(theme::palette().border))
                .child(page_width().child(block))
        }))
        .child(
            v_flex()
                .debug_selector(|| SETTINGS_PAGE_SELECTOR.to_owned())
                .flex_1()
                .min_h_0()
                .p_4()
                .scroll_y(SETTINGS_PAGE_ID)
                .child(page_width().child(body)),
        )
        .children(actions.map(|actions| {
            div()
                .flex_shrink_0()
                .px_4()
                .py_3()
                .border_t_1()
                .border_color(rgb(theme::palette().border))
                .child(page_width().child(actions))
        }))
        .into_any_element()
}

fn page_width() -> Div {
    layout::column(layout::WIDE).w_full().max_w(px(theme::PAGE_MAX_FORM_PX))
}

pub fn settings_shell(
    title: &'static str,
    subtitle: Option<SharedString>,
    controls: Option<impl IntoIterator<Item = AnyElement>>,
    close: impl IntoElement,
    tree: impl IntoElement,
    page: impl IntoElement,
) -> Div {
    let header = gpui_base::h_flex()
        .justify_between()
        .p_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            layout::inline(layout::LOOSE)
                .child(close)
                .child(v_flex().child(heading(title)).children(subtitle.map(muted_text))),
        )
        .child(layout::inline(layout::NORMAL).children(controls.into_iter().flatten()));
    v_flex()
        .size_full()
        .min_h_0()
        .child(header)
        .child(div().flex().flex_1().min_h_0().child(tree).child(page))
}
