use super::{ModalSections, ModalShell, discard_confirmation, modal_confirmation, modal_shell};
use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FocusHandle, KeyDownEvent, ScrollHandle,
    SharedString, Stateful, Window, div, px, rgb,
};
use shared_types::RebaseAction;
use std::rc::Rc;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconButtonKind, IconName, ScrollRegion, TextInput,
    action_click, badge, button, edit_action, icon_button, muted_text, press, press_if, pressable,
    scrollbar_frame, secondary_button, section_title, text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    CONFLICT_ANCESTOR_TOGGLE_ID, CONFLICT_CASE_SELECTOR, CONFLICT_HUNK_LIST_ID,
    CONFLICT_LINE_PICKER_ID, CONFLICT_NEXT_HUNK_ID, CONFLICT_NEXT_OPEN_ID, CONFLICT_OURS_ID,
    CONFLICT_OVERVIEW_LIST_ID, CONFLICT_OVERVIEW_SELECTOR, CONFLICT_PANE_ANCESTOR_SLUG,
    CONFLICT_PANE_BOTH_OURS_SLUG, CONFLICT_PANE_BOTH_THEIRS_SLUG, CONFLICT_PANE_NEITHER_SLUG,
    CONFLICT_PANE_OURS_SLUG, CONFLICT_PANE_RESULT_SLUG, CONFLICT_PANE_THEIRS_SLUG,
    CONFLICT_PREVIOUS_HUNK_ID, CONFLICT_REDO_ID, CONFLICT_THEIRS_ID, CONFLICT_UNDO_ID,
    CONFLICTS_CLOSE_ID, CONFLICTS_EMPTY_SELECTOR, CONFLICTS_LEAVE_MODAL_SELECTOR,
    CONFLICTS_PANEL_SELECTOR, CONFLICTS_SUBMIT_ID, INTEGRATION_CANCEL_ID, INTEGRATION_COMMITS_ID,
    INTEGRATION_CONFIRM_ID, INTEGRATION_DIALOG_SELECTOR, INTEGRATION_MORE_ID, OPERATION_ABORT_SLUG,
    OPERATION_CONFLICTS_SLUG, OPERATION_CONTINUE_SLUG, OPERATION_FORGET_SLUG, OPERATION_SKIP_SLUG,
    OPERATIONS_BAR_SELECTOR, REBASE_ABORT_CONFIRMATION, REBASE_APPLY_ID, REBASE_BUILD_ID,
    REBASE_CANCEL_ID, REBASE_HEAD_ID, REBASE_KEEP_ID, REBASE_NEXT_ID, REBASE_PANEL_SELECTOR,
    REBASE_PREVIEW_SELECTOR, REBASE_PREVIOUS_ID, REBASE_REPLACE_ID, REBASE_REPLACEMENT_SELECTOR,
    REBASE_UPSTREAM_ID, RECOVERIES_PANEL_SELECTOR, SCROLL_FRAME_SUFFIX,
    SEQUENCE_ABORT_CONFIRMATION, SESSIONS_PANEL_SELECTOR, UNDO_CONFIRMATION, UNDO_INTEGRATION_ID,
    UNDO_PANEL_SELECTOR, conflict_file_id, conflict_hunk_id, conflict_hunk_line_id,
    conflict_overview_tick_id, conflict_pane_id, integration_choice_id, operation_button_id,
    recovery_abort_id, recovery_close_id, recovery_continue_id, session_resume_id,
};
use crate::model::{
    BoundsField, ConflictCase, ConflictFile, ConflictSide, ConflictsModel, ConsequenceView,
    HunkPick, HunkState, IntegrationDialog, LineSelection, ManagementConfirmation, OperationAction,
    OperationKind, PageMove, RebaseDraft, RebaseTyped, RecoveryRow, RepositoryData, ResultEditor,
    SessionRow, StepMove, UndoOffer, integration_commits_line, integration_label, integration_slug,
    short_oid,
};
use crate::molecules::{
    HunkStep, HunkStepper, RebaseStepHandlers, conflict_editor_pane, conflict_file_row,
    conflict_pane, empty_state, file_row_fill, hunk_stepper, labeled_input, muted_row, panel_frame,
    panel_header, rebase_preview_row, rebase_step_row, recovery_row,
};
use crate::theme;
use gpui_base::v_flex;

const ACTIVE_BUTTONS: [(&str, &str, OperationAction); 5] = [
    (OPERATION_FORGET_SLUG, copy::OPS_FORGET, OperationAction::Forget),
    (OPERATION_CONFLICTS_SLUG, copy::OPS_CONFLICTS, OperationAction::Conflicts),
    (OPERATION_CONTINUE_SLUG, copy::OPS_CONTINUE, OperationAction::Continue),
    (OPERATION_SKIP_SLUG, copy::OPS_SKIP, OperationAction::Skip),
    (OPERATION_ABORT_SLUG, copy::OPS_ABORT, OperationAction::Abort),
];

pub fn sequence_abort(kind: OperationKind, on_action: &ActionHandler<OperationAction>) -> Div {
    discard_confirmation(
        SEQUENCE_ABORT_CONFIRMATION,
        copy::SEQUENCE_ABORT_TITLE,
        kind.job_label(),
        copy::SEQUENCE_ABORT_WARNING,
        copy::REBASE_ABORT_CONFIRM,
        Box::new(action_click(on_action, OperationAction::ConfirmAbort)),
        Box::new(action_click(on_action, OperationAction::CancelAbort)),
    )
}

pub fn operations_toolbar(
    data: &RepositoryData,
    on_action: &ActionHandler<OperationAction>,
) -> Div {
    div()
        .debug_selector(|| OPERATIONS_BAR_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_1()
        .children(ACTIVE_BUTTONS.into_iter().filter(|(_, _, action)| data.offers(*action)).map(
            |(slug, label, action)| {
                div().debug_selector(|| operation_button_id(slug).to_string()).child(
                    secondary_button(
                        operation_button_id(slug),
                        label,
                        action_click(on_action, action),
                    ),
                )
            },
        ))
}

pub fn integration_dialog(
    dialog: &IntegrationDialog,
    on_action: &ActionHandler<OperationAction>,
) -> Div {
    let counts = dialog.candidate().map(integration_commits_line);
    panel_frame(INTEGRATION_DIALOG_SELECTOR)
        .child(panel_header(copy::INTEGRATION_TITLE))
        .child(muted_text(SharedString::from(dialog.source_ref().to_owned())))
        .children(counts.map(|line| muted_text(SharedString::from(line))))
        .children(dialog.options().into_iter().map(|option| {
            let slug = integration_slug(option.operation);
            let chosen = dialog.chosen() == Some(option.operation);
            let reason = dialog.disabled_reason(option.operation);
            layout::inline(layout::LOOSE)
                .child(text_action(
                    integration_choice_id(slug),
                    if chosen {
                        copy::marked(copy::MARK_DONE, integration_label(option.operation))
                    } else {
                        integration_label(option.operation).to_owned()
                    },
                    press_if(
                        option.enabled,
                        action_click(
                            on_action,
                            OperationAction::ChooseIntegration(option.operation),
                        ),
                    ),
                ))
                .children(reason.map(|line| muted_text(SharedString::from(line))))
        }))
        .child(moved_commits(dialog, on_action))
        .child(
            layout::row(layout::LOOSE)
                .child(button(
                    ButtonKind::Secondary,
                    INTEGRATION_CONFIRM_ID,
                    copy::OPS_CONFIRM,
                    press_if(
                        dialog.chosen().is_some(),
                        action_click(on_action, OperationAction::ConfirmIntegration),
                    ),
                ))
                .child(text_action(
                    INTEGRATION_CANCEL_ID,
                    copy::CANCEL,
                    press(action_click(on_action, OperationAction::CloseIntegration)),
                )),
        )
}
fn moved_commits(dialog: &IntegrationDialog, on_action: &ActionHandler<OperationAction>) -> Div {
    let remaining = dialog.remaining_commits();
    layout::column(layout::COMPACT)
        .child(
            gpui_base::v_flex()
                .max_h(px(theme::INTEGRATION_COMMITS_MAX_HEIGHT_PX))
                .scroll_y_fit(INTEGRATION_COMMITS_ID)
                .children(
                    dialog
                        .moved_commits()
                        .iter()
                        .map(|oid| muted_text(SharedString::from(short_oid(oid)))),
                ),
        )
        .children((remaining > 0).then(|| {
            text_action(
                INTEGRATION_MORE_ID,
                SharedString::from(copy::integration_more(remaining)),
                press(action_click(on_action, OperationAction::MoreCommits)),
            )
        }))
}

fn recovery_panel(selector: &'static str, title: &'static str, rows: Vec<Div>) -> Div {
    panel_frame(selector).child(section_title(title)).children(rows)
}
pub fn recovered_sessions(rows: &[SessionRow], on_action: &ActionHandler<OperationAction>) -> Div {
    recovery_panel(
        SESSIONS_PANEL_SELECTOR,
        copy::SESSIONS_TITLE,
        rows.iter()
            .map(|row| {
                let control = if row.resumable {
                    text_action(
                        session_resume_id(row.index),
                        copy::RESUME,
                        press(action_click(on_action, OperationAction::Resume(row.index))),
                    )
                    .into_any_element()
                } else {
                    muted_text(copy::SESSION_UNAVAILABLE).into_any_element()
                };
                recovery_row(SharedString::from(row.label.clone()), vec![control])
            })
            .collect(),
    )
}

fn case_copy(case: ConflictCase) -> (&'static str, &'static str, BadgeTone) {
    match case {
        ConflictCase::BothModified => (
            copy::CONFLICT_CASE_BOTH_MODIFIED,
            copy::CONFLICT_DETAIL_BOTH_MODIFIED,
            BadgeTone::Info,
        ),
        ConflictCase::AddAdd => {
            (copy::CONFLICT_CASE_ADD_ADD, copy::CONFLICT_DETAIL_ADD_ADD, BadgeTone::Warning)
        }
        ConflictCase::ModifyDelete => (
            copy::CONFLICT_CASE_MODIFY_DELETE,
            copy::CONFLICT_DETAIL_MODIFY_DELETE,
            BadgeTone::Danger,
        ),
        ConflictCase::DeleteModify => (
            copy::CONFLICT_CASE_DELETE_MODIFY,
            copy::CONFLICT_DETAIL_DELETE_MODIFY,
            BadgeTone::Danger,
        ),
    }
}

fn case_notice(file: &ConflictFile, operation: Option<OperationKind>) -> Div {
    let (label, detail, tone) = case_copy(file.case);
    div()
        .debug_selector(|| CONFLICT_CASE_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_3()
        .child(badge(label, tone))
        .child(muted_text(detail))
        .children(file.ancestor_present.then(|| muted_text(copy::CONFLICT_ANCESTOR_PRESENT)))
        .children(sides_swapped_notice(operation).map(muted_text))
}

fn sides_swapped_notice(operation: Option<OperationKind>) -> Option<&'static str> {
    match operation {
        Some(OperationKind::Rebase) => Some(copy::CONFLICT_REBASE_SIDES_SWAPPED),
        Some(OperationKind::CherryPick) => Some(copy::CONFLICT_CHERRY_PICK_SIDES_SWAPPED),
        _ => None,
    }
}

fn hunk_navigation(file: &ConflictFile, on_action: &ActionHandler<OperationAction>) -> Div {
    let position = file.hunk_position();
    let position_label = match position {
        Some((current, total)) => copy::diff_change_position(current, total),
        None => copy::CONFLICT_WHOLE_FILE.to_owned(),
    };
    hunk_stepper(
        HunkStepper {
            previous: HunkStep { id: CONFLICT_PREVIOUS_HUNK_ID, label: copy::HUNK_PREVIOUS },
            next: HunkStep { id: CONFLICT_NEXT_HUNK_ID, label: copy::HUNK_NEXT },
            position: SharedString::from(position_label),
        },
        (
            press_if(
                position.is_some_and(|(current, _)| current > 1),
                action_click(on_action, OperationAction::PreviousHunk),
            ),
            press_if(
                position.is_some_and(|(current, total)| current < total),
                action_click(on_action, OperationAction::NextHunk),
            ),
        ),
    )
}

fn hunk_state_label(state: HunkState) -> &'static str {
    match state {
        HunkState::Unresolved => copy::CONFLICT_STATE_UNRESOLVED,
        HunkState::Ours => copy::CONFLICT_STATE_OURS,
        HunkState::Theirs => copy::CONFLICT_STATE_THEIRS,
        HunkState::Both => copy::CONFLICT_STATE_BOTH,
        HunkState::Neither => copy::CONFLICT_STATE_NEITHER,
        HunkState::Lines => copy::CONFLICT_STATE_LINES,
        HunkState::Edited => copy::CONFLICT_STATE_EDITED,
    }
}

fn line_picked(selection: Option<&LineSelection>, side: ConflictSide, index: usize) -> bool {
    let Some(selection) = selection else {
        return false;
    };
    let flags = match side {
        ConflictSide::Ours => &selection.ours,
        ConflictSide::Theirs => &selection.theirs,
    };
    flags.get(index).is_some_and(|picked| *picked)
}

fn line_label(text: &str) -> String {
    let trimmed = text.trim_end_matches(['\n', '\r']);
    if trimmed.trim().is_empty() {
        copy::CONFLICT_BLANK_LINE.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn line_toggles(
    hunk: usize,
    side: ConflictSide,
    slug: &'static str,
    lines: &[String],
    selection: Option<&LineSelection>,
    on_action: &ActionHandler<OperationAction>,
) -> Div {
    let shown = lines.len().min(theme::CONFLICT_LINE_PICKER_MAX_LINES);
    v_flex()
        .flex_1()
        .min_w_0()
        .children(lines.iter().take(shown).enumerate().map(|(index, text)| {
            let kind = if line_picked(selection, side, index) {
                ButtonKind::Pressed
            } else {
                ButtonKind::Ghost
            };
            button(
                kind,
                conflict_hunk_line_id(hunk, slug, index),
                SharedString::from(line_label(text)),
                press(action_click(on_action, OperationAction::ToggleHunkLine(hunk, side, index))),
            )
        }))
        .children(
            (lines.len() > shown).then(|| {
                muted_text(SharedString::from(copy::conflict_truncated(lines.len() - shown)))
            }),
        )
}

fn hunk_line_picker(
    editor: &ResultEditor,
    hunk: usize,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<OperationAction>,
) -> Option<Stateful<Div>> {
    let (ours, theirs) = editor.lines(hunk)?;
    let selection = editor.line_selection(hunk);
    let content = layout::row(layout::COMPACT)
        .id(CONFLICT_LINE_PICKER_ID)
        .child(line_toggles(
            hunk,
            ConflictSide::Ours,
            CONFLICT_PANE_OURS_SLUG,
            ours,
            selection,
            on_action,
        ))
        .child(line_toggles(
            hunk,
            ConflictSide::Theirs,
            CONFLICT_PANE_THEIRS_SLUG,
            theirs,
            selection,
            on_action,
        ));
    Some(
        scrollbar_frame(
            (ElementId::from(CONFLICT_LINE_PICKER_ID), SCROLL_FRAME_SUFFIX),
            scroll,
            content,
        )
        .max_h(px(theme::CONFLICT_LINE_PICKER_MAX_HEIGHT_PX)),
    )
}

const HUNK_CHOICES: [(&str, &str, HunkPick); 5] = [
    (CONFLICT_PANE_OURS_SLUG, copy::CONFLICT_HUNK_OURS, HunkPick::Ours),
    (CONFLICT_PANE_THEIRS_SLUG, copy::CONFLICT_HUNK_THEIRS, HunkPick::Theirs),
    (CONFLICT_PANE_BOTH_OURS_SLUG, copy::CONFLICT_TAKE_BOTH_OURS_FIRST, HunkPick::BothOursFirst),
    (
        CONFLICT_PANE_BOTH_THEIRS_SLUG,
        copy::CONFLICT_TAKE_BOTH_THEIRS_FIRST,
        HunkPick::BothTheirsFirst,
    ),
    (CONFLICT_PANE_NEITHER_SLUG, copy::CONFLICT_TAKE_NEITHER, HunkPick::Neither),
];

fn hunk_choice_buttons(
    index: usize,
    on_action: &ActionHandler<OperationAction>,
) -> impl Iterator<Item = Div> + '_ {
    HUNK_CHOICES.iter().map(move |&(slug, label, pick)| {
        text_action(
            conflict_hunk_id(index, slug),
            label,
            press(action_click(on_action, OperationAction::ChooseHunk(index, pick))),
        )
    })
}

fn hunk_rows<'a>(
    editor: &'a ResultEditor,
    cursor: usize,
    scrolls: &'a ConflictScrolls,
    on_action: &'a ActionHandler<OperationAction>,
) -> impl Iterator<Item = Div> + 'a {
    (0..editor.hunks()).filter_map(move |index| {
        let state = editor.hunk_state(index)?;
        let row = layout::inline(layout::LOOSE)
            .when_some(file_row_fill(index == cursor), |row, fill| row.bg(fill.rgba()))
            .child(muted_text(SharedString::from(copy::conflict_hunk_label(
                index,
                hunk_state_label(state),
            ))))
            .children(hunk_choice_buttons(index, on_action));
        Some(if index == cursor {
            match hunk_line_picker(editor, index, &scrolls.lines, on_action) {
                Some(picker) => row.child(picker),
                None => row,
            }
        } else {
            row
        })
    })
}

fn overview_tick_color(state: HunkState) -> u32 {
    let palette = theme::palette();
    match state {
        HunkState::Unresolved => palette.text_faint,
        HunkState::Edited => palette.blue,
        _ => palette.success,
    }
}

fn conflict_overview(
    file: &ConflictFile,
    cursor: usize,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<OperationAction>,
) -> Option<Stateful<Div>> {
    let editor = file.editor.as_ref()?;
    let total = editor.hunks();
    if total == 0 {
        return None;
    }
    let frame_height = theme::CONFLICT_PANES_MIN_HEIGHT_PX;
    let natural_tick = theme::CONFLICT_OVERVIEW_TICK_PX + theme::SPACE_4_PX;
    let fits = (total as f32) * natural_tick <= frame_height;
    let tick_height = if fits {
        theme::CONFLICT_OVERVIEW_TICK_PX
    } else {
        (frame_height / total as f32).max(theme::CONFLICT_OVERVIEW_MIN_TICK_PX)
    };
    let gap = if fits { theme::SPACE_4_PX } else { 0.0 };
    let ticks = v_flex()
        .debug_selector(|| CONFLICT_OVERVIEW_SELECTOR.to_owned())
        .id(CONFLICT_OVERVIEW_LIST_ID)
        .w(px(theme::CONFLICT_OVERVIEW_WIDTH_PX))
        .gap(px(gap))
        .children((0..total).filter_map(|index| {
            let state = editor.hunk_state(index)?;
            let tick = div()
                .h(px(tick_height))
                .rounded(px(theme::RADIUS_SM_PX))
                .bg(rgb(overview_tick_color(state)))
                .when(index == cursor, |tick| {
                    tick.border_2().border_color(rgb(theme::palette().text))
                });
            Some(pressable(
                tick,
                conflict_overview_tick_id(index),
                press(action_click(on_action, OperationAction::SelectHunk(index))),
            ))
        }));
    Some(
        scrollbar_frame(
            (ElementId::from(CONFLICT_OVERVIEW_LIST_ID), SCROLL_FRAME_SUFFIX),
            scroll,
            ticks,
        )
        .max_h(px(frame_height))
        .flex_none(),
    )
}

pub fn paused_rebases(
    rows: &[RecoveryRow],
    confirming: Option<usize>,
    on_action: &ActionHandler<OperationAction>,
) -> Div {
    recovery_panel(
        RECOVERIES_PANEL_SELECTOR,
        copy::RECOVERIES_TITLE,
        rows.iter().map(|row| recovery_block(row, confirming, on_action)).collect(),
    )
}
fn recovery_block(
    row: &RecoveryRow,
    confirming: Option<usize>,
    on_action: &ActionHandler<OperationAction>,
) -> Div {
    let mut controls = vec![
        text_action(
            recovery_continue_id(row.index),
            copy::OPS_CONTINUE,
            press_if(
                row.can_continue,
                action_click(on_action, OperationAction::RecoverContinue(row.index)),
            ),
        )
        .into_any_element(),
        text_action(
            recovery_abort_id(row.index),
            copy::OPS_ABORT,
            press_if(
                row.can_abort,
                action_click(on_action, OperationAction::RecoverAbort(row.index)),
            ),
        )
        .into_any_element(),
    ];
    if row.aborted {
        controls.push(
            text_action(
                recovery_close_id(row.index),
                copy::OPS_CLOSE,
                press(action_click(on_action, OperationAction::CloseRecovery(row.index))),
            )
            .into_any_element(),
        );
    }
    v_flex()
        .child(recovery_row(SharedString::from(row.label.clone()), controls))
        .children(row.details.iter().map(|line| muted_row(SharedString::from(line.clone()))))
        .children((confirming == Some(row.index)).then(|| {
            discard_confirmation(
                REBASE_ABORT_CONFIRMATION,
                copy::REBASE_ABORT_TITLE,
                &row.label,
                copy::REBASE_ABORT_WARNING,
                copy::REBASE_ABORT_CONFIRM,
                Box::new(action_click(on_action, OperationAction::ConfirmRecoverAbort)),
                Box::new(action_click(on_action, OperationAction::CancelRecoverAbort)),
            )
        }))
}
pub fn integration_undo(offer: &UndoOffer, on_action: &ActionHandler<OperationAction>) -> Div {
    if offer.confirming() {
        return panel_frame(UNDO_PANEL_SELECTOR).child(discard_confirmation(
            UNDO_CONFIRMATION,
            copy::UNDO_PREVIEW_TITLE,
            &offer.summary(),
            copy::UNDO_PREVIEW_WARNING,
            copy::OPS_UNDO,
            Box::new(action_click(on_action, OperationAction::ConfirmUndo)),
            Box::new(action_click(on_action, OperationAction::CancelUndo)),
        ));
    }
    panel_frame(UNDO_PANEL_SELECTOR).child(
        layout::inline(layout::LOOSE).child(muted_text(copy::INTEGRATION_APPLIED)).child(
            text_action(
                UNDO_INTEGRATION_ID,
                copy::OPS_UNDO,
                press(action_click(on_action, OperationAction::UndoIntegration)),
            ),
        ),
    )
}

#[derive(Default)]
pub struct ConflictScrolls {
    pub hunks: ScrollHandle,
    pub lines: ScrollHandle,
    pub overview: ScrollHandle,
    pub ancestor: ScrollHandle,
    pub ours: ScrollHandle,
    pub result: ScrollHandle,
    pub theirs: ScrollHandle,
}

fn conflict_submit(
    model: &ConflictsModel,
    on_action: &ActionHandler<OperationAction>,
) -> Stateful<Div> {
    button(
        ButtonKind::Primary,
        CONFLICTS_SUBMIT_ID,
        copy::CONFLICT_SUBMIT,
        press_if(
            !model.files().is_empty(),
            action_click(on_action, OperationAction::SubmitConflicts),
        ),
    )
}

pub fn conflicts_panel(
    model: &ConflictsModel,
    on_action: &ActionHandler<OperationAction>,
    result_field: Option<TextInput>,
    scrolls: &ConflictScrolls,
    operation: Option<OperationKind>,
) -> Div {
    let header = layout::inline(layout::LOOSE).child(section_title(copy::CONFLICTS_TITLE)).child(
        muted_text(SharedString::from(copy::conflict_progress(
            model.resolved(),
            model.files().len(),
        ))),
    );
    let Some(selected) = model.selected() else {
        return panel_frame(CONFLICTS_PANEL_SELECTOR)
            .child(header)
            .child(empty_state(copy::CONFLICTS_EMPTY, None, CONFLICTS_EMPTY_SELECTOR))
            .child(layout::row(layout::LOOSE).child(conflict_submit(model, on_action)).child(
                text_action(
                    CONFLICTS_CLOSE_ID,
                    copy::OPS_CLOSE,
                    press(action_click(on_action, OperationAction::CloseConflicts)),
                ),
            ));
    };
    let files = v_flex().w(px(theme::PANE_NAV_DEFAULT_PX)).flex_none().children(
        model.files().iter().enumerate().map(|(index, file)| {
            conflict_file_row(
                conflict_file_id(index),
                SharedString::from(file.path.clone()),
                file.is_resolved(),
                index == model.selected_index(),
                action_click(on_action, OperationAction::SelectConflict(index)),
            )
        }),
    );
    let result_pane = match result_field {
        Some(field) => conflict_editor_pane(copy::CONFLICT_RESULT, field),
        None => conflict_pane(
            conflict_pane_id(CONFLICT_PANE_RESULT_SLUG),
            copy::CONFLICT_RESULT,
            selected.result(),
            &scrolls.result,
        ),
    };
    let ancestor = model.ancestor_shown().then(|| {
        conflict_pane(
            conflict_pane_id(CONFLICT_PANE_ANCESTOR_SLUG),
            copy::CONFLICT_ANCESTOR,
            Some(&selected.ancestor),
            &scrolls.ancestor,
        )
    });
    let ancestor_label = if model.ancestor_shown() {
        copy::CONFLICT_HIDE_ANCESTOR
    } else {
        copy::CONFLICT_SHOW_ANCESTOR
    };
    let panes = div()
        .flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .gap_2()
        .children(ancestor)
        .child(conflict_pane(
            conflict_pane_id(CONFLICT_PANE_OURS_SLUG),
            selected.title(ConflictSide::Ours),
            Some(&selected.ours),
            &scrolls.ours,
        ))
        .child(result_pane)
        .child(conflict_pane(
            conflict_pane_id(CONFLICT_PANE_THEIRS_SLUG),
            selected.title(ConflictSide::Theirs),
            Some(&selected.theirs),
            &scrolls.theirs,
        ));
    let toolbar = layout::wrap(layout::LOOSE)
        .items_center()
        .child(hunk_navigation(selected, on_action))
        .child(secondary_button(
            CONFLICT_OURS_ID,
            copy::CONFLICT_TAKE_OURS,
            action_click(on_action, OperationAction::ChooseSide(ConflictSide::Ours)),
        ))
        .child(secondary_button(
            CONFLICT_THEIRS_ID,
            copy::CONFLICT_TAKE_THEIRS,
            action_click(on_action, OperationAction::ChooseSide(ConflictSide::Theirs)),
        ))
        .child(text_action(
            CONFLICT_ANCESTOR_TOGGLE_ID,
            ancestor_label,
            press(action_click(on_action, OperationAction::ToggleAncestor)),
        ))
        .child(text_action(
            CONFLICT_NEXT_OPEN_ID,
            copy::CONFLICT_NEXT_OPEN,
            press(action_click(on_action, OperationAction::NextOpenConflict)),
        ))
        .child(icon_button(
            CONFLICT_UNDO_ID,
            IconName::Undo2,
            copy::OPS_UNDO,
            IconButtonKind::Compact,
            press_if(model.can_undo(), action_click(on_action, OperationAction::UndoConflict)),
        ))
        .child(icon_button(
            CONFLICT_REDO_ID,
            IconName::Redo2,
            copy::CONFLICT_REDO,
            IconButtonKind::Compact,
            press_if(model.can_redo(), action_click(on_action, OperationAction::RedoConflict)),
        ))
        .child(
            layout::inline(layout::LOOSE)
                .ml_auto()
                .child(text_action(
                    CONFLICTS_CLOSE_ID,
                    copy::OPS_CLOSE,
                    press(action_click(on_action, OperationAction::CloseConflicts)),
                ))
                .child(conflict_submit(model, on_action)),
        );
    panel_frame(CONFLICTS_PANEL_SELECTOR)
        .child(header)
        .child(case_notice(selected, operation))
        .child(
            layout::row(layout::NORMAL)
                .flex_1()
                .min_h(px(theme::CONFLICT_PANES_MIN_HEIGHT_PX))
                .child(files)
                .child(panes)
                .children(conflict_overview(
                    selected,
                    selected.hunk_cursor(),
                    &scrolls.overview,
                    on_action,
                )),
        )
        .child(toolbar)
        .children(selected.editor.as_ref().map(|editor| {
            scrollbar_frame(
                (ElementId::from(CONFLICT_HUNK_LIST_ID), SCROLL_FRAME_SUFFIX),
                &scrolls.hunks,
                div().id(CONFLICT_HUNK_LIST_ID).flex().flex_col().children(hunk_rows(
                    editor,
                    selected.hunk_cursor(),
                    scrolls,
                    on_action,
                )),
            )
            .max_h(px(theme::CONFLICT_HUNKS_MAX_HEIGHT_PX))
            .flex_none()
        }))
}

pub fn conflicts_leave_modal(
    focus: &FocusHandle,
    on_action: &ActionHandler<OperationAction>,
) -> AnyElement {
    let text = ManagementConfirmation {
        title: copy::CONFLICTS_LEAVE_TITLE,
        warning: copy::CONFLICTS_LEAVE_WARNING,
        confirm: copy::CONFLICTS_LEAVE_CONFIRM,
        subject: String::new(),
    };
    modal_shell(
        &ModalShell {
            selector: CONFLICTS_LEAVE_MODAL_SELECTOR,
            width_px: theme::CONFIRM_MODAL_WIDTH_PX,
            height_px: theme::CONFLICTS_LEAVE_MODAL_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: div(),
            toolbar: div(),
            body: modal_confirmation(
                &text,
                &ConsequenceView::none(),
                Box::new(action_click(on_action, OperationAction::ConfirmCloseConflicts)),
                Box::new(action_click(on_action, OperationAction::CancelCloseConflicts)),
            ),
            footer: div(),
        },
        {
            let cancel = action_click(on_action, OperationAction::CancelCloseConflicts);
            move |_: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                cancel(&ClickEvent::default(), window, cx)
            }
        },
    )
}

fn bounds_field(
    draft: &RebaseDraft,
    field: BoundsField,
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    on_type: &ActionHandler<RebaseTyped>,
) -> Div {
    let input = text_input(
        id,
        draft.bounds_text(field),
        placeholder,
        edit_action(on_type, move |text| RebaseTyped::Bounds(field, text)),
    );
    labeled_input(label, input).flex_1()
}
fn rebase_preview(draft: &RebaseDraft) -> Div {
    let lines = draft.preview();
    let body = if lines.is_empty() {
        vec![muted_text(copy::REBASE_PREVIEW_EMPTY).into_any_element()]
    } else {
        lines.iter().map(|row| rebase_preview_row(row).into_any_element()).collect()
    };
    div()
        .debug_selector(|| REBASE_PREVIEW_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .child(section_title(copy::REBASE_PREVIEW_TITLE))
        .children(body)
}
fn replacement_bar(on_action: &ActionHandler<OperationAction>) -> Div {
    div()
        .debug_selector(|| REBASE_REPLACEMENT_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_3()
        .child(muted_text(copy::REBASE_REPLACEMENT_NOTE))
        .child(text_action(
            REBASE_KEEP_ID,
            copy::REBASE_KEEP_DRAFT,
            press(action_click(on_action, OperationAction::KeepDraft)),
        ))
        .child(secondary_button(
            REBASE_REPLACE_ID,
            copy::REBASE_REPLACE_DRAFT,
            action_click(on_action, OperationAction::ReplaceDraft),
        ))
}
fn step_pager(draft: &RebaseDraft, on_action: &ActionHandler<OperationAction>) -> Div {
    layout::inline(layout::LOOSE)
        .child(text_action(
            REBASE_PREVIOUS_ID,
            copy::REBASE_PREVIOUS_STEPS,
            press_if(
                draft.page() > 0,
                action_click(on_action, OperationAction::PageSteps(PageMove::Previous)),
            ),
        ))
        .child(muted_text(SharedString::from(copy::rebase_page(draft.page(), draft.page_count()))))
        .child(text_action(
            REBASE_NEXT_ID,
            copy::REBASE_NEXT_STEPS,
            press_if(
                draft.page() + 1 < draft.page_count(),
                action_click(on_action, OperationAction::PageSteps(PageMove::Next)),
            ),
        ))
}
pub fn rebase_panel(
    draft: &RebaseDraft,
    replacing: bool,
    on_action: &ActionHandler<OperationAction>,
    on_type: &ActionHandler<RebaseTyped>,
) -> Div {
    panel_frame(REBASE_PANEL_SELECTOR)
        .child(
            layout::inline(layout::NORMAL)
                .child(section_title(copy::REBASE_TITLE))
                .children((!replacing).then(|| muted_text(SharedString::from(draft.summary())))),
        )
        .children(replacing.then(|| replacement_bar(on_action)))
        .child(
            div()
                .flex()
                .items_end()
                .gap_3()
                .child(bounds_field(
                    draft,
                    BoundsField::Upstream,
                    REBASE_UPSTREAM_ID,
                    copy::REBASE_UPSTREAM_LABEL,
                    copy::REBASE_UPSTREAM_PLACEHOLDER,
                    on_type,
                ))
                .child(bounds_field(
                    draft,
                    BoundsField::Head,
                    REBASE_HEAD_ID,
                    copy::REBASE_HEAD_LABEL,
                    copy::REBASE_HEAD_PLACEHOLDER,
                    on_type,
                ))
                .child(
                    secondary_button(
                        REBASE_BUILD_ID,
                        copy::REBASE_BUILD,
                        action_click(on_action, OperationAction::BuildRebase),
                    )
                    .debug_selector(|| REBASE_BUILD_ID.to_owned()),
                ),
        )
        .children((draft.page_count() > 1).then(|| step_pager(draft, on_action)))
        .children(draft.rows().iter().map(|row| {
            let index = row.index;
            let handler = Rc::clone(on_action);
            let dismiss = Rc::clone(on_action);
            let pick = Rc::clone(on_action);
            let typed = Rc::clone(on_type);
            let on_pick: ActionHandler<RebaseAction> =
                Rc::new(move |action, cx| pick(OperationAction::SetStepAction(index, action), cx));
            rebase_step_row(
                row,
                RebaseStepHandlers {
                    on_menu: Box::new(action_click(
                        on_action,
                        OperationAction::ToggleStepMenu(index),
                    )),
                    on_dismiss: Box::new(move |_, _, cx| {
                        dismiss(OperationAction::ToggleStepMenu(index), cx)
                    }),
                    on_pick,
                    on_up: Box::new(action_click(
                        on_action,
                        OperationAction::MoveStep(index, StepMove::Up),
                    )),
                    on_down: Box::new(action_click(
                        on_action,
                        OperationAction::MoveStep(index, StepMove::Down),
                    )),
                    on_edit: Rc::new(move |text, cx| typed(RebaseTyped::Step(index, text), cx)),
                    on_select: Box::new(action_click(
                        on_action,
                        OperationAction::SelectStep(index),
                    )),
                    on_drop: Box::new(move |drag, _, cx| {
                        handler(OperationAction::DropStep(drag.index, index), cx)
                    }),
                },
            )
        }))
        .child(rebase_preview(draft))
        .child(
            layout::row(layout::LOOSE)
                .child(
                    button(
                        ButtonKind::Primary,
                        REBASE_APPLY_ID,
                        copy::REBASE_APPLY,
                        press(action_click(on_action, OperationAction::ExecuteRebase)),
                    )
                    .debug_selector(|| REBASE_APPLY_ID.to_owned()),
                )
                .child(
                    secondary_button(
                        REBASE_CANCEL_ID,
                        copy::CANCEL,
                        action_click(on_action, OperationAction::CancelRebase),
                    )
                    .debug_selector(|| REBASE_CANCEL_ID.to_owned()),
                ),
        )
}
