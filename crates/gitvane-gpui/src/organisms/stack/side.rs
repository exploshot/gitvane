use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FontWeight, SharedString, div};
use gpui_component::scroll::Scrollable;

use super::StackHandler;
use super::common::{entry_section, pill, stack_button};
use crate::atoms::{
    BadgeTone, TooltipExt, action_press, badge, caps_title, meta_text, muted_text, scroll_column,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    STACK_INSPECTOR_CHECKOUT_ID, STACK_INSPECTOR_NAME_ID, STACK_INSPECTOR_OPEN_PR_ID,
    STACK_INSPECTOR_PR_LINE_ID, STACK_INSPECTOR_SELECTOR, STACK_JOIN_GATE_SELECTOR,
    STACK_RESTACK_SUBTREE_ID, STACK_RESTORE_EMPTY_SELECTOR, STACK_RESTORE_OVERFLOW_ID,
    STACK_SUBMIT_SUBTREE_ID, STACK_TIMELINE_SELECTOR, TITLE_ISSUES_ID, stack_clean_up_action_id,
    stack_clean_up_id, stack_inspector_field_id, stack_operation_action_id, stack_operation_id,
    stack_pause_action_id, stack_pause_detail_action_id, stack_pause_detail_id, stack_pause_id,
    stack_restore_action_id, stack_restore_branches_action_id, stack_restore_branches_id,
    stack_restore_id, stack_side_column_id, stack_step_action_id, stack_step_id,
};
use crate::model::{StackAction, StackInspector, StackRestoreRow, StackSections};
use crate::molecules::{TitleLinks, empty_state, inspector_field_row, linked_title};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn inspector_header(
    inspector: &StackInspector,
    pull_request: Option<AnyElement>,
    links: &TitleLinks,
    on_action: &StackHandler,
) -> Div {
    layout::column(layout::COMPACT)
        .child(
            div()
                .id(STACK_INSPECTOR_NAME_ID)
                .min_w_0()
                .line_clamp(theme::STACK_TITLE_MAX_LINES)
                .text_ellipsis()
                .hint(SharedString::from(inspector.title.clone()))
                .type_primary()
                .font_weight(FontWeight::SEMIBOLD)
                .child(linked_title(
                    (TITLE_ISSUES_ID, 0_usize),
                    inspector.title.clone(),
                    &[],
                    Some(links),
                )),
        )
        .child(
            layout::inline(layout::NORMAL)
                .child(meta_text(inspector.branch.clone()).min_w_0().truncate())
                .children(inspector.gate.as_ref().map(|gate| {
                    div().debug_selector(|| STACK_JOIN_GATE_SELECTOR.to_owned()).child(pill(gate))
                })),
        )
        .child(match (pull_request, inspector.open_pull_request) {
            (Some(detail), _) => detail,
            (None, Some(action)) => text_action(
                STACK_INSPECTOR_PR_LINE_ID,
                inspector.pull_request.clone(),
                action_press(on_action, action),
            )
            .self_start()
            .into_any_element(),
            (None, None) => muted_text(inspector.pull_request.clone()).into_any_element(),
        })
}

fn inspector_actions(inspector: &StackInspector, on_action: &StackHandler) -> Div {
    layout::column(layout::NORMAL)
        .child(
            layout::row(layout::NORMAL)
                .children(inspector.checkout.map(|action| {
                    stack_button(
                        STACK_INSPECTOR_CHECKOUT_ID,
                        copy::STACK_ACTION_CHECKOUT,
                        action_press(on_action, action),
                    )
                }))
                .children(inspector.open_pull_request.map(|action| {
                    stack_button(
                        STACK_INSPECTOR_OPEN_PR_ID,
                        copy::STACK_ACTION_OPEN_PR,
                        action_press(on_action, action),
                    )
                })),
        )
        .child(
            stack_button(
                STACK_RESTACK_SUBTREE_ID,
                copy::STACK_ACTION_RESTACK_SUBTREE,
                action_press(on_action, StackAction::PreviewSubtree),
            )
            .w_full(),
        )
        .child(
            stack_button(
                STACK_SUBMIT_SUBTREE_ID,
                copy::STACK_ACTION_SUBMIT_SUBTREE,
                action_press(on_action, StackAction::SubmitSubtree),
            )
            .w_full(),
        )
}

fn branch_details(
    inspector: &StackInspector,
    pull_request: Option<AnyElement>,
    links: &TitleLinks,
    on_action: &StackHandler,
) -> Div {
    layout::column(layout::NORMAL)
        .debug_selector(|| STACK_INSPECTOR_SELECTOR.to_owned())
        .child(inspector_header(inspector, pull_request, links, on_action))
        .children(inspector.fields.iter().map(|field| {
            let id = stack_inspector_field_id(&field.label.to_lowercase().replace(' ', "-"));
            inspector_field_row(field.label, field.value.clone(), None).debug_selector(move || id)
        }))
        .child(inspector_actions(inspector, on_action))
}

fn restore_row(index: usize, row: &StackRestoreRow, on_action: &StackHandler) -> Div {
    let selector = stack_restore_id(index);
    let summary = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            layout::inline(layout::NORMAL)
                .flex_wrap()
                .type_primary()
                .child(div().min_w_0().child(SharedString::from(row.label.clone())))
                .child(badge(row.count.clone(), BadgeTone::Neutral)),
        )
        .children(row.age.as_ref().map(|age| meta_text(age.clone())));
    let actions = layout::row(layout::NORMAL).flex_none().items_start().children(
        row.actions.iter().map(|(action, label)| {
            text_action(
                stack_restore_action_id(index, label),
                *label,
                action_press(on_action, *action),
            )
        }),
    );
    layout::column(layout::COMPACT)
        .child(
            layout::row(layout::NORMAL)
                .debug_selector(move || selector.clone())
                .items_start()
                .justify_between()
                .child(summary)
                .child(actions),
        )
        .child(text_action(
            stack_restore_branches_action_id(index, copy::STACK_RESTORE_BRANCHES_SLUG),
            row.disclosure.clone(),
            action_press(on_action, StackAction::ToggleRestore(index)),
        ))
        .children(row.expanded.then(|| {
            v_flex()
                .debug_selector(move || stack_restore_branches_id(index))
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
    layout::column(layout::NORMAL)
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
                action_press(on_action, StackAction::ToggleRestoreOverflow),
            )
        }))
}

pub fn side_body(
    sections: &StackSections,
    pull_request: Option<AnyElement>,
    links: &TitleLinks,
    on_action: &StackHandler,
) -> Scrollable<Div> {
    let branch = sections.inspector.as_ref().map(|inspector| inspector.branch.as_str());
    scroll_column(stack_side_column_id(branch))
        .debug_selector(|| STACK_TIMELINE_SELECTOR.to_owned())
        .gap_2()
        .p_2()
        .children(
            sections
                .inspector
                .as_ref()
                .map(|inspector| branch_details(inspector, pull_request, links, on_action)),
        )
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
