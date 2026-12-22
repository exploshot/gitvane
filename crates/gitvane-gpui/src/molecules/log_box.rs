use gpui::prelude::*;
use gpui::{Div, ElementId, ListState, SharedString, Stateful, div, rgb};

use crate::atoms::measured_list;
use crate::theme::{self, ThemeStyle};

#[derive(Clone)]
pub struct LogLine {
    pub text: SharedString,
    pub color: u32,
}

fn log_surface(id: impl Into<ElementId>, selector: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || selector.to_owned())
        .flex()
        .flex_col()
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

pub fn log_list(
    id: &'static str,
    selector: &'static str,
    state: &ListState,
    lines: Vec<LogLine>,
) -> Stateful<Div> {
    measured_list(id, state, log_surface(id, selector), move |index, _, _| {
        div()
            .w_full()
            .px_2()
            .when(index == 0, Styled::pt_2)
            .when(index + 1 == lines.len(), Styled::pb_2)
            .children(lines.get(index).cloned().map(log_text))
            .into_any_element()
    })
}
