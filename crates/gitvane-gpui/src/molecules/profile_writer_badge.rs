use gpui::prelude::*;
use gpui::{Div, div, rgb};
use shared_types::profile_writer::ProfileWriterState;

use crate::copy;
use crate::element_ids::FOOTER_PROFILE_WRITER_SELECTOR;
use crate::theme;

pub fn profile_writer_badge(state: ProfileWriterState) -> Div {
    let unknown = matches!(state, ProfileWriterState::Unknown { .. });
    div()
        .debug_selector(|| FOOTER_PROFILE_WRITER_SELECTOR.to_owned())
        .flex_none()
        .font_family(theme::MONO_FONT_FAMILY)
        .when(unknown, |badge| badge.text_color(rgb(theme::WARNING)))
        .child(copy::profile_writer_label(state))
}
