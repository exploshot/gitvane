use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::ref_chip;
use crate::copy;
use crate::element_ids::BRANCH_CARD_ID;
use crate::model::BranchCardView;
use crate::molecules::{hovercard_frame, hovercard_header};
use crate::theme;

fn section(label: &'static str, body: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(theme::COMMIT_CARD_FIELD_GAP_PX))
        .child(
            div()
                .text_size(px(theme::COMMIT_CARD_LABEL_TEXT_PX))
                .text_color(rgb(theme::palette().text_muted))
                .child(label),
        )
        .child(body)
}

pub fn branch_hovercard(card: &BranchCardView) -> impl IntoElement {
    let palette = theme::palette();
    let entry = &card.entry;
    let header = hovercard_header()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(theme::COMMIT_CARD_IDENTITY_GAP_PX))
        .child(ref_chip(SharedString::from(entry.name.clone()), entry.tone, entry.kind))
        .child(
            div()
                .flex_none()
                .text_size(px(theme::COMMIT_CARD_TEXT_PX))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(rgb(palette.text_muted))
                .child(entry.kind_label()),
        );
    let relation = entry
        .tracking
        .sentence()
        .map(|line| div().text_color(rgb(palette.text_secondary)).child(SharedString::from(line)));
    let tip = div()
        .flex()
        .items_baseline()
        .gap(px(theme::COMMIT_CARD_IDENTITY_ROW_GAP_PX))
        .child(
            div()
                .flex_none()
                .font_family(theme::MONO_FONT_FAMILY)
                .text_color(rgb(palette.text_muted))
                .child(card.tip_short.clone()),
        )
        .child(div().flex_1().min_w_0().truncate().child(card.tip_summary.clone()));
    hovercard_frame(BRANCH_CARD_ID).child(header).child(
        div()
            .flex()
            .flex_col()
            .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
            .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
            .children(relation)
            .child(section(copy::BRANCH_CARD_TIP, tip)),
    )
}
