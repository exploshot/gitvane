use gpui::prelude::*;
use gpui::{Div, div, rgb};

use super::StackHandler;
use super::common::{kind_button, stack_button};
use crate::atoms::{BadgeTone, ButtonKind, action_click, badge, muted_text, text_action};
use crate::copy;
use crate::element_ids::{
    STACK_CONTINUE_SCAN_ID, STACK_DISMISS_UPSTREAM_ID, STACK_MERGE_MATCHED_SELECTOR,
    STACK_MERGE_SUMMARY_SELECTOR, STACK_MERGE_UNMATCHED_SELECTOR, STACK_REPARENT_ID,
    STACK_RESTACK_BANNER_SELECTOR, STACK_RESTACK_ID, STACK_UPSTREAM_SELECTOR,
    STACK_UPSTREAM_STACK_ID, stack_import_action_id, stack_import_id,
};
use crate::model::{StackAction, StackEntry, StackSections, StackUpstreamNotice};
use crate::molecules::{action_row, stack_grid};
use crate::theme;

pub fn import_banner(entries: &[StackEntry], on_action: &StackHandler) -> Option<Div> {
    if entries.is_empty() {
        return None;
    }
    let palette = theme::palette();
    Some(div().flex().flex_col().gap_1().children(entries.iter().enumerate().map(
        |(index, entry)| {
            div()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(rgb(palette.border))
                .bg(palette.accent_bg.rgba())
                .child(action_row(
                    stack_import_id(index),
                    &entry.label,
                    &entry.detail,
                    &entry.actions,
                    |label| stack_import_action_id(index, label),
                    on_action,
                    false,
                ))
        },
    )))
}

pub fn restack_banner(sections: &StackSections, on_action: &StackHandler) -> Option<Div> {
    if sections.behind == 0 || sections.can_apply || sections.can_submit {
        return None;
    }
    let palette = theme::palette();
    Some(
        div()
            .debug_selector(|| STACK_RESTACK_BANNER_SELECTOR.to_owned())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(palette.border))
            .bg(palette.accent_bg.rgba())
            .child(badge(copy::stack_behind(sections.behind), BadgeTone::Warning))
            .child(muted_text(copy::STACK_BEHIND_DETAIL).flex_1().min_w_0())
            .children(sections.can_preview.then(|| {
                kind_button(
                    ButtonKind::Primary,
                    STACK_RESTACK_ID,
                    copy::STACK_ACTION_PREVIEW,
                    true,
                    action_click(on_action, StackAction::Preview),
                )
            })),
    )
}

pub fn upstream_banner(notice: &StackUpstreamNotice, on_action: &StackHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .debug_selector(|| STACK_UPSTREAM_SELECTOR.to_owned())
                .flex()
                .items_center()
                .gap_2()
                .child(badge(notice.line.clone(), notice.tone))
                .children(notice.stack_name.as_ref().map(|name| {
                    text_action(
                        STACK_UPSTREAM_STACK_ID,
                        copy::stack_upstream_owner(name),
                        true,
                        action_click(on_action, StackAction::SelectUpstreamStack),
                    )
                }))
                .children(notice.reparent.then(|| {
                    stack_button(
                        STACK_REPARENT_ID,
                        copy::STACK_ACTION_REPARENT,
                        true,
                        action_click(on_action, StackAction::ReparentUpstream),
                    )
                }))
                .children(notice.incomplete.then(|| {
                    stack_button(
                        STACK_CONTINUE_SCAN_ID,
                        copy::STACK_ACTION_CONTINUE_SCAN,
                        true,
                        action_click(on_action, StackAction::ContinueUpstreamScan),
                    )
                }))
                .child(text_action(
                    STACK_DISMISS_UPSTREAM_ID,
                    copy::STACK_ACTION_DISMISS,
                    true,
                    action_click(on_action, StackAction::DismissUpstream),
                )),
        )
        .children(notice.merge_summary.as_ref().map(|summary| {
            div()
                .debug_selector(|| STACK_MERGE_SUMMARY_SELECTOR.to_owned())
                .child(muted_text(summary.clone()))
        }))
        .children(stack_grid(STACK_MERGE_MATCHED_SELECTOR, &notice.matched))
        .children(stack_grid(STACK_MERGE_UNMATCHED_SELECTOR, &notice.unmatched))
}
