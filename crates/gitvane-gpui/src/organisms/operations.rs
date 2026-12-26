use super::{
    ModalSections, ModalShell, confirmation_card, discard_confirmation, modal_footer, modal_shell,
    scrim_modal,
};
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
    TooltipExt, action_click, badge, button, edit_action, hinted_icon_button, icon_button,
    muted_text, press, press_if, pressable, scrollbar_frame, scrolled_rows, secondary_button,
    section_title, text_action, text_input, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    CONFLICT_ANCESTOR_TOGGLE_ID, CONFLICT_CASE_SELECTOR, CONFLICT_HUNK_LIST_ID,
    CONFLICT_LINE_PICKER_ID, CONFLICT_LINE_PICKER_SECTION_SELECTOR, CONFLICT_NEXT_HUNK_ID,
    CONFLICT_NEXT_OPEN_ID, CONFLICT_OURS_ID, CONFLICT_OVERVIEW_LIST_ID, CONFLICT_OVERVIEW_SELECTOR,
    CONFLICT_PANE_ANCESTOR_SLUG, CONFLICT_PANE_BOTH_OURS_SLUG, CONFLICT_PANE_BOTH_THEIRS_SLUG,
    CONFLICT_PANE_NEITHER_SLUG, CONFLICT_PANE_OURS_SLUG, CONFLICT_PANE_RESULT_SLUG,
    CONFLICT_PANE_THEIRS_SLUG, CONFLICT_PREVIOUS_HUNK_ID, CONFLICT_REDO_ID, CONFLICT_THEIRS_ID,
    CONFLICT_UNDO_ID, CONFLICT_WHOLE_OURS_ID, CONFLICT_WHOLE_THEIRS_ID, CONFLICTS_CLOSE_ID,
    CONFLICTS_EMPTY_SELECTOR, CONFLICTS_LEAVE_MODAL_SELECTOR, CONFLICTS_PANEL_SELECTOR,
    CONFLICTS_SUBMIT_ID, INTEGRATION_BODY_ID, INTEGRATION_CANCEL_ID, INTEGRATION_COMMITS_ID,
    INTEGRATION_CONFIRM_ID, INTEGRATION_DIALOG_SELECTOR, INTEGRATION_MORE_ID, OPERATION_ABORT_SLUG,
    OPERATION_CONFLICTS_SLUG, OPERATION_CONTINUE_SLUG, OPERATION_FORGET_SLUG, OPERATION_SKIP_SLUG,
    OPERATIONS_BAR_SELECTOR, REBASE_ABORT_CONFIRMATION, REBASE_APPLY_ID, REBASE_BUILD_ID,
    REBASE_CANCEL_ID, REBASE_HEAD_ID, REBASE_KEEP_ID, REBASE_NEXT_ID, REBASE_PANEL_SELECTOR,
    REBASE_PREVIEW_SELECTOR, REBASE_PREVIOUS_ID, REBASE_REPLACE_ID, REBASE_REPLACEMENT_SELECTOR,
    REBASE_UPSTREAM_ID, RECOVERIES_PANEL_SELECTOR, SCROLL_FRAME_SUFFIX,
    SEQUENCE_ABORT_CONFIRMATION, SESSION_ABORT_CONFIRMATION, SESSIONS_PANEL_SELECTOR,
    conflict_file_id, conflict_hunk_id, conflict_hunk_line_id, conflict_overview_tick_id,
    conflict_pane_id, conflict_pick_lines_selector, integration_choice_id, operation_button_id,
    recovery_abort_id, recovery_close_id, recovery_continue_id, session_abort_id,
    session_resume_id,
};
use crate::model::{
    BoundsField, ConflictCase, ConflictFile, ConflictSide, ConflictsModel, ConsequenceView,
    HunkPick, HunkState, IntegrationDialog, LineSelection, ManagementConfirmation, OperationAction,
    OperationKind, PageMove, RebaseDraft, RebaseTyped, RecoveryRow, RepositoryData, ResultEditor,
    SessionRow, StepMove, integration_commits_line, integration_label, integration_slug,
    middle_ellipsis, short_oid,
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

pub fn sequence_abort(
    kind: OperationKind,
    on_action: &ActionHandler<OperationAction>,
) -> AnyElement {
    scrim_modal(discard_confirmation(
        SEQUENCE_ABORT_CONFIRMATION,
        copy::SEQUENCE_ABORT_TITLE,
        kind.job_label(),
        copy::SEQUENCE_ABORT_WARNING,
        copy::REBASE_ABORT_CONFIRM,
        Box::new(action_click(on_action, OperationAction::ConfirmAbort)),
        Box::new(action_click(on_action, OperationAction::CancelAbort)),
    ))
}

pub fn operations_toolbar(
    data: &RepositoryData,
    change_there: bool,
    on_action: &ActionHandler<OperationAction>,
) -> Div {
    div()
        .debug_selector(|| OPERATIONS_BAR_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_1()
        .children(
            ACTIVE_BUTTONS
                .into_iter()
                .filter(|(_, _, action)| match data.operation() {
                    None => *action == OperationAction::Conflicts,
                    Some(_) => {
                        data.offers(*action)
                            && !(change_there && *action == OperationAction::Continue)
                    }
                })
                .map(|(slug, label, action)| {
                    div().debug_selector(|| operation_button_id(slug).to_string()).child(
                        secondary_button(
                            operation_button_id(slug),
                            label,
                            action_click(on_action, action),
                        ),
                    )
                }),
        )
}

pub fn integration_dialog(
    dialog: &IntegrationDialog,
    focus: &FocusHandle,
    on_action: &ActionHandler<OperationAction>,
) -> AnyElement {
    let counts = dialog.candidate().map(integration_commits_line);
    let body = layout::column(layout::LOOSE)
        .child(panel_header(copy::INTEGRATION_TITLE))
        .child(muted_text(SharedString::from(dialog.source_ref().to_owned())))
        .children(counts.map(|line| muted_text(SharedString::from(line))))
        .children(dialog.rewrite_warning().map(|warning| {
            layout::column(layout::COMPACT)
                .child(section_title(copy::INTEGRATION_REBASE))
                .child(muted_text(warning))
        }))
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
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .scroll_y(INTEGRATION_BODY_ID);
    let controls = modal_footer()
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
        ));
    let escape = Rc::clone(on_action);
    modal_shell(
        &ModalShell {
            selector: INTEGRATION_DIALOG_SELECTOR,
            width_px: theme::FORM_DIALOG_WIDTH_PX,
            height_px: theme::REBASE_MODAL_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: div(),
            toolbar: div(),
            body: div().flex().flex_col().flex_1().min_h_0().child(body),
            footer: controls,
        },
        move |_: &KeyDownEvent, _, cx| escape(OperationAction::CloseIntegration, cx),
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
pub fn recovered_sessions(
    rows: &[SessionRow],
    confirming: Option<usize>,
    on_action: &ActionHandler<OperationAction>,
) -> Div {
    recovery_panel(
        SESSIONS_PANEL_SELECTOR,
        copy::SESSIONS_TITLE,
        rows.iter().map(|row| session_block(row, confirming, on_action)).collect(),
    )
}

fn session_block(
    row: &SessionRow,
    confirming: Option<usize>,
    on_action: &ActionHandler<OperationAction>,
) -> Div {
    let controls = if row.resumable {
        vec![
            text_action(
                session_resume_id(row.index),
                copy::RESUME,
                press(action_click(on_action, OperationAction::Resume(row.index))),
            )
            .into_any_element(),
            text_action(
                session_abort_id(row.index),
                copy::OPS_ABORT,
                press(action_click(on_action, OperationAction::SessionAbort(row.index))),
            )
            .into_any_element(),
        ]
    } else {
        vec![muted_text(copy::SESSION_UNAVAILABLE).into_any_element()]
    };
    v_flex().child(recovery_row(SharedString::from(row.label.clone()), controls)).children(
        (confirming == Some(row.index)).then(|| {
            scrim_modal(discard_confirmation(
                SESSION_ABORT_CONFIRMATION,
                copy::SESSION_ABORT_TITLE,
                &row.label,
                copy::SESSION_ABORT_WARNING,
                copy::REBASE_ABORT_CONFIRM,
                Box::new(action_click(on_action, OperationAction::ConfirmSessionAbort)),
                Box::new(action_click(on_action, OperationAction::CancelSessionAbort)),
            ))
        }),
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

fn case_notice(file: &ConflictFile, sides_swapped: bool) -> Div {
    let (label, detail, tone) = case_copy(file.case);
    div()
        .debug_selector(|| CONFLICT_CASE_SELECTOR.to_owned())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .child(badge(label, tone))
        .child(muted_text(detail))
        .child(
            muted_text(copy::CONFLICT_ANCESTOR_PRESENT)
                .when(!file.ancestor_present, |note| note.invisible()),
        )
        .children(sides_swapped.then(|| muted_text(copy::CONFLICT_REBASE_SIDES_SWAPPED)))
        .children(file.unverified.then(|| muted_text(copy::CONFLICT_SIDES_UNVERIFIED)))
}

fn hunk_navigation(file: &ConflictFile, on_action: &ActionHandler<OperationAction>) -> Div {
    let position = file.hunk_position();
    let position_label = match position {
        Some((current, total)) => copy::diff_change_position(current, total),
        None => copy::WHOLE_FILE.to_owned(),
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

fn take_button(
    id: &'static str,
    label: fn(&str) -> String,
    branch_name: &str,
    action: OperationAction,
    on_action: &ActionHandler<OperationAction>,
) -> Stateful<Div> {
    let short = label(&middle_ellipsis(branch_name, theme::CONFLICT_TAKE_LABEL_MAX_CHARS));
    secondary_button(id, short, action_click(on_action, action)).hint(label(branch_name))
}

fn take_buttons<'a>(
    file: &'a ConflictFile,
    on_action: &'a ActionHandler<OperationAction>,
) -> impl Iterator<Item = Stateful<Div>> + 'a {
    let sides = [
        (ConflictSide::Ours, HunkPick::Ours, CONFLICT_OURS_ID, CONFLICT_WHOLE_OURS_ID),
        (ConflictSide::Theirs, HunkPick::Theirs, CONFLICT_THEIRS_ID, CONFLICT_WHOLE_THEIRS_ID),
    ];
    let current = file.hunk_position().map(|_| file.hunk_cursor());
    let of_hunk = current.into_iter().flat_map(move |hunk| {
        sides.map(|(side, pick, id, _)| {
            let action = OperationAction::ChooseHunk(hunk, pick);
            take_button(id, copy::conflict_take_side, file.title(side), action, on_action)
        })
    });
    of_hunk.chain(sides.into_iter().map(move |(side, _, _, id)| {
        let action = OperationAction::ChooseSide(side);
        take_button(id, copy::conflict_take_whole, file.title(side), action, on_action)
    }))
}

fn hunk_state_label<'a>(state: HunkState, ours: &'a str, theirs: &'a str) -> &'a str {
    match state {
        HunkState::Unresolved => copy::CONFLICT_STATE_UNRESOLVED,
        HunkState::Ours => ours,
        HunkState::Theirs => theirs,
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

fn line_toggle(
    editor: &ResultEditor,
    hunk: usize,
    index: usize,
    side: ConflictSide,
    on_action: &ActionHandler<OperationAction>,
) -> Option<Stateful<Div>> {
    let (ours, theirs) = editor.lines(hunk)?;
    let (slug, lines) = match side {
        ConflictSide::Ours => (CONFLICT_PANE_OURS_SLUG, ours),
        ConflictSide::Theirs => (CONFLICT_PANE_THEIRS_SLUG, theirs),
    };
    let kind = if line_picked(editor.line_selection(hunk), side, index) {
        ButtonKind::Pressed
    } else {
        ButtonKind::Ghost
    };
    let label = SharedString::from(line_label(lines.get(index)?));
    Some(
        button(
            kind,
            conflict_hunk_line_id(hunk, slug, index),
            label.clone(),
            press(action_click(on_action, OperationAction::ToggleHunkLine(hunk, side, index))),
        )
        .max_w_full()
        .min_w_0()
        .hint(label),
    )
}

fn hunk_line_picker(
    editor: &ResultEditor,
    hunk: usize,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<OperationAction>,
) -> Option<Stateful<Div>> {
    let (ours, theirs) = editor.lines(hunk)?;
    let total = ours.len().max(theirs.len());
    let window = scrolled_rows(scroll, total, theme::sized(theme::BUTTON_H_PX));
    let rows = window
        .clone()
        .map(|index| {
            layout::row(layout::COMPACT)
                .h(px(theme::sized(theme::BUTTON_H_PX)))
                .children([ConflictSide::Ours, ConflictSide::Theirs].map(|side| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .children(line_toggle(editor, hunk, index, side, on_action))
                }))
                .into_any_element()
        })
        .collect();
    Some(virtual_list(
        CONFLICT_LINE_PICKER_ID,
        scroll,
        total,
        window,
        theme::sized(theme::BUTTON_H_PX),
        rows,
    ))
}

fn hunk_choices(ours: &str, theirs: &str) -> [(&'static str, SharedString, HunkPick); 5] {
    [
        (CONFLICT_PANE_OURS_SLUG, SharedString::from(ours.to_owned()), HunkPick::Ours),
        (CONFLICT_PANE_THEIRS_SLUG, SharedString::from(theirs.to_owned()), HunkPick::Theirs),
        (
            CONFLICT_PANE_BOTH_OURS_SLUG,
            SharedString::from(copy::CONFLICT_TAKE_BOTH_OURS_FIRST),
            HunkPick::BothOursFirst,
        ),
        (
            CONFLICT_PANE_BOTH_THEIRS_SLUG,
            SharedString::from(copy::CONFLICT_TAKE_BOTH_THEIRS_FIRST),
            HunkPick::BothTheirsFirst,
        ),
        (
            CONFLICT_PANE_NEITHER_SLUG,
            SharedString::from(copy::CONFLICT_TAKE_NEITHER),
            HunkPick::Neither,
        ),
    ]
}

fn hunk_choice_buttons(
    index: usize,
    ours: &str,
    theirs: &str,
    on_action: &ActionHandler<OperationAction>,
) -> impl Iterator<Item = Stateful<Div>> {
    let on_action = Rc::clone(on_action);
    hunk_choices(ours, theirs).into_iter().map(move |(slug, label, pick)| {
        text_action(
            conflict_hunk_id(index, slug),
            middle_ellipsis(&label, theme::CONFLICT_TAKE_LABEL_MAX_CHARS),
            press(action_click(&on_action, OperationAction::ChooseHunk(index, pick))),
        )
        .flex_none()
        .hint(label)
    })
}

fn hunk_rows<'a>(
    editor: &'a ResultEditor,
    cursor: usize,
    ours: &'a str,
    theirs: &'a str,
    on_action: &'a ActionHandler<OperationAction>,
) -> impl Iterator<Item = Div> + 'a {
    (0..editor.hunks()).filter_map(move |index| {
        let state = editor.hunk_state(index)?;
        Some(
            layout::wrap(layout::LOOSE)
                .items_center()
                .when_some(file_row_fill(index == cursor), |row, fill| row.bg(fill.rgba()))
                .child(
                    muted_text(SharedString::from(copy::conflict_hunk_label(
                        index,
                        hunk_state_label(
                            state,
                            &middle_ellipsis(ours, theme::CONFLICT_TAKE_LABEL_MAX_CHARS),
                            &middle_ellipsis(theirs, theme::CONFLICT_TAKE_LABEL_MAX_CHARS),
                        ),
                    )))
                    .flex_none(),
                )
                .children(hunk_choice_buttons(index, ours, theirs, on_action)),
        )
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
            scrim_modal(discard_confirmation(
                REBASE_ABORT_CONFIRMATION,
                copy::REBASE_ABORT_TITLE,
                &row.label,
                copy::REBASE_ABORT_WARNING,
                copy::REBASE_ABORT_CONFIRM,
                Box::new(action_click(on_action, OperationAction::ConfirmRecoverAbort)),
                Box::new(action_click(on_action, OperationAction::CancelRecoverAbort)),
            ))
        }))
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
        press_if(model.can_submit(), action_click(on_action, OperationAction::SubmitConflicts)),
    )
}

fn conflict_section(min_width_px: f32) -> Div {
    v_flex().flex_1().min_w(px(min_width_px)).h(px(theme::CONFLICT_HUNKS_HEIGHT_PX))
}

fn hunk_sections(
    selected: &ConflictFile,
    editor: &ResultEditor,
    scrolls: &ConflictScrolls,
    on_action: &ActionHandler<OperationAction>,
) -> Vec<Div> {
    vec![
        conflict_section(theme::CONFLICT_HUNKS_MIN_WIDTH_PX)
            .child(section_title(copy::CONFLICT_HUNKS_HEADING))
            .child(
                scrollbar_frame(
                    (ElementId::from(CONFLICT_HUNK_LIST_ID), SCROLL_FRAME_SUFFIX),
                    &scrolls.hunks,
                    v_flex().id(CONFLICT_HUNK_LIST_ID).children(hunk_rows(
                        editor,
                        selected.hunk_cursor(),
                        selected.title(ConflictSide::Ours),
                        selected.title(ConflictSide::Theirs),
                        on_action,
                    )),
                )
                .flex_1()
                .min_h_0(),
            ),
        conflict_section(theme::CONFLICT_LINE_PICKER_MIN_WIDTH_PX)
            .debug_selector(|| CONFLICT_LINE_PICKER_SECTION_SELECTOR.to_owned())
            .child(layout::row(layout::COMPACT).min_w_0().children(
                [ConflictSide::Ours, ConflictSide::Theirs].map(|side| {
                    let slug = match side {
                        ConflictSide::Ours => CONFLICT_PANE_OURS_SLUG,
                        ConflictSide::Theirs => CONFLICT_PANE_THEIRS_SLUG,
                    };
                    let title = copy::conflict_pick_lines(selected.title(side));
                    layout::flexible()
                        .id(SharedString::from(conflict_pick_lines_selector(slug)))
                        .truncate()
                        .debug_selector(move || conflict_pick_lines_selector(slug))
                        .hint(title.clone())
                        .child(section_title(title))
                }),
            ))
            .child(div().flex_1().min_h_0().children(hunk_line_picker(
                editor,
                selected.hunk_cursor(),
                &scrolls.lines,
                on_action,
            ))),
    ]
}

pub fn conflicts_panel(
    model: &ConflictsModel,
    on_action: &ActionHandler<OperationAction>,
    result_field: Option<TextInput>,
    scrolls: &ConflictScrolls,
    sides_swapped: bool,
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
            .child(empty_state(
                if model.can_submit() {
                    copy::CONFLICTS_ONLY_CONTINUE
                } else {
                    copy::CONFLICTS_EMPTY
                },
                None,
                CONFLICTS_EMPTY_SELECTOR,
            ))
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
            Some(selected.shown_ancestor()),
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
            Some(selected.shown(ConflictSide::Ours)),
            &scrolls.ours,
        ))
        .child(result_pane)
        .child(conflict_pane(
            conflict_pane_id(CONFLICT_PANE_THEIRS_SLUG),
            selected.title(ConflictSide::Theirs),
            Some(selected.shown(ConflictSide::Theirs)),
            &scrolls.theirs,
        ));
    let toolbar = layout::wrap(layout::LOOSE)
        .items_center()
        .child(hunk_navigation(selected, on_action))
        .children(take_buttons(selected, on_action))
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
        .child(
            layout::inline(layout::COMPACT)
                .child(icon_button(
                    CONFLICT_UNDO_ID,
                    IconName::Undo2,
                    copy::OPS_UNDO,
                    IconButtonKind::Compact,
                    press_if(
                        model.can_undo(),
                        action_click(on_action, OperationAction::UndoConflict),
                    ),
                ))
                .child(icon_button(
                    CONFLICT_REDO_ID,
                    IconName::Redo2,
                    copy::CONFLICT_REDO,
                    IconButtonKind::Compact,
                    press_if(
                        model.can_redo(),
                        action_click(on_action, OperationAction::RedoConflict),
                    ),
                )),
        )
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
    let marked = selected.editor.as_ref().filter(|editor| editor.hunks() > 0);
    let picking = match marked {
        Some(editor) => hunk_sections(selected, editor, scrolls, on_action),
        None => vec![
            conflict_section(theme::CONFLICT_HUNKS_MIN_WIDTH_PX)
                .child(muted_text(copy::CONFLICT_NO_MARKERS)),
        ],
    };
    panel_frame(CONFLICTS_PANEL_SELECTOR)
        .child(header)
        .child(case_notice(selected, sides_swapped))
        .child(
            layout::row(layout::NORMAL)
                .h(px(theme::CONFLICT_PANES_MIN_HEIGHT_PX))
                .flex_grow_1()
                .flex_shrink_0()
                .child(files)
                .child(panes)
                .child(div().w(px(theme::CONFLICT_OVERVIEW_WIDTH_PX)).flex_none().children(
                    conflict_overview(
                        selected,
                        selected.hunk_cursor(),
                        &scrolls.overview,
                        on_action,
                    ),
                )),
        )
        .child(toolbar)
        .child(layout::wrap(layout::LOOSE).flex_none().children(picking))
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
            body: div().p_3().child(confirmation_card(
                &text,
                &ConsequenceView::none(),
                Box::new(action_click(on_action, OperationAction::ConfirmCloseConflicts)),
                Box::new(action_click(on_action, OperationAction::CancelCloseConflicts)),
            )),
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
        .child(
            div()
                .h(px(theme::sized(theme::BUTTON_H_PX)))
                .children(replacing.then(|| replacement_bar(on_action))),
        )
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
        .children(
            crate::model::ConsequenceView::of(&draft.consequence).lines.into_iter().map(muted_text),
        )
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

pub fn undo_controls(
    model: &crate::model::UndoModel,
    unavailable: Option<&'static str>,
    on_action: &ActionHandler<OperationAction>,
) -> Div {
    use crate::element_ids::{REPOSITORY_REDO_ID, REPOSITORY_UNDO_ID};
    layout::inline(layout::COMPACT).flex_none().children(
        [
            (false, REPOSITORY_UNDO_ID, IconName::Undo2, copy::UNDO_LABEL, OperationAction::Undo),
            (true, REPOSITORY_REDO_ID, IconName::Redo2, copy::REDO_LABEL, OperationAction::Redo),
        ]
        .into_iter()
        .map(|(redo, id, icon, label, action)| {
            hinted_icon_button(
                id,
                icon,
                label,
                match unavailable {
                    Some(reason) => reason.to_owned(),
                    None => model.tooltip(redo),
                },
                IconButtonKind::Compact,
                press_if(
                    unavailable.is_none()
                        && model.confirmation.is_none()
                        && model.step(redo).is_ok(),
                    action_click(on_action, action),
                ),
            )
        }),
    )
}

pub fn git_undo_modal(
    confirmation: &crate::model::UndoConfirmation,
    focus: &FocusHandle,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<OperationAction>,
) -> AnyElement {
    use crate::element_ids::{
        GIT_UNDO_CANCEL_ID, GIT_UNDO_CONFIRM_ID, GIT_UNDO_MODAL_SELECTOR, GIT_UNDO_REMOTES_ID,
    };
    let label = if confirmation.redo { copy::REDO_LABEL } else { copy::UNDO_LABEL };
    modal_shell(
        &ModalShell {
            selector: GIT_UNDO_MODAL_SELECTOR,
            width_px: theme::CONFIRM_MODAL_WIDTH_PX,
            height_px: theme::UNDO_MODAL_HEIGHT_PX,
            focus,
        },
        ModalSections {
            header: super::modal_bar().child(section_title(label)),
            toolbar: v_flex()
                .p_3()
                .flex_none()
                .child(
                    muted_text(SharedString::from(copy::undo_step(
                        &confirmation.step,
                        confirmation.redo,
                    )))
                    .truncate(),
                )
                .children(
                    confirmation.step.moves_files.then(|| muted_text(copy::UNDO_FILES_WARNING)),
                ),
            body: v_flex()
                .flex_1()
                .min_h_0()
                .px_3()
                .child(div().h(px(theme::UNDO_REMOTE_NOTE_HEIGHT_PX)).flex_none().children(
                    (!confirmation.remotes.is_empty()).then(|| muted_text(copy::UNDO_REMOTE_NOTE)),
                ))
                .child(
                    scrollbar_frame(
                        GIT_UNDO_REMOTES_ID,
                        scroll,
                        v_flex().id(GIT_UNDO_REMOTES_ID).children(
                            confirmation
                                .remotes
                                .iter()
                                .map(|remote| muted_text(SharedString::from(remote.clone()))),
                        ),
                    )
                    .flex_1()
                    .min_h_0(),
                ),
            footer: super::modal_bar()
                .justify_end()
                .child(secondary_button(
                    GIT_UNDO_CANCEL_ID,
                    copy::CANCEL,
                    action_click(on_action, OperationAction::CancelUndo),
                ))
                .child(button(
                    ButtonKind::Primary,
                    GIT_UNDO_CONFIRM_ID,
                    label,
                    press(action_click(on_action, OperationAction::ConfirmUndo)),
                )),
        },
        {
            let cancel = action_click(on_action, OperationAction::CancelUndo);
            move |_, window, cx| cancel(&ClickEvent::default(), window, cx)
        },
    )
}
