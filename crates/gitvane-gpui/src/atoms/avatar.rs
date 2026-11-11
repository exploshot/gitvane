use gpui::prelude::*;
use gpui::{Div, SharedString, div, linear_color_stop, linear_gradient, px, rgb};

use crate::theme;

pub fn avatar(initials: impl Into<SharedString>, size_px: f32) -> Div {
    let palette = theme::palette();
    let on_accent = if palette.is_dark { palette.background } else { theme::ON_ACCENT_LIGHT };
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
        .text_color(rgb(on_accent))
        .child(initials.into())
}
