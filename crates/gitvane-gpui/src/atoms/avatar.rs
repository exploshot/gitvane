use gpui::prelude::*;
use gpui::{Div, SharedString, div, linear_color_stop, linear_gradient, px, rgb};

use crate::theme;

pub fn avatar(initials: impl Into<SharedString>, size_px: f32) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .rounded_full()
        .bg(linear_gradient(
            theme::AVATAR_GRADIENT_ANGLE_DEG,
            linear_color_stop(rgb(palette.accent), 0.0),
            linear_color_stop(rgb(palette.blue), 1.0),
        ))
        .text_size(px(theme::AVATAR_TEXT_PX))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(palette.on_accent))
        .child(initials.into())
}

pub fn tinted_avatar(
    initials: impl Into<SharedString>,
    size_px: f32,
    text_px: f32,
    tint: usize,
) -> Div {
    let palette = theme::palette();
    let tints = [
        palette.accent,
        palette.blue,
        palette.teal,
        palette.pink,
        palette.success,
        palette.warning,
    ];
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .rounded_full()
        .bg(rgb(tints[tint % tints.len()]))
        .text_size(px(text_px))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(palette.on_accent))
        .child(initials.into())
}
