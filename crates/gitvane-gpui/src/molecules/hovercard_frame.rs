use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, FontWeight, Stateful, div, px, rgb};

use crate::atoms::{ClickHandler, text_action};
use crate::copy;
use crate::element_ids::HOVERCARD_FOOTER_SELECTOR;
use crate::theme;

pub fn hovercard_frame(
    id: &'static str,
    header: Div,
    body: Div,
    actions: impl IntoIterator<Item = HovercardAction>,
    browser: Option<(&'static str, ClickHandler)>,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(|| id.to_owned())
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .child(header)
        .child(body.gap(px(theme::SPACE_12_PX)).p(px(theme::SPACE_14_PX)))
        .children(hovercard_footer(actions, browser))
}

pub fn hovercard_header() -> Div {
    div()
        .px(px(theme::SPACE_14_PX))
        .py(px(theme::SPACE_10_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .text_size(px(theme::sized(theme::TYPE_TITLE_PX)))
        .font_weight(FontWeight::SEMIBOLD)
}

pub fn hovercard_field(label: &'static str) -> Div {
    layout::column(px(theme::SPACE_4_PX)).child(
        div()
            .text_size(px(theme::sized(theme::TEXT_10_PX)))
            .text_color(rgb(theme::palette().text_muted))
            .child(label),
    )
}

type HovercardAction = (&'static str, &'static str, Option<ClickHandler>);

fn hovercard_footer(
    actions: impl IntoIterator<Item = HovercardAction>,
    browser: Option<(&'static str, ClickHandler)>,
) -> Option<Div> {
    let browser = browser.map(|(id, handler)| (id, copy::REPO_PR_OPEN_BROWSER, Some(handler)));
    let actions: Vec<_> = actions.into_iter().chain(browser).collect();
    (!actions.is_empty()).then(|| {
        layout::wrap(px(theme::SPACE_12_PX))
            .debug_selector(|| HOVERCARD_FOOTER_SELECTOR.to_owned())
            .items_center()
            .px(px(theme::SPACE_14_PX))
            .py(px(theme::SPACE_10_PX))
            .border_t_1()
            .border_color(rgb(theme::palette().border))
            .children(
                actions.into_iter().map(|(id, label, handler)| text_action(id, label, handler)),
            )
    })
}
