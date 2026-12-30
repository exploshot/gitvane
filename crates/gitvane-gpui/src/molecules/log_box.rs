use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, Stateful, div, rgb};

use crate::theme::{self, ThemeStyle};

#[derive(Clone)]
pub struct LogLine {
    pub text: SharedString,
    pub color: u32,
}

fn log_surface(id: impl Into<ElementId>, selector: &'static str) -> Stateful<Div> {
    gpui_base::v_flex()
        .id(id)
        .debug_selector(move || selector.to_owned())
        .radius_md()
        .bg(rgb(theme::palette().surface))
        .font_family(theme::MONO_FONT_FAMILY)
        .type_secondary()
}

fn log_text(line: LogLine) -> Div {
    div().text_color(rgb(line.color)).child(line.text)
}

pub fn log_box(
    id: impl Into<ElementId>,
    selector: &'static str,
    lines: impl IntoIterator<Item = LogLine>,
) -> Stateful<Div> {
    log_surface(id, selector).p_2().children(lines.into_iter().map(log_text))
}
