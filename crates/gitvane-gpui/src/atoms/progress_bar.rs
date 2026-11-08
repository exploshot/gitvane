use gpui::prelude::*;
use gpui::{Div, div, px, relative, rgb};

use crate::theme;

const FULL_PERCENT: f32 = 100.0;

pub fn progress_bar(percent: u8) -> Div {
    div()
        .flex_none()
        .w(px(theme::PROGRESS_TRACK_WIDTH_PX))
        .h(px(theme::PROGRESS_TRACK_HEIGHT_PX))
        .overflow_hidden()
        .rounded_full()
        .bg(rgb(theme::BORDER))
        .child(
            div()
                .h_full()
                .w(relative(f32::from(percent) / FULL_PERCENT))
                .rounded_full()
                .bg(rgb(theme::ACCENT)),
        )
}
