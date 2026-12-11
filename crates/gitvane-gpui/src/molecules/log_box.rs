use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, Stateful, div, rgb};

use crate::theme::{self, ThemeStyle};

pub struct LogLine {
    pub text: SharedString,
    pub color: u32,
}

pub fn log_box(
    id: impl Into<ElementId>,
    selector: &'static str,
    lines: impl IntoIterator<Item = LogLine>,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || selector.to_owned())
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .p_2()
        .radius_md()
        .bg(rgb(theme::palette().surface))
        .font_family(theme::MONO_FONT_FAMILY)
        .type_secondary()
        .children(lines.into_iter().map(|line| div().text_color(rgb(line.color)).child(line.text)))
}
