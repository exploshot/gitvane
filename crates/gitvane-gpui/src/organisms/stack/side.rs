use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div};
use gpui_component::scroll::Scrollable;

use super::StackHandler;
use super::common::{entry_section, pill, stack_button};
use crate::atoms::{
    BadgeTone, action_click, badge, caps_title, meta_text, muted_text, press, press_if, pressable,
    scroll_column, text_action,
};
use crate::copy;
use crate::element_ids::{
    STACK_INSPECTOR_CHECKOUT_ID, STACK_INSPECTOR_OPEN_PR_ID, STACK_INSPECTOR_SELECTOR,
    STACK_JOIN_GATE_SELECTOR, STACK_RESTACK_SUBTREE_ID, STACK_RESTORE_EMPTY_SELECTOR,
    STACK_RESTORE_OVERFLOW_ID, STACK_SIDE_COLUMN_ID, STACK_SUBMIT_SUBTREE_ID,
    STACK_TIMELINE_SELECTOR, STACK_WALK_NEXT_ID, STACK_WALK_POSITION_SELECTOR,
    STACK_WALK_PREVIOUS_ID, stack_clean_up_action_id, stack_clean_up_id, stack_inspector_field_id,
    stack_operation_action_id, stack_operation_id, stack_order_row_id, stack_pause_action_id,
    stack_pause_detail_action_id, stack_pause_detail_id, stack_pause_id, stack_restore_action_id,
    stack_restore_branches_action_id, stack_restore_branches_id, stack_restore_id,
    stack_step_action_id, stack_step_id,
};
use crate::model::{StackAction, StackInspector, StackRestoreRow, StackSections};
use crate::molecules::{empty_state, inspector_field_row};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn inspector_header(inspector: &StackInspector, on_action: &StackHandler) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .type_primary()
                .font_weight(FontWeight::SEMIBOLD)
                .line_clamp(theme::STACK_TITLE_MAX_LINES)
                .child(SharedString::from(inspector.title.clone())),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(meta_text(inspector.branch.clone()).min_w_0().truncate())
                .children(inspector.gate.as_ref().map(|gate| {
                    div().debug_selector(|| STACK_JOIN_GATE_SELECTOR.to_owned()).child(pill(gate))
                })),
        )
        .child(muted_text(inspector.pull_request.clone()))
        .child(
            div()
                .flex()
                .gap_2()
                .children(inspector.checkout.map(|action| {
                    stack_button(
                        STACK_INSPECTOR_CHECKOUT_ID,
                        copy::STACK_ACTION_CHECKOUT,
                        press(action_click(on_action, action)),
                    )
                }))
                .children(inspector.open_pull_request.map(|action| {
                    stack_button(
                        STACK_INSPECTOR_OPEN_PR_ID,
                        copy::STACK_ACTION_OPEN_PR,
                        press(action_click(on_action, action)),
                    )
                })),
        )
}

fn merge_order(inspector: &StackInspector, on_action: &StackHandler) -> Div {
    v_flex().gap_1().child(caps_title(copy::STACK_MERGE_ORDER_TITLE)).children(
        inspector.order.iter().enumerate().map(|(index, row)| {
            let body = div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .radius_md()
                .type_primary()
                .child(meta_text(row.number.clone()).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(row.branch.clone())),
                )
                .children(
                    row.selected.then(|| badge(copy::STACK_ORDER_SELECTED, BadgeTone::Accent)),
                );
            pressable(body, stack_order_row_id(index), press(action_click(on_action, row.select)))
        }),
    )
}

fn branch_details(inspector: &StackInspector, on_action: &StackHandler) -> Div {
    div()
        .debug_selector(|| STACK_INSPECTOR_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .child(inspector_header(inspector, on_action))
        .children(inspector.fields.iter().map(|field| {
            let id = stack_inspector_field_id(&field.label.to_lowercase().replace(' ', "-"));
            inspector_field_row(field.label, field.value.clone(), None).debug_selector(move || id)
        }))
        .child(
            v_flex()
                .gap_2()
                .child(
                    stack_button(
                        STACK_RESTACK_SUBTREE_ID,
                        copy::STACK_ACTION_RESTACK_SUBTREE,
                        press(action_click(on_action, StackAction::PreviewSubtree)),
                    )
                    .w_full(),
                )
                .child(
                    stack_button(
                        STACK_SUBMIT_SUBTREE_ID,
                        copy::STACK_ACTION_SUBMIT_SUBTREE,
                        press(action_click(on_action, StackAction::SubmitSubtree)),
                    )
                    .w_full(),
                ),
        )
        .child(merge_order(inspector, on_action))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(text_action(
                    STACK_WALK_PREVIOUS_ID,
                    copy::STACK_WALK_PREVIOUS,
                    press_if(
                        inspector.can_previous,
                        action_click(on_action, StackAction::WalkPrevious),
                    ),
                ))
                .child(
                    div()
                        .debug_selector(|| STACK_WALK_POSITION_SELECTOR.to_owned())
                        .child(muted_text(inspector.position.clone())),
                )
                .child(text_action(
                    STACK_WALK_NEXT_ID,
                    copy::STACK_WALK_NEXT,
                    press_if(inspector.can_next, action_click(on_action, StackAction::WalkNext)),
                )),
        )
}

fn restore_row(index: usize, row: &StackRestoreRow, on_action: &StackHandler) -> Div {
    let selector = stack_restore_id(index);
    let summary = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .type_primary()
                .child(div().min_w_0().child(SharedString::from(row.label.clone())))
                .child(badge(row.count.clone(), BadgeTone::Neutral)),
        )
        .children(row.age.as_ref().map(|age| meta_text(age.clone())));
    let actions = div().flex().flex_none().items_start().gap_2().children(row.actions.iter().map(
        |(action, label)| {
            text_action(
                stack_restore_action_id(index, label),
                *label,
                press(action_click(on_action, *action)),
            )
        },
    ));
    v_flex()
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
            press(action_click(on_action, StackAction::ToggleRestore(index))),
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
        let line = if sections.restores_loaded {
            copy::STACK_RESTORE_EMPTY
        } else {
            copy::STACK_RESTORE_NOT_LOADED
        };
        return div().child(empty_state(line, None, STACK_RESTORE_EMPTY_SELECTOR));
    }
    v_flex()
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
                press(action_click(on_action, StackAction::ToggleRestoreOverflow)),
            )
        }))
}

pub fn side_body(sections: &StackSections, on_action: &StackHandler) -> Scrollable<Div> {
    scroll_column(STACK_SIDE_COLUMN_ID)
        .debug_selector(|| STACK_TIMELINE_SELECTOR.to_owned())
        .gap_2()
        .p_2()
        .children(sections.inspector.as_ref().map(|inspector| branch_details(inspector, on_action)))
        .children(entry_section(
            copy::STACK_OPERATIONS,
            &sections.operations,
            stack_operation_id,
            stack_operation_action_id,
            on_action,
        ))
        .child(muted_text(copy::STACK_TIMELINE_NOTE))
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
