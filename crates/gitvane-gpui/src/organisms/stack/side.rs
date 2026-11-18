use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, Stateful, div};

use super::StackHandler;
use super::common::{entry_section, pill, scroll_column, stack_button};
use crate::atoms::{
    BadgeTone, action_click, badge, caps_title, meta_text, muted_text, text_action,
};
use crate::copy;
use crate::element_ids::{
    STACK_INSPECTOR_SELECTOR, STACK_JOIN_GATE_SELECTOR, STACK_RESTACK_SUBTREE_ID,
    STACK_RESTORE_EMPTY_SELECTOR, STACK_RESTORE_OVERFLOW_ID, STACK_SIDE_COLUMN_ID,
    STACK_SUBMIT_SUBTREE_ID, STACK_TIMELINE_SELECTOR, STACK_WALK_NEXT_ID,
    STACK_WALK_POSITION_SELECTOR, STACK_WALK_PREVIOUS_ID, stack_clean_up_action_id,
    stack_clean_up_id, stack_inspector_field_id, stack_operation_action_id, stack_operation_id,
    stack_pause_action_id, stack_pause_detail_action_id, stack_pause_detail_id, stack_pause_id,
    stack_restore_action_id, stack_restore_branches_action_id, stack_restore_branches_id,
    stack_restore_id, stack_step_action_id, stack_step_id,
};
use crate::model::{StackAction, StackInspector, StackRestoreRow, StackSections};
use crate::molecules::{empty_state, inspector_field_row};

fn branch_details(inspector: &StackInspector, on_action: &StackHandler) -> Div {
    div()
        .debug_selector(|| STACK_INSPECTOR_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(inspector.branch.clone()),
                )
                .children(inspector.gate.as_ref().map(|gate| {
                    div().debug_selector(|| STACK_JOIN_GATE_SELECTOR.to_owned()).child(pill(gate))
                })),
        )
        .children(inspector.fields.iter().map(|field| {
            let id = stack_inspector_field_id(&field.label.to_lowercase().replace(' ', "-"));
            inspector_field_row(field.label, field.value.clone(), None).debug_selector(move || id)
        }))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    stack_button(
                        STACK_RESTACK_SUBTREE_ID,
                        copy::STACK_ACTION_RESTACK_SUBTREE,
                        true,
                        action_click(on_action, StackAction::PreviewSubtree),
                    )
                    .flex_1(),
                )
                .child(
                    stack_button(
                        STACK_SUBMIT_SUBTREE_ID,
                        copy::STACK_ACTION_SUBMIT_SUBTREE,
                        true,
                        action_click(on_action, StackAction::SubmitSubtree),
                    )
                    .flex_1(),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(text_action(
                    STACK_WALK_PREVIOUS_ID,
                    copy::STACK_WALK_PREVIOUS,
                    inspector.can_previous,
                    action_click(on_action, StackAction::WalkPrevious),
                ))
                .child(
                    div()
                        .debug_selector(|| STACK_WALK_POSITION_SELECTOR.to_owned())
                        .child(muted_text(inspector.position.clone())),
                )
                .child(text_action(
                    STACK_WALK_NEXT_ID,
                    copy::STACK_WALK_NEXT,
                    inspector.can_next,
                    action_click(on_action, StackAction::WalkNext),
                )),
        )
}

fn restore_row(index: usize, row: &StackRestoreRow, on_action: &StackHandler) -> Div {
    let selector = stack_restore_id(index);
    let summary = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .text_sm()
                .child(div().min_w_0().child(SharedString::from(row.label.clone())))
                .child(badge(row.count.clone(), BadgeTone::Neutral)),
        )
        .children(row.age.as_ref().map(|age| meta_text(age.clone())));
    let actions = div().flex().flex_none().items_start().gap_2().children(row.actions.iter().map(
        |(action, label)| {
            text_action(
                stack_restore_action_id(index, label),
                *label,
                true,
                action_click(on_action, *action),
            )
        },
    ));
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .debug_selector(move || selector.clone())
                .flex()
                .items_start()
                .justify_between()
                .gap_2()
                .child(summary)
                .child(actions),
        )
        .child(text_action(
            stack_restore_branches_action_id(index, copy::STACK_RESTORE_BRANCHES_SLUG),
            row.disclosure.clone(),
            true,
            action_click(on_action, StackAction::ToggleRestore(index)),
        ))
        .children(row.expanded.then(|| {
            div()
                .debug_selector(move || stack_restore_branches_id(index))
                .flex()
                .flex_col()
                .children(row.branches.iter().map(|line| muted_text(line.clone())))
        }))
}

fn restore_section(sections: &StackSections, on_action: &StackHandler) -> Div {
    if sections.restore_points.is_empty() {
        return div().child(empty_state(
            copy::STACK_RESTORE_EMPTY,
            None,
            STACK_RESTORE_EMPTY_SELECTOR,
        ));
    }
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(
            sections
                .restore_points
                .iter()
                .enumerate()
                .map(|(index, row)| restore_row(index, row, on_action)),
        )
        .children(sections.restore_overflow.as_ref().map(|label| {
            text_action(
                STACK_RESTORE_OVERFLOW_ID,
                label.clone(),
                true,
                action_click(on_action, StackAction::ToggleRestoreOverflow),
            )
        }))
}

pub fn side_body(sections: &StackSections, on_action: &StackHandler) -> Stateful<Div> {
    scroll_column(STACK_SIDE_COLUMN_ID, STACK_TIMELINE_SELECTOR)
        .p_2()
        .children(sections.inspector.as_ref().map(|inspector| branch_details(inspector, on_action)))
        .children(entry_section(
            copy::STACK_OPERATIONS,
            &sections.operations,
            stack_operation_id,
            stack_operation_action_id,
            on_action,
        ))
        .children(entry_section(
            copy::STACK_PAUSES,
            &sections.pauses,
            stack_pause_id,
            stack_pause_action_id,
            on_action,
        ))
        .children(entry_section(
            copy::STACK_PAUSE_DETAIL,
            &sections.pause_detail,
            stack_pause_detail_id,
            stack_pause_detail_action_id,
            on_action,
        ))
        .children(entry_section(
            copy::STACK_STEPS,
            &sections.steps,
            stack_step_id,
            stack_step_action_id,
            on_action,
        ))
        .children(entry_section(
            copy::STACK_CLEAN_UP_SECTION,
            &sections.clean_up,
            stack_clean_up_id,
            stack_clean_up_action_id,
            on_action,
        ))
        .child(caps_title(copy::STACK_RESTORE_POINTS_TITLE))
        .child(restore_section(sections, on_action))
}
