use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};

use crate::theme::{self, ThemeStyle};

pub fn heading(text: impl Into<SharedString>) -> Div {
    div().text_xl().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub fn section_title(text: impl Into<SharedString>) -> Div {
    div().type_primary().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub fn caps_title(text: &str) -> Div {
    div()
        .text_size(px(theme::TYPE_CAPTION_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::palette().text_muted))
        .child(SharedString::from(text.to_uppercase()))
}

pub fn muted_text(text: impl Into<SharedString>) -> Div {
    div().type_primary().text_color(rgb(theme::palette().text_muted)).child(text.into())
}

pub fn meta_text(text: impl Into<SharedString>) -> Div {
    div().type_secondary().text_color(rgb(theme::palette().text_muted)).child(text.into())
}

pub fn mono_text(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .text_size(px(theme::TYPE_ROW_SECONDARY_PX))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_color(rgb(color))
        .child(text.into())
}
