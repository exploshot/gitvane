use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px};

use super::StackHandler;
use crate::atoms::{ButtonKind, badge, button, section_title, status_dot};
use crate::model::{StackChip, StackEntry};
use crate::molecules::action_row;
use crate::organisms::pull_request_states::skeleton_rows;
use crate::theme;

pub fn pill(chip: &StackChip) -> Div {
    badge(chip.label.clone(), chip.tone)
}

pub fn status_word(chip: &StackChip) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .child(status_dot(chip.tone.color()).flex_none())
        .child(div().min_w_0().truncate().child(SharedString::from(chip.label.clone())))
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

pub fn kind_button(
    kind: ButtonKind,
    id: &'static str,
    label: &'static str,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(kind, id, label, enabled, on_click).debug_selector(move || id.to_owned())
}

pub fn stack_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    kind_button(ButtonKind::Secondary, id, label, enabled, on_click)
}

pub fn loading_body() -> Div {
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .gap(px(theme::STACK_CENTRE_GAP_PX))
        .child(
            div()
                .flex_none()
                .w(px(theme::STACK_RAIL_WIDTH_PX))
                .child(skeleton_rows(theme::STACK_RAIL_SKELETON_ROWS)),
        )
        .child(div().flex_1().min_w_0().child(skeleton_rows(theme::STACK_SKELETON_ROWS)))
}

pub fn entry_rows(
    entries: &[StackEntry],
    row_id: fn(usize) -> String,
    action_id: fn(usize, &str) -> SharedString,
    on_action: &StackHandler,
) -> Option<Div> {
    if entries.is_empty() {
        return None;
    }
    Some(div().flex().flex_col().gap_1().children(entries.iter().enumerate().map(
        |(index, entry)| {
            action_row(
                row_id(index),
                &entry.label,
                &entry.detail,
                &entry.actions,
                |label| action_id(index, label),
                on_action,
                false,
            )
        },
    )))
}

pub fn entry_section(
    title: &'static str,
    entries: &[StackEntry],
    row_id: fn(usize) -> String,
    action_id: fn(usize, &str) -> SharedString,
    on_action: &StackHandler,
) -> Option<Div> {
    let rows = entry_rows(entries, row_id, action_id, on_action)?;
    Some(div().flex().flex_col().gap_1().child(section_title(title)).child(rows))
}
