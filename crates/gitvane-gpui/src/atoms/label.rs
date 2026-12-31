use gpui::prelude::*;
use std::ops::Range;

use gpui::{Div, FontWeight, HighlightStyle, SharedString, Stateful, StyledText, div, px, rgb};

use crate::atoms::tooltip::TooltipExt;
use crate::theme::{self, ThemeStyle};

pub fn heading(text: impl Into<SharedString>) -> Div {
    div().text_xl().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub fn section_title(text: impl Into<SharedString>) -> Div {
    div().type_primary().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub fn clamped_text(
    id: &'static str,
    text: impl Into<SharedString>,
    lines: usize,
) -> Stateful<Div> {
    let text = text.into();
    div().id(id).min_w_0().line_clamp(lines).text_ellipsis().hint(text.clone()).child(text)
}

pub fn caps_title(text: impl AsRef<str>) -> Div {
    div()
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::palette().text_muted))
        .child(SharedString::from(text.as_ref().to_uppercase()))
}

pub fn muted_text(text: impl Into<SharedString>) -> Div {
    div().type_primary().text_color(rgb(theme::palette().text_muted)).child(text.into())
}

pub fn meta_text(text: impl Into<SharedString>) -> Div {
    div().type_secondary().text_color(rgb(theme::palette().text_muted)).child(text.into())
}

pub fn steady_hint(text: impl Into<SharedString>) -> Div {
    meta_text(text)
        .h(px(theme::HINT_LINE_HEIGHT_PX * theme::HINT_LINES as f32))
        .flex_shrink_0()
        .line_height(px(theme::HINT_LINE_HEIGHT_PX))
        .line_clamp(theme::HINT_LINES)
}

pub fn mono_text(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_color(rgb(color))
        .child(text.into())
}

pub fn marked_text(text: impl Into<SharedString>, ranges: &[Range<usize>]) -> StyledText {
    let style = HighlightStyle {
        color: Some(rgb(theme::palette().accent).into()),
        font_weight: Some(FontWeight::BOLD),
        ..HighlightStyle::default()
    };
    StyledText::new(text).with_highlights(ranges.iter().map(|range| (range.clone(), style)))
}
