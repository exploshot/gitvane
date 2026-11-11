use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};

use crate::atoms::{IconName, IconSize, count_badge, icon_sized};
use crate::theme;

pub fn section_header(title: &str, count: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::SECTION_HEADER_GAP_PX))
        .h(px(theme::SECTION_HEADER_HEIGHT_PX))
        .pl(px(theme::SECTION_HEADER_PADDING_LEFT_PX))
        .pr(px(theme::SECTION_HEADER_PADDING_RIGHT_PX))
        .child(icon_sized(IconName::ChevronDown, IconSize::Branch, theme::palette().text_muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(theme::SECTION_HEADER_TEXT_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::palette().text_muted))
                .child(SharedString::from(title.to_uppercase())),
        )
        .child(count_badge(count))
}
