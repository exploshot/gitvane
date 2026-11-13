use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, action_button, action_click, badge, lane_canvas, muted_text, section_title,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    STACK_APPLY_ID, STACK_CONFIRMATION, STACK_CREATE_ID, STACK_DISCARD_ID, STACK_FORM_CANCEL_ID,
    STACK_FORM_SELECTOR, STACK_FORM_SUBMIT_ID, STACK_LIST_ID, STACK_NOTICE_SELECTOR,
    STACK_PANEL_SELECTOR, STACK_PREVIEW_ID, STACK_REFRESH_ID, STACK_RENAME_ID,
    stack_branch_action_id, stack_branch_id, stack_candidate_action_id, stack_candidate_id,
    stack_chip_id, stack_commit_action_id, stack_commit_id, stack_operation_action_id,
    stack_operation_id, stack_preview_action_id, stack_preview_id, stack_rejected_action_id,
    stack_rejected_id, stack_restore_action_id, stack_restore_id,
};
use crate::model::{
    ManagementConfirmation, StackAction, StackBody, StackBranchRow, StackCard, StackEntry,
    StackForm, StackSections,
};
use crate::molecules::{action_row, empty_state, stack_card};
use crate::organisms::discard_confirmation;
use crate::theme;

pub type StackHandler = ActionHandler<StackAction>;

fn section(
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
            )
        }),
    ))
}

fn branch_section(rows: &[StackBranchRow], on_action: &StackHandler) -> Option<Div> {
    if rows.is_empty() {
        return None;
    }
    Some(div().flex().flex_col().gap_1().child(section_title(copy::STACK_BUILT_ON)).children(
        rows.iter().enumerate().map(|(index, row)| {
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(lane_canvas(
                            row.rail.clone(),
                            theme::GRAPH_RAIL_WIDTH_PX,
                            index,
                            None,
                        ))
                        .child(div().flex_1().min_w_0().child(action_row(
                            stack_branch_id(index),
                            &row.label,
                            &row.detail,
                            &row.actions,
                            |label| stack_branch_action_id(index, label),
                            on_action,
                        ))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl(px(theme::GRAPH_RAIL_WIDTH_PX))
                        .children(row.chips.iter().enumerate().map(|(position, chip)| {
                            let id = stack_chip_id(index, position);
                            div()
                                .debug_selector(move || id)
                                .child(badge(chip.label.clone(), chip.tone))
                        })),
                )
                .children(row.commits.iter().enumerate().map(|(position, commit)| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pl(px(theme::GRAPH_RAIL_WIDTH_PX))
                        .child(muted_text(commit.short_oid.clone()))
                        .child(div().flex_1().min_w_0().truncate().child(commit.subject.clone()))
                        .child(text_action(
                            stack_commit_action_id(index, position),
                            copy::STACK_ACTION_HISTORY,
                            true,
                            action_click(on_action, commit.action),
                        ))
                        .debug_selector({
                            let id = stack_commit_id(index, position);
                            move || id
                        })
                }))
                .children(row.more_commits.then(|| {
                    div()
                        .pl(px(theme::GRAPH_RAIL_WIDTH_PX))
                        .child(muted_text(copy::STACK_MORE_COMMITS))
                }))
        }),
    ))
}

fn preview_section(sections: &StackSections, on_action: &StackHandler) -> Option<Div> {
    if sections.preview.is_empty() {
        return None;
    }
    Some(div().flex().flex_col().gap_1().child(section_title(copy::STACK_PREVIEW_TITLE)).children(
        sections.preview.iter().enumerate().map(|(index, entry)| {
            action_row(
                stack_preview_id(index),
                &entry.label,
                &entry.detail,
                &entry.actions,
                |label| stack_preview_action_id(index, label),
                on_action,
            )
        }),
    ))
}

fn stack_rail(cards: &[StackCard], on_action: &StackHandler) -> Stateful<Div> {
    div()
        .id(STACK_LIST_ID)
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .w(px(theme::STACK_RAIL_WIDTH_PX))
        .max_h(px(theme::STACK_PANEL_MAX_HEIGHT_PX))
        .overflow_y_scroll()
        .child(section_title(copy::STACK_RAIL_TITLE))
        .children(cards.iter().enumerate().map(|(index, card)| stack_card(index, card, on_action)))
}

fn restack_actions(sections: &StackSections, on_action: &StackHandler) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .children(sections.can_preview.then(|| {
            action_button(
                STACK_PREVIEW_ID,
                copy::STACK_ACTION_PREVIEW,
                true,
                action_click(on_action, StackAction::Preview),
            )
        }))
        .children(sections.can_apply.then(|| {
            action_button(
                STACK_APPLY_ID,
                copy::STACK_ACTION_APPLY,
                true,
                action_click(on_action, StackAction::Apply),
            )
        }))
        .children(sections.can_apply.then(|| {
            action_button(
                STACK_DISCARD_ID,
                copy::STACK_ACTION_DISCARD,
                true,
                action_click(on_action, StackAction::DiscardPreview),
            )
        }))
}

fn body_content(body: &StackBody, on_action: &StackHandler) -> Div {
    match body {
        StackBody::Loading => {
            div().child(empty_state(copy::STACK_LOADING, None, STACK_NOTICE_SELECTOR))
        }
        StackBody::Notice(line) => div().child(empty_state(line, None, STACK_NOTICE_SELECTOR)),
        StackBody::Empty => div().child(empty_state(
            copy::STACK_EMPTY_TITLE,
            Some(copy::STACK_EMPTY_REASON),
            STACK_NOTICE_SELECTOR,
        )),
        StackBody::Sections(sections) => {
            div().flex().gap_3().child(stack_rail(&sections.stacks, on_action)).child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .children(
                        (!sections.heading.is_empty())
                            .then(|| div().child(section_title(sections.heading.clone()))),
                    )
                    .children(branch_section(&sections.branches, on_action))
                    .child(restack_actions(sections, on_action))
                    .children(preview_section(sections, on_action))
                    .children(section(
                        copy::STACK_OPERATIONS,
                        &sections.operations,
                        stack_operation_id,
                        stack_operation_action_id,
                        on_action,
                    ))
                    .children(section(
                        copy::STACK_CANDIDATES,
                        &sections.candidates,
                        stack_candidate_id,
                        stack_candidate_action_id,
                        on_action,
                    ))
                    .children(section(
                        copy::STACK_REJECTED,
                        &sections.rejected,
                        stack_rejected_id,
                        stack_rejected_action_id,
                        on_action,
                    ))
                    .children(section(
                        copy::STACK_RESTORE_POINTS,
                        &sections.restore_points,
                        stack_restore_id,
                        stack_restore_action_id,
                        on_action,
                    )),
            )
        }
    }
}

fn stack_form(
    form: StackForm,
    inputs: Vec<Stateful<Div>>,
    on_action: &StackHandler,
) -> Option<Div> {
    let submit = form.submit()?;
    Some(
        div()
            .debug_selector(|| STACK_FORM_SELECTOR.to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title(form.title()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(inputs.into_iter().map(|input| div().flex_1().child(input)))
                    .child(action_button(
                        STACK_FORM_SUBMIT_ID,
                        form.submit_label(),
                        true,
                        action_click(on_action, submit),
                    ))
                    .child(action_button(
                        STACK_FORM_CANCEL_ID,
                        copy::STACK_FORM_CANCEL,
                        true,
                        action_click(on_action, StackAction::CloseForm),
                    )),
            ),
    )
}

pub fn stack_panel(
    body: &StackBody,
    form: StackForm,
    can_rename: bool,
    inputs: Vec<Stateful<Div>>,
    confirmation: Option<ManagementConfirmation>,
    on_action: &StackHandler,
) -> Div {
    div()
        .debug_selector(|| STACK_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::STACK_TOGGLE))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(can_rename.then(|| {
                            text_action(
                                STACK_RENAME_ID,
                                copy::STACK_ACTION_RENAME,
                                true,
                                action_click(on_action, StackAction::OpenRename),
                            )
                        }))
                        .child(text_action(
                            STACK_CREATE_ID,
                            copy::STACK_ACTION_CREATE,
                            true,
                            action_click(on_action, StackAction::OpenCreate),
                        ))
                        .child(text_action(
                            STACK_REFRESH_ID,
                            copy::STACK_REFRESH,
                            true,
                            action_click(on_action, StackAction::Refresh),
                        )),
                ),
        )
        .children(stack_form(form, inputs, on_action))
        .children(confirmation.map(|text| {
            discard_confirmation(
                STACK_CONFIRMATION,
                text.title,
                &text.subject,
                text.warning,
                text.confirm,
                Box::new(action_click(on_action, StackAction::Confirm)),
                Box::new(action_click(on_action, StackAction::Cancel)),
            )
        }))
        .child(body_content(body, on_action))
}
