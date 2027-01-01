use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px};
use texts::Caption;

use std::rc::Rc;

use super::{StackCards, StackHandler};
use crate::atoms::{ButtonKind, ClickHandler, badge, button, meta_text, section_title, status_dot};
use crate::element_ids::stack_badge_focus_id;
use crate::model::{PullRequestRowView, StackAction, StackChip, StackEntry};
use crate::molecules::{
    PullRequestBadgeHandlers, action_row, keyed_hover, pull_request_badge_trigger,
};
use crate::organisms::pull_request_states::skeleton_rows;
use crate::theme;

pub fn pill(chip: &StackChip) -> Div {
    badge(chip.label.clone(), chip.tone)
}

pub fn status_word(chip: &StackChip) -> Div {
    layout::inline(layout::COMPACT)
        .min_w_0()
        .child(status_dot(chip.tone.color()).flex_none())
        .child(div().min_w_0().truncate().child(SharedString::from(chip.label.clone())))
}

pub fn ci_word(chip: &StackChip) -> Div {
    match chip.empty {
        true => div().child(meta_text(chip.label.clone())),
        false => status_word(chip),
    }
}

pub fn pull_request_trigger(
    row: &PullRequestRowView,
    row_id: &str,
    cards: &StackCards<'_>,
    on_action: &StackHandler,
) -> Stateful<Div> {
    let (ring, cx) = cards.focus;
    let show = StackAction::ShowPullRequest(row.number);
    let handler = Rc::clone(on_action);
    pull_request_badge_trigger(
        row,
        PullRequestBadgeHandlers {
            on_hover: keyed_hover(&cards.on_hover, &row.key),
            on_dismiss: Rc::clone(&cards.on_dismiss),
            on_open: Rc::new(move |cx| handler(show, cx)),
            focus: ring.handle(&stack_badge_focus_id(row_id, &row.key), cx),
            row_focus: cards.row_focus(row_id),
        },
    )
}

pub fn kind_button(
    kind: ButtonKind,
    id: &'static str,
    label: impl Into<SharedString>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    button(kind, id, label, on_click).debug_selector(move || id.to_owned())
}

pub fn stack_button(
    id: &'static str,
    label: impl Into<Caption>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let label: Caption = label.into();
    kind_button(ButtonKind::Secondary, id, label, on_click)
}

pub fn loading_body() -> Div {
    layout::row(px(theme::SPACE_12_PX))
        .flex_1()
        .min_h_0()
        .child(
            div()
                .flex_none()
                .w(px(theme::PANE_NAV_DEFAULT_PX))
                .child(skeleton_rows(theme::STACK_RAIL_SKELETON_ROWS)),
        )
        .child(layout::flexible().child(skeleton_rows(theme::STACK_SKELETON_ROWS)))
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
    Some(layout::column(layout::COMPACT).children(entries.iter().enumerate().map(
        |(index, entry)| {
            action_row(
                row_id(index),
                &entry.label,
                &entry.detail,
                &entry.actions,
                |label| action_id(index, label),
                on_action,
                |_| None,
            )
        },
    )))
}

pub fn entry_section(
    title: impl Into<Caption>,
    entries: &[StackEntry],
    row_id: fn(usize) -> String,
    action_id: fn(usize, &str) -> SharedString,
    on_action: &StackHandler,
) -> Option<Div> {
    let title: Caption = title.into();
    let rows = entry_rows(entries, row_id, action_id, on_action)?;
    Some(layout::column(layout::COMPACT).child(section_title(title)).child(rows))
}
