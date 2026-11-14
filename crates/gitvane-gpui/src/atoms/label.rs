use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, rgb};

use crate::theme;

pub fn heading(text: impl Into<SharedString>) -> Div {
    div().text_xl().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub fn section_title(text: impl Into<SharedString>) -> Div {
    div().text_sm().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub fn muted_text(text: impl Into<SharedString>) -> Div {
    div().text_sm().text_color(rgb(theme::palette().text_muted)).child(text.into())
}

pub fn meta_text(text: impl Into<SharedString>) -> Div {
    div().text_xs().text_color(rgb(theme::palette().text_muted)).child(text.into())
}
