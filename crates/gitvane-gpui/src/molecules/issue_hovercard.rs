use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::atoms::{HoverHandler, action_button, badge, muted_text};
use crate::copy;
use crate::element_ids::{ISSUE_CARD_OPEN_ID, ISSUE_CARD_SELECTOR};
use crate::model::CardView;
use crate::molecules::{hovercard_frame, hovercard_header};
use crate::theme;

fn list_field(label: &'static str, items: &[String]) -> Div {
    div()
        .flex()
        .flex_col()
        .child(muted_text(label))
        .child(div().flex().flex_col().children(items.iter().map(|item| div().child(item.clone()))))
}

pub fn card_sections(card: &CardView) -> Div {
    div().flex().flex_col().gap(px(theme::COMMIT_CARD_SECTION_GAP_PX)).children(
        card.sections
            .iter()
            .filter(|(_, lines)| !lines.is_empty())
            .map(|(label, lines)| list_field(label, lines)),
    )
}

pub fn issue_hovercard(card: &CardView, on_hover: HoverHandler) -> impl IntoElement {
    let palette = theme::palette();
    let web_url = card.web_url.clone();
    hovercard_frame(ISSUE_CARD_SELECTOR, on_hover)
        .child(hovercard_header().child(card.heading.clone()))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
                .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
                .children(card.description.as_ref().map(|text| {
                    div()
                        .max_h(px(theme::COMMIT_CARD_BODY_MAX_HEIGHT_PX))
                        .overflow_hidden()
                        .text_color(rgb(palette.text_secondary))
                        .child(text.clone())
                }))
                .children((!card.badges.is_empty()).then(|| {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(card.badges.iter().map(|(label, tone)| badge(*label, *tone)))
                }))
                .child(card_sections(card))
                .children(web_url.map(|url| {
                    action_button(
                        ISSUE_CARD_OPEN_ID,
                        copy::PROVIDER_CARD_OPEN,
                        true,
                        move |_, _, cx| cx.open_url(&url),
                    )
                })),
        )
}
