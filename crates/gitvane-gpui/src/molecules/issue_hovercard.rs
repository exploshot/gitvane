use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{
    BadgeTone, ButtonKind, avatar, badge, button, muted_text, skeleton_line, status_dot,
};
use crate::copy;
use crate::element_ids::{ISSUE_CARD_OPEN_ID, ISSUE_CARD_SELECTOR};
use crate::model::{CardValue, CardView, initials};
use crate::molecules::{hovercard_frame, hovercard_header};
use crate::theme;

fn value_row(value: &CardValue) -> Div {
    let palette = theme::palette();
    let text = if value.chip {
        badge(SharedString::from(value.text.clone()), BadgeTone::Neutral)
            .text_color(rgb(palette.text_secondary))
            .into_any_element()
    } else {
        div().flex_1().min_w_0().truncate().child(value.text.clone()).into_any_element()
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .children(
            value.avatar.as_ref().map(|login| avatar(initials(login), theme::ISSUE_AVATAR_PX)),
        )
        .children(value.color.map(status_dot))
        .child(text)
        .children(value.tag.as_ref().map(|tag| {
            div().flex_none().child(badge(SharedString::from(tag.clone()), BadgeTone::Neutral))
        }))
}

fn list_field(label: &'static str, items: &[CardValue]) -> Div {
    let body = div().flex().gap_1().children(items.iter().map(value_row));
    let body = if items.iter().all(|item| item.chip) { body.flex_wrap() } else { body.flex_col() };
    div().flex().flex_col().child(muted_text(label)).child(body)
}

pub fn card_sections(card: &CardView) -> Div {
    div().flex().flex_col().gap(px(theme::COMMIT_CARD_SECTION_GAP_PX)).children(
        card.sections
            .iter()
            .filter(|(_, lines)| !lines.is_empty())
            .map(|(label, lines)| list_field(label, lines)),
    )
}

pub fn issue_hovercard(card: &CardView) -> impl IntoElement + use<> {
    let palette = theme::palette();
    let web_url = card.web_url.clone();
    hovercard_frame(ISSUE_CARD_SELECTOR)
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
                    button(
                        ButtonKind::Secondary,
                        ISSUE_CARD_OPEN_ID,
                        copy::PROVIDER_CARD_OPEN,
                        true,
                        move |_, _, cx| cx.open_url(&url),
                    )
                })),
        )
}

pub fn issue_hovercard_loading() -> impl IntoElement + use<> {
    hovercard_frame(ISSUE_CARD_SELECTOR)
        .child(hovercard_header().child(copy::ISSUE_CARD_LOADING))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
                .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
                .child(skeleton_line(theme::ISSUE_CARD_SKELETON_LONG))
                .child(skeleton_line(theme::ISSUE_CARD_SKELETON_SHORT)),
        )
}
