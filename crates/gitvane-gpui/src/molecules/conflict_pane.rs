use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, Stateful, div, px, rgb};

use crate::atoms::{diff_line, muted_text, section_title};
use crate::copy;
use crate::model::{Emphasis, PaneText};
use crate::theme;

pub fn conflict_editor_pane(id: SharedString, title: &'static str, field: Stateful<Div>) -> Div {
    pane_frame(id, title, field)
}

pub fn conflict_pane(id: SharedString, title: &'static str, text: Option<&PaneText>) -> Div {
    let body = match text {
        None => div().p_2().child(muted_text(copy::CONFLICT_UNDECIDED)),
        Some(PaneText::Absent) => div().p_2().child(muted_text(copy::CONFLICT_ABSENT)),
        Some(PaneText::Binary) => div().p_2().child(muted_text(copy::CONFLICT_BINARY)),
        Some(PaneText::Lines(lines)) => {
            let omitted = lines.len().saturating_sub(theme::CONFLICT_PANE_MAX_LINES);
            div()
                .flex()
                .flex_col()
                .children(lines.iter().take(theme::CONFLICT_PANE_MAX_LINES).map(|line| {
                    div().h(px(theme::CONFLICT_ROW_HEIGHT_PX)).flex().child(diff_line(
                        &[line.number],
                        Some(line.origin),
                        false,
                        SharedString::from(line.text.clone()),
                        &Emphasis::default(),
                    ))
                }))
                .children((omitted > 0).then(|| {
                    div()
                        .p_2()
                        .child(muted_text(SharedString::from(copy::conflict_truncated(omitted))))
                }))
        }
    };
    pane_frame(id, title, body)
}

fn pane_frame(id: SharedString, title: &'static str, body: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(div().px_2().py_1().child(section_title(title)))
        .child(
            div()
                .id(ElementId::from(id))
                .h(px(theme::CONFLICT_PANES_HEIGHT_PX))
                .overflow_y_scroll()
                .child(body),
        )
}
