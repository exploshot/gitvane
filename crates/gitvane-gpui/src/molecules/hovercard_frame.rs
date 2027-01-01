use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, Stateful, div, px, rgb};

use crate::atoms::{ClickHandler, IconName, icon, text_action};
use crate::copy;
use crate::element_ids::HOVERCARD_FOOTER_SELECTOR;
use crate::theme;

pub fn hovercard_frame(
    id: &'static str,
    header: Div,
    body: Div,
    actions: impl IntoIterator<Item = HovercardAction<impl Into<SharedString>>>,
    browser: Option<(&'static str, ClickHandler)>,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(|| id.to_owned())
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .line_height(px(theme::sized(theme::HOVERCARD_LINE_PX)))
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

pub fn hovercard_field(label: impl Into<SharedString>) -> Div {
    layout::column(px(theme::SPACE_4_PX)).child(hovercard_note(label))
}

pub fn hovercard_note(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .font_weight(FontWeight::NORMAL)
        .text_color(rgb(theme::palette().text_muted))
        .child(text.into())
}

pub fn hovercard_icon(glyph: IconName, color: u32) -> Div {
    layout::inline(layout::COMPACT)
        .flex_none()
        .h(px(theme::sized(theme::HOVERCARD_LINE_PX)))
        .child(icon(glyph, color))
}

type HovercardAction<L> = (&'static str, L, Option<ClickHandler>);
pub const NO_ACTIONS: [HovercardAction<&str>; 0] = [];

fn hovercard_footer(
    actions: impl IntoIterator<Item = HovercardAction<impl Into<SharedString>>>,
    browser: Option<(&'static str, ClickHandler)>,
) -> Option<Div> {
    let browser = browser
        .map(|(id, handler)| (id, SharedString::from(copy::COMMON_OPEN_IN_BROWSER), Some(handler)));
    let actions = actions.into_iter().map(|(id, label, handler)| (id, label.into(), handler));
    let actions: Vec<(_, SharedString, _)> = actions.chain(browser).collect();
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
