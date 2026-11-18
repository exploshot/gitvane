use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div};

use super::StackHandler;
use crate::atoms::{ButtonKind, badge, button, section_title};
use crate::model::{StackChip, StackEntry};
use crate::molecules::action_row;

pub fn pill(chip: &StackChip) -> Div {
    badge(chip.label.clone(), chip.tone)
}

pub fn scroll_column(id: &'static str, selector: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(|| selector.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .h_full()
        .min_h_0()
        .overflow_y_scroll()
}

pub fn stack_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(ButtonKind::Secondary, id, label, enabled, on_click)
        .debug_selector(move || id.to_owned())
}

pub fn entry_section(
    title: &'static str,
    entries: &[StackEntry],
    row_id: fn(usize) -> String,
    action_id: fn(usize, &str) -> SharedString,
    on_action: &StackHandler,
) -> Option<Div> {
    if entries.is_empty() {
        return None;
    }
    Some(div().flex().flex_col().gap_1().child(section_title(title)).children(
        entries.iter().enumerate().map(|(index, entry)| {
            action_row(
                row_id(index),
                &entry.label,
                &entry.detail,
                &entry.actions,
                |label| action_id(index, label),
                on_action,
                false,
            )
        }),
    ))
}
