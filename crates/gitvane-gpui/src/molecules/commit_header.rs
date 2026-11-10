use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::atoms::{muted_text, section_title};
use crate::element_ids::DETAIL_HEADER_SELECTOR;
use crate::model::CommitHeader;
use crate::theme;

pub fn commit_header(header: &CommitHeader) -> Div {
    div()
        .debug_selector(|| DETAIL_HEADER_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_none()
        .w(px(theme::DETAIL_HEADER_WIDTH_PX))
        .gap_1()
        .p_3()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
        .child(section_title(header.summary.clone()))
        .child(muted_text(header.signature.clone()))
        .child(
            div()
                .font_family(theme::MONO_FONT_FAMILY)
                .text_xs()
                .text_color(rgb(theme::TEAL))
                .child(header.short.clone()),
        )
        .child(muted_text(header.lineage()))
        .children(header.body.clone().map(|body| {
            div()
                .max_h(px(theme::DETAIL_BODY_MAX_HEIGHT_PX))
                .overflow_hidden()
                .child(muted_text(body))
        }))
}
