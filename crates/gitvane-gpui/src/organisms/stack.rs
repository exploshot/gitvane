use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, FontWeight, SharedString, Stateful, Window, div, px, rgb,
};

use crate::atoms::{
    ActionHandler, BadgeTone, IconName, IconSize, SurfaceVariant, action_button, action_click,
    badge, compact_tab, icon_sized, lane_canvas, meta_text, muted_text, pressable, section_title,
    surface, text_action,
};
use crate::copy;
use crate::element_ids::{
    STACK_APPLY_ID, STACK_CENTRE_COLUMN_ID, STACK_CENTRE_SELECTOR, STACK_CHECK_UPSTREAM_ID,
    STACK_CONFIRMATION, STACK_CONTINUE_SCAN_ID, STACK_CREATE_ID, STACK_DISCARD_ID,
    STACK_DISMISS_UPSTREAM_ID, STACK_EMPTY_CREATE_ID, STACK_EMPTY_IMPORT_ID, STACK_EMPTY_SELECTOR,
    STACK_FORM_CANCEL_ID, STACK_FORM_SELECTOR, STACK_FORM_SUBMIT_ID, STACK_INITIAL_SELECT_ID,
    STACK_INSPECTOR_SELECTOR, STACK_MERGE_MATCHED_SELECTOR, STACK_MERGE_SUMMARY_SELECTOR,
    STACK_MERGE_UNMATCHED_SELECTOR, STACK_NEXT_STEPS_SELECTOR, STACK_PANEL_SELECTOR,
    STACK_PREVIEW_COLLAPSES_SELECTOR, STACK_PREVIEW_GRAPH_SELECTOR, STACK_PREVIEW_GRID_SELECTOR,
    STACK_PREVIEW_ID, STACK_PREVIEW_SUBMISSION_ID, STACK_PREVIEW_SUMMARY_SELECTOR,
    STACK_PROVENANCE_SELECTOR, STACK_RAIL_COLUMN_ID, STACK_RAIL_SELECTOR, STACK_REFRESH_ID,
    STACK_RENAME_ID, STACK_REPARENT_ID, STACK_RESTACK_SUBTREE_ID, STACK_RESTORE_EMPTY_SELECTOR,
    STACK_RESTORE_OVERFLOW_ID, STACK_SIDE_COLUMN_ID, STACK_SUBMISSION_ACTIONS_SELECTOR,
    STACK_SUBMISSION_GRID_SELECTOR, STACK_SUBMISSION_PROJECTION_SELECTOR, STACK_SUBMIT_ID,
    STACK_SUBMIT_SUBTREE_ID, STACK_SUBTITLE_SELECTOR, STACK_SUMMARY_SELECTOR, STACK_TABLE_SELECTOR,
    STACK_TIMELINE_SELECTOR, STACK_TITLE_SELECTOR, STACK_TRUNK_ROW_SELECTOR, STACK_TRUNK_SELECT_ID,
    STACK_UNAVAILABLE_SELECTOR, STACK_UPDATED_SELECTOR, STACK_UPSTREAM_SELECTOR,
    STACK_UPSTREAM_STACK_ID, STACK_WALK_NEXT_ID, STACK_WALK_POSITION_SELECTOR,
    STACK_WALK_PREVIOUS_ID, stack_branch_action_id, stack_branch_id, stack_candidate_action_id,
    stack_candidate_chip_id, stack_candidate_id, stack_chip_id, stack_clean_up_action_id,
    stack_clean_up_id, stack_commit_action_id, stack_commit_id, stack_import_action_id,
    stack_import_id, stack_import_review_action_id, stack_import_review_id,
    stack_inspector_field_id, stack_mode_id, stack_operation_action_id, stack_operation_id,
    stack_pause_action_id, stack_pause_detail_action_id, stack_pause_detail_id, stack_pause_id,
    stack_rejected_action_id, stack_rejected_id, stack_restore_action_id,
    stack_restore_branches_action_id, stack_restore_branches_id, stack_restore_id,
    stack_step_action_id, stack_step_id, stack_table_cell_id, stack_table_row_id,
};
use crate::model::{
    ManagementConfirmation, StackAction, StackBody, StackBranchRow, StackCandidateRow, StackCard,
    StackChip, StackEmpty, StackEntry, StackField, StackFormKind, StackInspector, StackMode,
    StackModeTab, StackPreviewGraph, StackRestoreRow, StackSections, StackSelect, StackTableRow,
    StackTitle, StackTrunkRow, StackUpstreamNotice,
};
use crate::molecules::{
    SelectState, action_row, action_row_with_label, empty_state, grow_cell, identified_branch_chip,
    inspector_field_row, name_column, select_row, stack_card, stack_grid,
};
use crate::organisms::discard_confirmation;
use crate::theme;

pub type StackHandler = ActionHandler<StackAction>;

pub struct StackFormView {
    pub kind: StackFormKind,
    pub subject: Option<String>,
    pub inputs: Vec<Stateful<Div>>,
    pub selects: Vec<StackSelect>,
}

fn stack_select(select: StackSelect, on_action: &StackHandler) -> Div {
    let field = select.field;
    let (selector, label) = match field {
        StackField::Trunk => (STACK_TRUNK_SELECT_ID, copy::STACK_TRUNK_LABEL),
        StackField::Initial | StackField::Name => {
            (STACK_INITIAL_SELECT_ID, copy::STACK_INITIAL_LABEL)
        }
    };
    let enabled = !select.choices.is_empty();
    select_row(
        selector,
        label,
        select.value,
        SelectState { open: select.open, enabled },
        move |open| StackAction::SetSelectOpen(field, open),
        select
            .choices
            .into_iter()
            .enumerate()
            .map(|(index, branch)| (branch, StackAction::ChooseBranch(field, index)))
            .collect(),
        on_action,
    )
}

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
                false,
            )
        }),
    ))
}

fn candidate_chain(index: usize, branches: &[String]) -> AnyElement {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap_1()
        .children(branches.iter().enumerate().flat_map(|(position, branch)| {
            let separator = (position > 0).then(|| {
                icon_sized(IconName::ChevronRight, IconSize::Tiny, theme::palette().text_muted)
                    .into_any_element()
            });
            separator.into_iter().chain(std::iter::once(
                identified_branch_chip(stack_candidate_chip_id(index, position), branch.clone())
                    .into_any_element(),
            ))
        }))
        .into_any_element()
}

fn candidate_section(rows: &[StackCandidateRow], on_action: &StackHandler) -> Option<Div> {
    if rows.is_empty() {
        return None;
    }
    Some(div().flex().flex_col().gap_1().child(section_title(copy::STACK_CANDIDATES)).children(
        rows.iter().enumerate().map(|(index, row)| {
            action_row_with_label(
                stack_candidate_id(index),
                candidate_chain(index, &row.branches),
                &row.detail,
                &row.actions,
                |label| stack_candidate_action_id(index, label),
                on_action,
                false,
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
                        .child(
                            div()
                                .debug_selector({
                                    let id = stack_branch_id(index);
                                    move || id
                                })
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_3()
                                .text_sm()
                                .child(name_column().truncate().child(row.label.clone()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .children(row.detail.clone().map(muted_text)),
                                )
                                .children(row.actions.iter().map(|(action, label)| {
                                    let id = stack_branch_action_id(index, label);
                                    let selector = id.to_string();
                                    div().debug_selector(move || selector).child(text_action(
                                        id,
                                        *label,
                                        true,
                                        action_click(on_action, *action),
                                    ))
                                })),
                        ),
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

fn lines_block(selector: &'static str, lines: &[String]) -> Option<Div> {
    (!lines.is_empty()).then(|| {
        div()
            .debug_selector(move || selector.to_owned())
            .flex()
            .flex_col()
            .children(lines.iter().map(|line| muted_text(line.clone())))
    })
}
fn graph_block(graphs: &[StackPreviewGraph]) -> Option<Div> {
    (!graphs.is_empty()).then(|| {
        div()
            .debug_selector(|| STACK_PREVIEW_GRAPH_SELECTOR.to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .child(section_title(copy::STACK_GRAPH_TITLE))
            .children(graphs.iter().map(|graph| {
                div().flex().flex_col().gap_1().child(muted_text(graph.heading)).children(
                    graph.rows.iter().map(|row| {
                        div()
                            .flex()
                            .pl(px(row.depth as f32 * theme::STACK_GRAPH_INDENT_PX))
                            .child(badge(row.label.clone(), row.tone))
                    }),
                )
            }))
            .child(muted_text(copy::STACK_GRAPH_UNRESOLVED_LEGEND))
            .child(muted_text(copy::STACK_GRAPH_JOIN_LEGEND))
    })
}

fn titled(title: &'static str, body: Option<Div>) -> Option<Div> {
    body.map(|grid| div().flex().flex_col().gap_1().child(section_title(title)).child(grid))
}

fn preview_section(sections: &StackSections) -> Option<Div> {
    let grid = stack_grid(STACK_PREVIEW_GRID_SELECTOR, &sections.preview)?;
    let steps = div()
        .debug_selector(|| STACK_NEXT_STEPS_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .child(section_title(copy::STACK_NEXT_STEPS_TITLE))
        .children(match sections.next_steps.is_empty() {
            true => vec![muted_text(copy::STACK_NEXT_STEPS_NONE)],
            false => sections.next_steps.iter().map(|step| muted_text(step.clone())).collect(),
        });
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section_title(copy::STACK_PREVIEW_TITLE))
            .child(
                div()
                    .debug_selector(|| STACK_PREVIEW_SUMMARY_SELECTOR.to_owned())
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(
                        sections
                            .preview_summary
                            .iter()
                            .map(|chip| badge(chip.label.clone(), chip.tone)),
                    ),
            )
            .children(graph_block(&sections.preview_graphs))
            .child(grid)
            .children(lines_block(STACK_PREVIEW_COLLAPSES_SELECTOR, &sections.preview_collapses))
            .child(steps),
    )
}

fn scroll_column(id: &'static str, selector: &'static str) -> Stateful<Div> {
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

fn stack_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    action_button(id, label, enabled, on_click).debug_selector(move || id.to_owned())
}

fn stack_text_action(
    id: &'static str,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    text_action(id, label, enabled, on_click).debug_selector(move || id.to_owned())
}

fn stack_rail(cards: &[StackCard], on_action: &StackHandler) -> Stateful<Div> {
    scroll_column(STACK_RAIL_COLUMN_ID, STACK_RAIL_SELECTOR)
        .flex_none()
        .w(px(theme::STACK_RAIL_WIDTH_PX))
        .child(section_title(copy::STACK_RAIL_TITLE))
        .children(cards.iter().enumerate().map(|(index, card)| stack_card(index, card, on_action)))
}

fn pill(chip: &StackChip) -> Div {
    badge(chip.label.clone(), chip.tone)
}

fn mode_tabs(tabs: &[StackModeTab], on_action: &StackHandler) -> Div {
    div().flex().items_center().gap_1().children(tabs.iter().enumerate().map(|(index, tab)| {
        let id = stack_mode_id(index);
        div().debug_selector(move || id.clone()).child(pressable(
            compact_tab(div().child(tab.mode.label()), tab.selected),
            stack_mode_id(index),
            true,
            action_click(on_action, StackAction::SetMode(tab.mode)),
        ))
    }))
}

fn title_block(title: &StackTitle, on_action: &StackHandler) -> Div {
    div()
        .debug_selector(|| STACK_TITLE_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(section_title(title.name.clone()))
                .child(
                    div()
                        .debug_selector(|| STACK_PROVENANCE_SELECTOR.to_owned())
                        .child(pill(&title.provenance)),
                )
                .child(pill(&title.shape))
                .child(mode_tabs(&title.modes, on_action)),
        )
        .child(
            div()
                .debug_selector(|| STACK_SUBTITLE_SELECTOR.to_owned())
                .child(muted_text(title.subtitle.clone())),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .debug_selector(|| STACK_SUMMARY_SELECTOR.to_owned())
                        .flex()
                        .items_center()
                        .gap_1()
                        .children(title.summary.iter().map(pill)),
                )
                .child(
                    div()
                        .debug_selector(|| STACK_UPDATED_SELECTOR.to_owned())
                        .child(muted_text(title.updated.clone())),
                ),
        )
}

fn cell(width_px: f32) -> Div {
    div().flex_none().w(px(width_px)).truncate()
}

fn table_header() -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .child(cell(theme::STACK_NUMBER_COLUMN_PX).child(muted_text(copy::STACK_COLUMN_NUMBER)))
        .child(cell(theme::GRAPH_RAIL_WIDTH_PX).child(muted_text(copy::STACK_COLUMN_LANE)))
        .child(grow_cell().child(muted_text(copy::STACK_COLUMN_BRANCH)))
        .child(cell(theme::STACK_STATE_COLUMN_PX).child(muted_text(copy::STACK_COLUMN_STATE)))
        .child(
            cell(theme::STACK_PULL_REQUEST_COLUMN_PX)
                .child(muted_text(copy::STACK_COLUMN_PULL_REQUEST)),
        )
        .child(grow_cell().child(muted_text(copy::STACK_COLUMN_PARENT_BASE)))
        .child(cell(theme::STACK_TIP_COLUMN_PX).child(muted_text(copy::STACK_COLUMN_TIP)))
        .child(
            cell(theme::STACK_AHEAD_COLUMN_PX).child(muted_text(copy::STACK_COLUMN_AHEAD_BEHIND)),
        )
}

fn table_row(index: usize, row: &StackTableRow, on_action: &StackHandler) -> Div {
    let palette = theme::palette();
    let marked = |column: &'static str, element: Div| {
        let id = stack_table_cell_id(index, column);
        element.debug_selector(move || id)
    };
    let body = div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .text_sm()
        .when(row.paused, |element| element.bg(palette.running_bg.rgba()))
        .when(row.focused, |element| element.bg(palette.accent_bg.rgba()))
        .child(marked("number", cell(theme::STACK_NUMBER_COLUMN_PX)).child(row.number.clone()))
        .child(marked("lane", cell(theme::GRAPH_RAIL_WIDTH_PX)).child(lane_canvas(
            row.rail.clone(),
            theme::GRAPH_RAIL_WIDTH_PX,
            index,
            None,
        )))
        .child(marked("branch", grow_cell()).child(row.branch.clone()))
        .child(marked("state", cell(theme::STACK_STATE_COLUMN_PX)).child(pill(&row.state)))
        .child(
            marked("pr", cell(theme::STACK_PULL_REQUEST_COLUMN_PX)).child(pill(&row.pull_request)),
        )
        .child(marked("parent", grow_cell()).child(muted_text(row.parent_base.clone())))
        .child(
            marked("tip", cell(theme::STACK_TIP_COLUMN_PX))
                .children(row.tip.clone().map(muted_text)),
        )
        .child(
            marked("ahead", cell(theme::STACK_AHEAD_COLUMN_PX))
                .children(row.ahead_behind.clone().map(muted_text)),
        );
    let selector = stack_table_row_id(index);
    div().debug_selector(move || selector).child(pressable(
        body,
        stack_table_row_id(index),
        true,
        action_click(on_action, row.select),
    ))
}

fn trunk_row(trunk: &StackTrunkRow, index: usize) -> Div {
    div()
        .debug_selector(|| STACK_TRUNK_ROW_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .text_sm()
        .child(cell(theme::STACK_NUMBER_COLUMN_PX))
        .child(cell(theme::GRAPH_RAIL_WIDTH_PX).child(lane_canvas(
            trunk.rail.clone(),
            theme::GRAPH_RAIL_WIDTH_PX,
            index,
            None,
        )))
        .child(grow_cell().child(trunk.branch.clone()))
}

fn branch_table(
    rows: &[StackTableRow],
    trunk: Option<&StackTrunkRow>,
    on_action: &StackHandler,
) -> Option<Div> {
    if rows.is_empty() {
        return None;
    }
    Some(
        div()
            .debug_selector(|| STACK_TABLE_SELECTOR.to_owned())
            .flex()
            .flex_col()
            .child(section_title(copy::STACK_BRANCHES_TITLE))
            .child(table_header())
            .children(rows.iter().enumerate().map(|(index, row)| table_row(index, row, on_action)))
            .children(trunk.map(|trunk| trunk_row(trunk, rows.len()))),
    )
}

fn inspector_panel(inspector: &StackInspector, on_action: &StackHandler) -> Div {
    surface(SurfaceVariant::Standard)
        .debug_selector(|| STACK_INSPECTOR_SELECTOR.to_owned())
        .gap_2()
        .child(section_title(copy::STACK_DETAILS_TITLE))
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(inspector.branch.clone()))
        .children(inspector.fields.iter().map(|field| {
            let id = stack_inspector_field_id(&field.label.to_lowercase().replace(' ', "-"));
            inspector_field_row(field.label, field.value.clone(), None).debug_selector(move || id)
        }))
        .child(stack_button(
            STACK_RESTACK_SUBTREE_ID,
            copy::STACK_ACTION_RESTACK_SUBTREE,
            true,
            action_click(on_action, StackAction::PreviewSubtree),
        ))
        .child(stack_button(
            STACK_SUBMIT_SUBTREE_ID,
            copy::STACK_ACTION_SUBMIT_SUBTREE,
            true,
            action_click(on_action, StackAction::SubmitSubtree),
        ))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(stack_text_action(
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
                .child(stack_text_action(
                    STACK_WALK_NEXT_ID,
                    copy::STACK_WALK_NEXT,
                    inspector.can_next,
                    action_click(on_action, StackAction::WalkNext),
                )),
        )
}

const PREVIEW_ACTIONS: [(&str, &str, StackAction); 3] = [
    (STACK_PREVIEW_ID, copy::STACK_ACTION_PREVIEW, StackAction::Preview),
    (
        STACK_PREVIEW_SUBMISSION_ID,
        copy::STACK_ACTION_PREVIEW_SUBMISSION,
        StackAction::PreviewSubmission,
    ),
    (STACK_CHECK_UPSTREAM_ID, copy::STACK_ACTION_CHECK_UPSTREAM, StackAction::CheckUpstream),
];

fn restack_actions(sections: &StackSections, on_action: &StackHandler) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .children(sections.can_preview.then_some(PREVIEW_ACTIONS).into_iter().flatten().map(
            |(id, label, action)| stack_button(id, label, true, action_click(on_action, action)),
        ))
        .children(sections.can_submit.then(|| {
            stack_button(
                STACK_SUBMIT_ID,
                copy::STACK_ACTION_SUBMIT,
                true,
                action_click(on_action, StackAction::Submit),
            )
        }))
        .children(sections.can_apply.then(|| {
            stack_button(
                STACK_APPLY_ID,
                copy::STACK_ACTION_APPLY,
                true,
                action_click(on_action, StackAction::Apply),
            )
        }))
        .children((sections.can_apply || sections.can_submit).then(|| {
            action_button(
                STACK_DISCARD_ID,
                copy::STACK_ACTION_DISCARD,
                true,
                action_click(on_action, StackAction::DiscardPreview),
            )
        }))
}

fn upstream_banner(notice: &StackUpstreamNotice, on_action: &StackHandler) -> Div {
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
                    stack_text_action(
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
                .child(stack_text_action(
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

fn empty_block(empty: &StackEmpty, on_action: &StackHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(empty_state(empty.title, Some(empty.detail), STACK_EMPTY_SELECTOR))
        .child(
            div()
                .flex()
                .gap_2()
                .child(stack_button(
                    STACK_EMPTY_CREATE_ID,
                    copy::STACK_ACTION_CREATE,
                    true,
                    action_click(on_action, StackAction::OpenCreate),
                ))
                .children(empty.can_import.then(|| {
                    stack_button(
                        STACK_EMPTY_IMPORT_ID,
                        copy::STACK_ACTION_IMPORT_STACK,
                        true,
                        action_click(on_action, StackAction::OpenImport),
                    )
                })),
        )
}

fn centre_column(sections: &StackSections, on_action: &StackHandler) -> Stateful<Div> {
    let table = !matches!(sections.mode, StackMode::Tree);
    let lanes = !matches!(sections.mode, StackMode::Native);
    scroll_column(STACK_CENTRE_COLUMN_ID, STACK_CENTRE_SELECTOR)
        .flex_1()
        .min_w_0()
        .children(sections.stacks.is_empty().then(|| empty_block(&sections.empty, on_action)))
        .children(sections.title.as_ref().map(|title| title_block(title, on_action)))
        .children(sections.title.as_ref().map(|_| restack_actions(sections, on_action)))
        .children(sections.upstream.as_ref().map(|notice| upstream_banner(notice, on_action)))
        .children(
            table
                .then(|| branch_table(&sections.table, sections.trunk.as_ref(), on_action))
                .flatten(),
        )
        .children(lanes.then(|| branch_section(&sections.branches, on_action)).flatten())
        .children(preview_section(sections))
        .children(titled(
            copy::STACK_SUBMISSION_TITLE,
            stack_grid(STACK_SUBMISSION_GRID_SELECTOR, &sections.submission),
        ))
        .children(titled(
            copy::STACK_PROJECTION_TITLE,
            lines_block(STACK_SUBMISSION_PROJECTION_SELECTOR, &sections.submission_projection),
        ))
        .children(titled(
            copy::STACK_PROVIDER_ACTIONS_TITLE,
            lines_block(STACK_SUBMISSION_ACTIONS_SELECTOR, &sections.submission_actions),
        ))
        .children(candidate_section(&sections.candidates, on_action))
        .children(section(
            copy::STACK_IMPORTS,
            &sections.imports,
            stack_import_id,
            stack_import_action_id,
            on_action,
        ))
        .children(section(
            copy::STACK_IMPORT_REVIEW,
            &sections.import_review,
            stack_import_review_id,
            stack_import_review_action_id,
            on_action,
        ))
        .children(section(
            copy::STACK_REJECTED,
            &sections.rejected,
            stack_rejected_id,
            stack_rejected_action_id,
            on_action,
        ))
}

fn side_column(sections: &StackSections, on_action: &StackHandler) -> Stateful<Div> {
    scroll_column(STACK_SIDE_COLUMN_ID, STACK_TIMELINE_SELECTOR)
        .flex_none()
        .w(px(theme::STACK_INSPECTOR_WIDTH_PX))
        .children(
            sections.inspector.as_ref().map(|inspector| inspector_panel(inspector, on_action)),
        )
        .child(section_title(copy::STACK_TIMELINE_TITLE))
        .children(section(
            copy::STACK_OPERATIONS,
            &sections.operations,
            stack_operation_id,
            stack_operation_action_id,
            on_action,
        ))
        .children(section(
            copy::STACK_PAUSES,
            &sections.pauses,
            stack_pause_id,
            stack_pause_action_id,
            on_action,
        ))
        .children(section(
            copy::STACK_PAUSE_DETAIL,
            &sections.pause_detail,
            stack_pause_detail_id,
            stack_pause_detail_action_id,
            on_action,
        ))
        .children(section(
            copy::STACK_STEPS,
            &sections.steps,
            stack_step_id,
            stack_step_action_id,
            on_action,
        ))
        .children(section(
            copy::STACK_CLEAN_UP_SECTION,
            &sections.clean_up,
            stack_clean_up_id,
            stack_clean_up_action_id,
            on_action,
        ))
        .child(restore_section(sections, on_action))
}

fn restore_section(sections: &StackSections, on_action: &StackHandler) -> Div {
    let body = if sections.restore_points.is_empty() {
        div().child(empty_state(copy::STACK_RESTORE_EMPTY, None, STACK_RESTORE_EMPTY_SELECTOR))
    } else {
        div()
            .flex()
            .flex_col()
            .gap_1()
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
    };
    div().flex().flex_col().gap_1().child(section_title(copy::STACK_RESTORE_POINTS)).child(body)
}

fn restore_row(index: usize, row: &StackRestoreRow, on_action: &StackHandler) -> Div {
    let selector = stack_restore_id(index);
    let header = div()
        .debug_selector(move || selector.clone())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .text_sm()
        .child(div().min_w_0().child(SharedString::from(row.label.clone())))
        .child(badge(row.count.clone(), BadgeTone::Neutral))
        .children(row.age.as_ref().map(|age| muted_text(age.clone())))
        .children(row.actions.iter().map(|(action, label)| {
            text_action(
                stack_restore_action_id(index, label),
                *label,
                true,
                action_click(on_action, *action),
            )
        }));
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(header)
        .children(row.pills.iter().map(|chip| {
            div()
                .min_w_0()
                .text_xs()
                .text_color(rgb(chip.tone.color()))
                .child(SharedString::from(chip.label.clone()))
        }))
        .child(meta_text(row.operation.clone()).min_w_0())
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

fn body_content(body: &StackBody, on_action: &StackHandler) -> Div {
    match body {
        StackBody::Idle => div(),
        StackBody::Unavailable(_) => div().child(empty_state(
            copy::STACK_EMPTY_TITLE,
            Some(copy::STACK_REPOSITORY_UNAVAILABLE),
            STACK_UNAVAILABLE_SELECTOR,
        )),
        StackBody::Sections(sections) => div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(stack_rail(&sections.stacks, on_action))
            .child(centre_column(sections, on_action))
            .child(side_column(sections, on_action)),
    }
}

fn stack_form(view: StackFormView, on_action: &StackHandler) -> Div {
    let StackFormView { kind: form, subject, inputs, selects } = view;
    let submit = form.submit();
    div()
        .debug_selector(|| STACK_FORM_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(form.title()))
        .children(subject.map(muted_text))
        .children(selects.into_iter().map(|select| stack_select(select, on_action)))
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
        )
}

pub fn stack_panel(
    body: &StackBody,
    form: Option<StackFormView>,
    can_rename: bool,
    confirmation: Option<ManagementConfirmation>,
    on_action: &StackHandler,
) -> Div {
    div()
        .debug_selector(|| STACK_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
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
                            stack_text_action(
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
                        .child(stack_text_action(
                            STACK_REFRESH_ID,
                            copy::STACK_REFRESH,
                            true,
                            action_click(on_action, StackAction::Refresh),
                        )),
                ),
        )
        .children(form.map(|view| stack_form(view, on_action)))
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
