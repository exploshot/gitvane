use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::theme;

pub fn count_badge(count: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(theme::COUNT_BADGE_PADDING_X_PX))
        .rounded(px(theme::COUNT_BADGE_RADIUS_PX))
        .bg(rgb(theme::palette().surface))
        .text_size(px(theme::COUNT_BADGE_TEXT_PX))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(theme::palette().text_muted))
        .child(count.into())
}
