use gpui::prelude::*;
use gpui::{Div, FontWeight, div, px, rgb};

use crate::model::StatusCode;
use crate::theme;

fn tone(code: StatusCode) -> u32 {
    let palette = theme::palette();
    match code {
        StatusCode::Modified => palette.warning,
        StatusCode::Added => palette.success,
        StatusCode::Deleted | StatusCode::Conflicted => palette.danger,
        StatusCode::Renamed => palette.blue,
        StatusCode::Copied => palette.accent,
        StatusCode::Untracked => palette.teal,
    }
}

pub fn status_code(code: StatusCode) -> Div {
    div()
        .w(px(theme::STATUS_CODE_WIDTH_PX))
        .flex_none()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(tone(code)))
        .child(code.letter())
}
