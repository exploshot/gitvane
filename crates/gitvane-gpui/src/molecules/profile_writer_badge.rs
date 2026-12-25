use gpui::prelude::*;
use gpui::{Div, Stateful, div, rgb};
use shared_types::profile_writer::ProfileWriterState;

use crate::atoms::TooltipExt;
use crate::copy;
use crate::element_ids::FOOTER_PROFILE_WRITER_SELECTOR;
use crate::theme;

pub fn profile_writer_badge(state: ProfileWriterState) -> Option<Stateful<Div>> {
    let label = copy::profile_writer_label(state)?;
    let unknown = matches!(state, ProfileWriterState::Unknown { .. });
    let badge = div()
        .id(FOOTER_PROFILE_WRITER_SELECTOR)
        .debug_selector(|| FOOTER_PROFILE_WRITER_SELECTOR.to_owned())
        .flex_none()
        .font_family(theme::MONO_FONT_FAMILY)
        .when(unknown, |badge| badge.text_color(rgb(theme::palette().warning)))
        .hint(copy::profile_writer_title(state))
        .child(label);
    Some(badge)
}
