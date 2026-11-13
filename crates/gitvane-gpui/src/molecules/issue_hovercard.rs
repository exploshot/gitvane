use gpui::prelude::*;
use gpui::{Div, FontWeight, div, px, rgb};

use super::commit_hovercard::field;
use crate::atoms::HoverHandler;
use crate::copy;
use crate::element_ids::ISSUE_CARD_SELECTOR;
use crate::model::IssueView;
use crate::theme;

pub fn issue_fields(view: &IssueView) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
        .children(
            view.fields.iter().map(|(label, value)| field(label).child(div().child(value.clone()))),
        )
        .children((!view.labels.is_empty()).then(|| {
            field(copy::ISSUE_LABELS)
                .child(div().child(view.labels.join(copy::ISSUE_LIST_SEPARATOR)))
        }))
}

pub fn issue_hovercard(view: &IssueView, on_hover: HoverHandler) -> impl IntoElement {
    let palette = theme::palette();
    let header = div()
        .px(px(theme::COMMIT_CARD_HEADER_PADDING_X_PX))
        .py(px(theme::COMMIT_CARD_HEADER_PADDING_Y_PX))
        .border_b_1()
        .border_color(rgb(palette.border))
        .text_size(px(theme::COMMIT_CARD_SUMMARY_TEXT_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .child(format!("{}{}{}", view.id, copy::ISSUE_DETAIL_SEPARATOR, view.summary));
    let description = view.description.as_ref().map(|text| {
        div()
            .max_h(px(theme::COMMIT_CARD_BODY_MAX_HEIGHT_PX))
            .overflow_hidden()
            .text_color(rgb(palette.text_secondary))
            .child(text.clone())
    });
    div()
        .id(ISSUE_CARD_SELECTOR)
        .debug_selector(|| ISSUE_CARD_SELECTOR.to_owned())
        .on_hover(move |hovered, window, cx| on_hover(hovered, window, cx))
        .text_size(px(theme::COMMIT_CARD_TEXT_PX))
        .child(header)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
                .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
                .children(description)
                .child(issue_fields(view)),
        )
}
