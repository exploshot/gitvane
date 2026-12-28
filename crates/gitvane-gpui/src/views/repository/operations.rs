use gpui::prelude::*;
use std::path::PathBuf;
use std::rc::Rc;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use gpui::{
    AnyElement, App, AppContext, AsyncApp, Context, Div, Entity, InteractiveElement, KeyDownEvent,
    MouseButton, MouseDownEvent, Point, SharedString, WeakEntity,
};
use shared_errors::Error;
use shared_types::{
    BranchIntegrationRequest, BranchIntegrationSession, BranchIntegrationSettings,
    CommitMoveDirection, DiscardCaptureOutcome, IntegrationLeftover, LeftBehind, RebaseStepMessage,
    SubmoduleInspection,
};

use super::{RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::{ActionHandler, ScrollRegion, TextInput, text_input};
use crate::atoms::{action_press, action_press_if};
use crate::copy;
use crate::element_ids::{
    BISECT_BAR_SELECTOR, OPERATION_CONTINUE_SLUG, OPERATIONS_BAR_SELECTOR, REPOSITORY_REDO_ID,
    REPOSITORY_UNDO_ID, STATE_MENU_ID, operation_button_id,
};
use crate::element_ids::{CONFLICT_RESULT_EDITOR_ID, KEY_DOWN, KEY_RIGHT, KEY_UP, KEY_Z};
use crate::jobs::{JobAction, JobOutcome, is_endpoint_unsupported, track};
use crate::messages::{MessageCentre, MessageKey, MessageKind, MessageSeverity, ToastAction};
use crate::model::{
    ConflictFile, ConflictScope, ConflictsModel, ContextAction, ContextCommand,
    INTEGRATION_COMMIT_PAGE_SIZE, IntegrationDialog, OperationAction, OperationContext,
    OperationKind, OperationOutcome, OperationPlan, OperationRefusal, RebaseDraft, RebaseTyped,
    ReorderOutcome, ReorderReason, StepMove, classify_results, discard_capture, discard_summary,
    ends_conflicts, finish_plan, integration_leftover, merge_local_changes,
    mutation_unavailable_reason, recovery_plan, recovery_rows, reorder_block, save_required_plan,
    session_abort_plan, session_from_outcome, session_rows, submit_plan, syntax_language,
};
use crate::model::{OfferedOperations, STOPPED_ACTIONS, ToolbarSpace};
use crate::molecules::OverflowItem;
use crate::organisms::{
    StateAction, conflicts_leave_modal, conflicts_panel, integration_dialog, paused_rebases,
    rebase_panel, recovered_sessions, sequence_abort, stopped_item,
};
use crate::theme;

pub(crate) fn push_note<C: AppContext>(
    messages: &Entity<MessageCentre>,
    summary: impl Into<SharedString>,
    detail: Option<String>,
    cx: &mut C,
) {
    messages.update(cx, |messages, cx| messages.push(summary, detail, cx));
}

pub(crate) fn push_failure<C: AppContext>(
    messages: &Entity<MessageCentre>,
    summary: impl Into<SharedString>,
    error: &Error,
    cx: &mut C,
) {
    messages.update(cx, |messages, cx| messages.push_error(summary, error, cx));
}

fn left_in(
    found: &[(Option<String>, SubmoduleInspection)],
    wanted: LeftBehind,
) -> Vec<(String, Option<String>)> {
    found
        .iter()
        .filter(|(earlier, inspection)| {
            inspection.checkout.left_behind(earlier.as_deref()) == Some(wanted)
        })
        .map(|(earlier, inspection)| (inspection.entry.path.clone(), earlier.clone()))
        .collect()
}

impl RepositoryView {
    pub(super) fn load_recoverable(&mut self, cx: &mut Context<Self>) {
        self.load_recoveries(cx);
        let loading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::BranchIntegrationSessions {},
            ReadResult::into_branch_integration_sessions,
        );
        self.spawn_loading(copy::JOB_LOADING_SESSIONS, loading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(sessions) => {
                    view.operations.sessions = sessions;
                    view.operations.session_abort = None;
                }
                Err(error) => view.report_operation_error(copy::SESSIONS_LOAD_FAILED, &error, cx),
            }
        });
    }

    fn load_recoveries(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.rebase_recoveries(self.path.clone());
        self.spawn_loading(copy::JOB_LOADING_RECOVERIES, loading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(recoveries) => {
                    view.operations.recoveries = recoveries;
                    view.operations.abort_confirmation = None;
                }
                Err(error) => view.report_operation_error(copy::RECOVERIES_LOAD_FAILED, &error, cx),
            }
        });
    }

    pub fn operation_action(&mut self, action: OperationAction, cx: &mut Context<Self>) {
        match action {
            OperationAction::Integrate
            | OperationAction::Merge
            | OperationAction::MergeFastForwardOnly
            | OperationAction::CherryPick
            | OperationAction::Rebase
            | OperationAction::Continue
            | OperationAction::Skip
            | OperationAction::Forget => self.start_operation(action, cx),
            OperationAction::Abort if self.abort_discards() => {
                self.operations.confirming_abort = true
            }
            OperationAction::Abort | OperationAction::ConfirmAbort => {
                self.operations.confirming_abort = false;
                self.start_operation(OperationAction::Abort, cx)
            }
            OperationAction::CancelAbort => self.operations.confirming_abort = false,
            OperationAction::Conflicts => self.replace_conflicts(ConflictScope::Repository, cx),
            OperationAction::Resume(index) => {
                if let Some(session) = self.operations.sessions.get(index).cloned() {
                    self.replace_conflicts(ConflictScope::Session(Box::new(session)), cx);
                }
            }
            OperationAction::SessionAbort(index) => self.operations.session_abort = Some(index),
            OperationAction::CancelSessionAbort => self.operations.session_abort = None,
            OperationAction::ConfirmSessionAbort => {
                if let Some(index) = self.operations.session_abort.take() {
                    let plan = session_abort_plan(&self.operations.sessions, index);
                    self.run_plan(Some(plan), cx);
                }
            }
            OperationAction::RecoverContinue(index) => {
                let plan =
                    recovery_plan(&self.operations.recoveries, index, OperationAction::Continue);
                self.run_plan(Some(plan), cx);
            }
            OperationAction::RecoverAbort(index) => {
                self.operations.abort_confirmation = Some(index)
            }
            OperationAction::CancelRecoverAbort => self.operations.abort_confirmation = None,
            OperationAction::ConfirmRecoverAbort => {
                if let Some(index) = self.operations.abort_confirmation.take() {
                    let plan =
                        recovery_plan(&self.operations.recoveries, index, OperationAction::Abort);
                    self.run_plan(Some(plan), cx);
                }
            }
            OperationAction::CloseRecovery(index) => {
                if index < self.operations.recoveries.len() {
                    self.operations.recoveries.remove(index);
                }
                self.operations.abort_confirmation = None;
            }
            OperationAction::MoreCommits => self.spawn_more_commits(cx),
            OperationAction::PageSteps(direction) => {
                if let Some(draft) = self.operations.rebase.as_mut() {
                    draft.move_page(direction);
                }
            }
            OperationAction::BuildRebase => {
                let bounds = self.operations.rebase.as_ref().map(RebaseDraft::bounds);
                match bounds {
                    Some(Ok((upstream, head))) => self.spawn_rebase_build(upstream, head, cx),
                    Some(Err(refusal)) => self.refuse_operation(refusal, cx),
                    None => {}
                }
            }
            OperationAction::KeepDraft => {
                self.operations.replacement = None;
                if let Some(draft) = self.operations.rebase.as_mut() {
                    draft.reanchor_bounds();
                }
            }
            OperationAction::ReplaceDraft => {
                if let Some(draft) = self.operations.replacement.take() {
                    self.operations.rebase = Some(draft);
                }
            }
            OperationAction::Undo => self.start_undo(false, cx),
            OperationAction::Redo => self.start_undo(true, cx),
            OperationAction::ConfirmUndo => self.confirm_undo(cx),
            OperationAction::CancelUndo => self.cancel_undo(cx),
            OperationAction::ChooseIntegration(operation) => {
                if let Some(dialog) = self.operations.dialog.as_mut() {
                    dialog.choose(operation);
                }
            }
            OperationAction::ConfirmIntegration => {
                let confirmed = self.operations.dialog.as_ref().map(IntegrationDialog::confirm);
                match confirmed {
                    Some(Ok(request)) => self.spawn_integrate(request, cx),
                    Some(Err(refusal)) => self.refuse_operation(refusal, cx),
                    None => {}
                }
            }
            OperationAction::CloseIntegration => self.operations.dialog = None,
            OperationAction::SelectConflict(index) => {
                self.with_conflicts(cx, |c| {
                    c.select(index);
                });
                self.reveal_conflict_hunk();
            }
            OperationAction::ChooseSide(side) => self.with_conflicts(cx, |c| {
                c.choose(side);
            }),
            OperationAction::ChooseHunk(hunk, pick) => {
                self.pick_conflict(|c| c.choose_hunk(hunk, pick.into_choice()), cx);
                self.reveal_conflict_hunk();
            }
            OperationAction::ToggleHunkLine(hunk, side, line) => {
                self.pick_conflict(|c| c.toggle_hunk_line(hunk, side, line), cx)
            }
            OperationAction::SelectHunk(hunk) => {
                self.with_conflicts(cx, |c| {
                    c.select_hunk(hunk);
                });
                self.reveal_conflict_hunk();
            }
            OperationAction::NextOpenConflict => {
                self.with_conflicts(cx, |c| {
                    c.next_open();
                });
                self.reveal_conflict_hunk();
            }
            OperationAction::UndoConflict => self.with_conflicts(cx, |c| {
                c.undo();
            }),
            OperationAction::RedoConflict => self.with_conflicts(cx, |c| {
                c.redo();
            }),
            OperationAction::ToggleAncestor => {
                self.with_conflicts(cx, ConflictsModel::toggle_ancestor)
            }
            OperationAction::PreviousHunk | OperationAction::NextHunk => {
                let forward = matches!(action, OperationAction::NextHunk);
                self.with_conflicts(cx, |c| {
                    c.step_hunk(forward);
                });
                self.reveal_conflict_hunk();
            }
            OperationAction::SubmitConflicts => {
                let plan = self.operations.conflicts.as_ref().map(submit_plan);
                self.run_plan_at(self.conflict_target(), plan, cx);
            }
            OperationAction::CloseConflicts => {
                if self.guard_conflicts_choices(cx) {
                    self.forget_conflict_choices(cx);
                    self.operations.close_conflicts();
                }
            }
            OperationAction::ConfirmCloseConflicts => {
                self.operations.conflicts_leave_confirm = false;
                self.forget_conflict_choices(cx);
                if std::mem::take(&mut self.conflicts_leave_resumes) {
                    cx.emit(RepositoryEvent::Discarded);
                } else {
                    self.operations.close_conflicts();
                }
            }
            OperationAction::CancelCloseConflicts => {
                self.operations.conflicts_leave_confirm = false;
                cx.emit(RepositoryEvent::Kept);
            }
            OperationAction::ToggleStepMenu(index) => self.with_rebase(|d| d.toggle_menu(index)),
            OperationAction::SetStepAction(index, action) => {
                self.with_rebase(|d| d.set_action(index, action))
            }
            OperationAction::SelectStep(index) => self.with_rebase(|d| d.select_step(index)),
            OperationAction::DropStep(from, to) => self.with_rebase(|d| d.reorder(from, to)),
            OperationAction::MoveStep(index, direction) => {
                self.with_rebase(|d| d.move_step(index, direction))
            }
            OperationAction::ExecuteRebase => {
                let plan = self.operations.rebase.as_ref().map(RebaseDraft::execute);
                self.run_plan(plan, cx);
            }
            OperationAction::CancelRebase => self.operations.discard_rebase(),
        }
        cx.notify();
    }

    fn kept_path(&self, scope: &ConflictScope) -> PathBuf {
        match scope {
            ConflictScope::Worktree(path) => path.clone(),
            ConflictScope::Session(session) => PathBuf::from(&session.worktree_path),
            ConflictScope::Repository | ConflictScope::Stash(_) => self.path.clone(),
        }
    }

    fn keep_conflict_choices(&mut self, cx: &mut Context<Self>) {
        self.conflict_pause = Some(cx.spawn(async move |this: WeakEntity<Self>, cx| {
            cx.background_executor().timer(theme::CONFLICT_CHOICES_DEBOUNCE).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                let Some(conflicts) = &view.operations.conflicts else {
                    return;
                };
                let path = view.kept_path(conflicts.scope());
                match conflicts.kept_choices() {
                    Ok(kept) => view.write_conflict_choices(path, kept, cx),
                    Err(e) => view.report_operation_error(copy::CONFLICT_CHOICES_UNSAVED, &e, cx),
                }
            });
        }));
    }

    pub(super) fn forget_conflict_choices(&mut self, cx: &mut Context<Self>) {
        if let Some(conflicts) = &self.operations.conflicts {
            let path = self.kept_path(conflicts.scope());
            self.conflict_pause = None;
            self.write_conflict_choices(path, None, cx);
        }
    }

    pub(super) fn forget_ended_conflicts(&mut self, cx: &mut Context<Self>) {
        let ended = matches!(&self.state, RepositoryState::Ready(data) if data.operation().is_none())
            && self.working.change_counts().is_some_and(|counts| counts.conflicted == 0);
        if std::mem::replace(&mut self.conflicts_may_be_kept, !ended) && ended {
            self.conflict_pause = None;
            self.write_conflict_choices(self.path.clone(), None, cx);
        }
    }

    fn write_conflict_choices(
        &mut self,
        path: PathBuf,
        kept: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let previous = self.conflict_write.take();
        let (writing, finished) = self.runtime.keep_conflict_choices(path, kept, previous);
        self.conflict_write = Some(finished);
        self.spawn_restore(writing, cx, |view, outcome, cx| {
            if let Err(error) = outcome {
                view.report_operation_error(copy::CONFLICT_CHOICES_UNSAVED, &error, cx);
            }
        });
    }

    pub(super) fn finish_conflict_writes(&self) -> impl Future<Output = ()> + use<> {
        let mut writing = self.conflict_write.clone();
        async move {
            while let Some(last) = &mut writing
                && last.changed().await.is_ok()
            {}
        }
    }

    fn with_rebase<T>(&mut self, apply: impl FnOnce(&mut RebaseDraft) -> T) {
        if let Some(draft) = self.operations.rebase.as_mut() {
            apply(draft);
        }
    }

    fn with_conflicts<T>(
        &mut self,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut ConflictsModel) -> T,
    ) {
        if let Some(conflicts) = self.operations.conflicts.as_mut() {
            apply(conflicts);
            self.keep_conflict_choices(cx);
        }
    }

    fn pick_conflict(
        &mut self,
        pick: impl FnOnce(&mut ConflictsModel) -> bool,
        cx: &mut Context<Self>,
    ) {
        if self.operations.conflicts.as_mut().is_some_and(|conflicts| !pick(conflicts)) {
            self.refuse_operation(OperationRefusal::EditCrossesConflict, cx);
        }
        self.keep_conflict_choices(cx);
    }

    fn type_rebase_message(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(draft) = self.operations.rebase.as_mut() else {
            return;
        };
        if event.keystroke.modifiers.alt {
            let direction = match event.keystroke.key.as_str() {
                KEY_UP => Some(StepMove::Up),
                KEY_DOWN => Some(StepMove::Down),
                _ => None,
            };
            if let Some(direction) = direction
                && draft.move_selected(direction)
            {
                cx.notify();
            }
        }
    }

    fn rebase_typed_handler(&self, cx: &mut Context<Self>) -> ActionHandler<RebaseTyped> {
        let entity = cx.entity();
        Rc::new(move |typed: RebaseTyped, cx: &mut App| {
            entity.update(cx, |view, cx| {
                view.with_rebase(|draft| match typed {
                    RebaseTyped::Bounds(field, text) => {
                        draft.begin_bounds_edit(field);
                        draft.set_editing_text(text);
                    }
                    RebaseTyped::Step(index, text) => {
                        draft.begin_edit(index);
                        draft.set_editing_text(text);
                    }
                });
                cx.notify();
            })
        })
    }

    pub(super) fn ensure_history_reorder(&mut self, cx: &mut Context<Self>) {
        if !self.reorder_due {
            return;
        }
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        let branch = data.current_branch().map(str::to_owned);
        self.reorder_due = false;
        self.load_history_reorder(branch, cx);
    }

    fn load_history_reorder(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        let generation = self.reorder_loads.begin();
        let Some(branch) = branch else {
            self.history_reorder.refuse(ReorderReason::NoUpstream);
            return;
        };
        self.history_reorder.checking();
        let loading = self.runtime.history_reorder_preflight(self.path.clone(), branch);
        self.spawn_loading(
            copy::JOB_CHECKING_HISTORY_REORDER,
            loading,
            cx,
            move |view, outcome, cx| {
                if !view.reorder_loads.admits(generation) {
                    return;
                }
                match outcome {
                    Ok(preflight) => view.history_reorder.apply(preflight),
                    Err(error) => view.refuse_history_reorder_check(&error, cx),
                }
            },
        );
    }

    fn refuse_history_reorder_check(&mut self, error: &Error, cx: &mut Context<Self>) {
        self.history_reorder.refuse(ReorderReason::Unavailable);
        self.report_operation_error(copy::HISTORY_REORDER_CHECK_FAILED, error, cx);
    }

    pub(super) fn reorder_commits(&mut self, source: &str, target: &str, cx: &mut Context<Self>) {
        if source == target {
            return;
        }
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        let Some(branch) = data.current_branch().map(str::to_owned) else {
            return;
        };
        let gate = self.history_reorder.gate(reorder_block(&self.operations));
        if let Some(reason) = gate.refusal(source).or_else(|| gate.refusal(target)) {
            self.warn(reason.line(), None, cx);
            return;
        }
        let started = self.history_reorder.fingerprint();
        let generation = self.reorder_loads.begin();
        let checking = self.runtime.history_reorder_preflight(self.path.clone(), branch);
        let (source, target) = (source.to_owned(), target.to_owned());
        self.spawn_tracked(
            copy::JOB_CHECKING_HISTORY_REORDER,
            checking,
            cx,
            move |view, outcome, cx| {
                if !view.reorder_loads.admits(generation) {
                    return;
                }
                match outcome {
                    Ok(fresh) => {
                        let block = reorder_block(&view.operations);
                        match view.history_reorder.settle(started, fresh, block, &source, &target) {
                            ReorderOutcome::Plan(plan) => {
                                view.reorder_loads.begin();
                                view.history_reorder.checking();
                                view.run_plan(Some(plan), cx);
                            }
                            ReorderOutcome::Refused(reason) => view.warn(reason.line(), None, cx),
                        }
                    }
                    Err(error) => view.refuse_history_reorder_check(&error, cx),
                }
            },
        );
    }

    pub(super) fn move_selected_commit(
        &mut self,
        direction: CommitMoveDirection,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = self.graph_selected.clone() else {
            return;
        };
        self.ensure_history_reorder(cx);
        let gate = self.history_reorder.gate(reorder_block(&self.operations));
        match gate.neighbor(&source, direction) {
            Ok(target) => self.reorder_commits(&source, &target, cx),
            Err(reason) => self.warn(reason.line(), None, cx),
        }
    }

    fn run_plan(
        &mut self,
        plan: Option<Result<OperationPlan, OperationRefusal>>,
        cx: &mut Context<Self>,
    ) {
        self.run_plan_at(self.path.clone(), plan, cx);
    }

    fn run_plan_at(
        &mut self,
        path: PathBuf,
        plan: Option<Result<OperationPlan, OperationRefusal>>,
        cx: &mut Context<Self>,
    ) {
        match plan {
            Some(Ok(plan)) => self.spawn_plan_at(path, plan, cx),
            Some(Err(refusal)) => self.refuse_operation(refusal, cx),
            None => {}
        }
    }

    fn reveal_conflict_hunk(&self) {
        let cursor = self
            .operations
            .conflicts
            .as_ref()
            .and_then(ConflictsModel::selected)
            .map(ConflictFile::hunk_cursor);
        if let Some(cursor) = cursor {
            self.conflict_scrolls.hunks.scroll_to_item(cursor);
            let scrolls = &self.conflict_scrolls;
            for pane in [&scrolls.lines, &scrolls.ancestor, &scrolls.ours, &scrolls.theirs] {
                pane.set_offset(Point::default());
            }
        }
    }

    fn start_operation(&mut self, action: OperationAction, cx: &mut Context<Self>) {
        if action == OperationAction::CherryPick
            && self.graph_members.len() > 1
            && let Some(sha) = self.graph_members.members().first().cloned()
        {
            self.open_commit_menu(&sha, Point::default(), cx);
            self.context_action(ContextAction::Activate(ContextCommand::CherryPick), cx);
            return;
        }
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        let context = OperationContext {
            data,
            selected_ref: self.selected.as_deref(),
            selected_commit: self.graph_selected.as_deref(),
        };
        match action {
            OperationAction::Integrate => match context.integration_refs() {
                Ok(refs) => {
                    let (source, target) = (refs.source.to_owned(), refs.target.to_owned());
                    if self.close_panels(cx) {
                        self.spawn_preview(source, target, false, cx);
                    }
                }
                Err(refusal) => self.refuse_operation(refusal, cx),
            },
            OperationAction::Merge | OperationAction::MergeFastForwardOnly => {
                let plan = context.merge(action == OperationAction::MergeFastForwardOnly);
                self.run_plan(Some(plan), cx);
            }
            OperationAction::CherryPick => {
                let plan = context.cherry_pick();
                self.run_plan(Some(plan), cx);
            }
            OperationAction::Rebase => match context.rebase_bounds() {
                Ok((upstream, head)) => {
                    let ready = self.operations.rebase.is_some() || self.close_panels(cx);
                    if ready {
                        self.spawn_rebase_build(upstream, head, cx)
                    }
                }
                Err(refusal) => self.refuse_operation(refusal, cx),
            },
            _ => {
                if let Some(kind) = data.operation() {
                    match finish_plan(kind, action, None) {
                        Err(OperationRefusal::NoMergeSession) => {
                            self.spawn_merge_finish(action, None, cx)
                        }
                        plan => {
                            let written = self.step_message();
                            if action != OperationAction::Continue {
                                self.step_edit = None;
                            }
                            let plan = plan.map(|plan| plan.with_step_message(written));
                            self.run_plan(Some(plan), cx)
                        }
                    }
                }
            }
        }
    }

    pub(super) fn step_message(&self) -> Option<RebaseStepMessage> {
        let RepositoryState::Ready(data) = &self.state else { return None };
        if self.unfinished_operation() != Some(OperationKind::Rebase) {
            return None;
        }
        let waiting = data.waiting_step.listed()?.as_ref()?;
        match &self.step_edit {
            Some(edit) if edit.commit == waiting.commit => Some(edit.clone()),
            _ => Some(waiting.clone()),
        }
    }

    pub(super) fn refuse_operation(&mut self, refusal: OperationRefusal, cx: &mut Context<Self>) {
        self.warn(refusal.line(), None, cx);
    }

    pub(crate) fn report_operation_error(
        &mut self,
        summary: impl Into<SharedString>,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        self.report_operation_error_with_action(summary, error, None, cx);
    }

    pub(super) fn report_read_error(
        &mut self,
        summary: impl Into<SharedString>,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        if !is_endpoint_unsupported(error) {
            self.report_operation_error(summary, error, cx);
        }
    }

    pub(super) fn report_operation_error_with_action(
        &mut self,
        summary: impl Into<SharedString>,
        error: &Error,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = mutation_unavailable_reason(error) {
            self.mark_unavailable(reason, cx);
        }
        self.messages
            .update(cx, |messages, cx| messages.push_error_with_action(summary, error, action, cx));
        cx.notify();
    }

    pub(super) fn retry_action(
        &self,
        label: &'static str,
        cx: &Context<Self>,
        retry: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> ToastAction {
        let view = cx.entity().downgrade();
        let messages = self.messages.clone();
        ToastAction::new(label, move |_, cx| {
            if view.update(cx, |view, cx| retry(view, cx)).is_err() {
                let messages = messages.clone();
                cx.defer(move |cx| push_note(&messages, copy::RETRY_UNAVAILABLE, None, cx));
            }
        })
    }

    pub(super) fn announce(&mut self, line: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(MessageSeverity::Info, line, None, None, cx)
        });
    }

    pub(super) fn report_left_behind(
        &mut self,
        moved: Vec<(String, Option<String>)>,
        cx: &mut Context<Self>,
    ) {
        if moved.is_empty() {
            return;
        }
        self.inspect_left_behind(moved, cx, Self::offer_submodule_update);
    }

    fn inspect_left_behind(
        &mut self,
        moved: Vec<(String, Option<String>)>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<(Option<String>, SubmoduleInspection)>, &mut Context<Self>)
        + 'static,
    ) {
        let reads: Vec<_> = moved
            .into_iter()
            .map(|(submodule_path, earlier)| {
                let read = self.runtime.read_operation(
                    self.path.clone(),
                    ReadOperation::SubmoduleInspection { submodule_path },
                    ReadResult::into_inspect_submodule,
                );
                (earlier, read)
            })
            .collect();
        let inspecting = async move {
            let mut found = Vec::with_capacity(reads.len());
            for (earlier, read) in reads {
                found.push((earlier, read.await?));
            }
            Ok::<_, Error>(found)
        };
        self.spawn_tracked(copy::JOB_INSPECTING_SUBMODULE, inspecting, cx, |view, outcome, cx| {
            match outcome {
                Ok(found) => then(view, found, cx),
                Err(error) => {
                    view.report_operation_error(copy::SUBMODULE_INSPECT_FAILED, &error, cx)
                }
            }
        });
    }

    fn offer_submodule_update(
        &mut self,
        found: Vec<(Option<String>, SubmoduleInspection)>,
        cx: &mut Context<Self>,
    ) {
        let offered = left_in(&found, LeftBehind::Updatable);
        let names = |pairs: &[(String, Option<String>)]| -> Vec<String> {
            pairs.iter().map(|(path, _)| path.clone()).collect()
        };
        let alone = names(&left_in(&found, LeftBehind::LeftAlone));
        let line = copy::submodules_left(&names(&offered), &alone);
        let key = MessageKey {
            group: copy::SUBMODULES_LEFT_GROUP.to_owned(),
            kind: MessageKind::RepositorySubmodulesFailed,
            code: Some(self.path.display().to_string()),
        };
        let update = (!offered.is_empty()).then(|| {
            self.retry_action(copy::SUBMODULE_UPDATE, cx, move |view, cx| {
                view.update_left_behind(offered.clone(), cx)
            })
        });
        self.messages.update(cx, |messages, cx| messages.replace_warning(key, line, update, cx));
    }

    fn update_left_behind(
        &mut self,
        offered: Vec<(String, Option<String>)>,
        cx: &mut Context<Self>,
    ) {
        let wanted = offered.len();
        self.inspect_left_behind(offered, cx, move |view, found, cx| {
            let operations: Vec<_> = left_in(&found, LeftBehind::Updatable)
                .into_iter()
                .map(|(submodule_path, _)| MutationOperation::UpdateSubmoduleToRecordedCommit {
                    submodule_path,
                })
                .collect();
            if operations.len() < wanted {
                view.warn(copy::SUBMODULES_CHANGED, None, cx);
            }
            if !operations.is_empty() {
                let plan = OperationPlan {
                    operations,
                    job: copy::JOB_UPDATING_SUBMODULE,
                    failure: copy::SUBMODULE_UPDATE_FAILED,
                };
                view.spawn_plan(plan, cx);
            }
        });
    }

    pub(super) fn announce_local_changes(
        &mut self,
        returned: &shared_types::SwitchReturnOutcome,
        cx: &mut Context<Self>,
    ) {
        let line = copy::local_changes_detail(returned);
        if returned.keeps_stash() {
            self.warn(line, None, cx);
        } else {
            self.announce(line, cx);
        }
    }

    fn warn_leftover(&self, leftover: Option<&IntegrationLeftover>, cx: &mut Context<Self>) {
        let Some(leftover) = leftover else {
            return;
        };
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(
                MessageSeverity::Warning,
                copy::integration_leftover(&leftover.worktree_path),
                Some(leftover.reason.clone()),
                None,
                cx,
            )
        });
    }

    fn session_request(&self) -> Option<BranchIntegrationRequest> {
        let conflicts = self.operations.conflicts.as_ref()?;
        match conflicts.scope() {
            ConflictScope::Session(session) => Some(session.request.clone()),
            ConflictScope::Repository | ConflictScope::Stash(_) | ConflictScope::Worktree(_) => {
                None
            }
        }
    }

    fn conflict_target(&self) -> PathBuf {
        match self.operations.conflicts.as_ref().map(ConflictsModel::scope) {
            Some(ConflictScope::Worktree(path)) => path.clone(),
            _ => self.path.clone(),
        }
    }

    pub(super) fn spawn_plan(&mut self, plan: OperationPlan, cx: &mut Context<Self>) {
        let path = self.path.clone();
        self.spawn_plan_at(path, plan, cx);
    }

    pub(super) fn spawn_plan_at(
        &mut self,
        path: PathBuf,
        plan: OperationPlan,
        cx: &mut Context<Self>,
    ) {
        let OperationPlan { operations, job, failure } = plan;
        self.release_shown_stash(&operations);
        let ending = self
            .operations
            .conflicts
            .as_ref()
            .filter(|shown| {
                operations
                    .iter()
                    .any(|operation| ends_conflicts(operation, &self.path, &path, shown.scope()))
            })
            .map(|shown| shown.scope().clone());
        let request = self.session_request();
        let retry_operations = operations.clone();
        let retry_path = path.clone();
        let before = self.rewritten_from(&path, &operations);
        let working = self.runtime.mutate_all(path, operations);
        let ends_step = retry_operations.iter().any(|operation| {
            matches!(
                operation,
                MutationOperation::ContinueNativeRebase { .. }
                    | MutationOperation::SkipNativeRebase {}
                    | MutationOperation::AbortNativeRebase { .. }
            )
        });
        let merge_message = retry_operations.iter().find_map(|operation| match operation {
            MutationOperation::ContinueMerge { message, .. } => message.clone(),
            _ => None,
        });
        let (drafts, runtime) = (Rc::clone(&self.drafts), self.runtime.clone());
        let sent = self.composer.stored_draft().filter(|_| retry_path == self.shown_path());
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, job, working, cx).await;
            let merged = merge_message.filter(|_| {
                outcome.as_ref().is_ok_and(|results| {
                    let classified = classify_results(results, request.as_ref());
                    matches!(classified, OperationOutcome::Completed)
                })
            });
            let Some(view) = this.upgrade() else {
                if let Some(message) = &merged {
                    drafts.borrow_mut().note_committed(&retry_path, message, sent);
                    if let Err(error) = runtime.save_commit_draft(retry_path, None).await {
                        push_failure(&messages, copy::COMMIT_DRAFT_FAILED, &error, cx);
                    }
                }
                return;
            };
            view.update(cx, |view, cx| match outcome {
                Ok(results) => {
                    if let [MutationOperation::DeleteTag { name }] = retry_operations.as_slice()
                        && let [MutationResult::DeleteTag(object)] = results.as_slice()
                    {
                        view.find_tag_at_remotes(name, object, cx);
                    }
                    let integrated = results.iter().any(|result| {
                        matches!(
                            result,
                            MutationResult::ContinueBranchIntegrationMerge(
                                shared_types::BranchIntegrationOutcome::Applied { .. }
                            ) | MutationResult::ContinueBranchIntegrationRebase(
                                shared_types::BranchIntegrationOutcome::Applied { .. }
                            )
                        )
                    });
                    for changes in results.iter().filter_map(merge_local_changes) {
                        view.announce_local_changes(changes, cx);
                    }
                    let outcome = classify_results(&results, request.as_ref());
                    for leftover in results.iter().filter_map(integration_leftover) {
                        view.warn_leftover(Some(leftover), cx);
                    }
                    let discard = discard_capture(&results)
                        .map(|capture| (discard_summary(&retry_operations).text(), capture));
                    let ends = ending.as_ref().is_some_and(|scope| {
                        view.operations
                            .conflicts
                            .as_ref()
                            .is_some_and(|shown| shown.scope() == scope)
                    });
                    let completed = matches!(outcome, OperationOutcome::Completed);
                    if completed && ends_step {
                        view.step_edit = None;
                    }
                    if let Some(message) = &merged {
                        view.forget_committed_message(&retry_path, message, cx);
                    }
                    view.finish_plan_outcome(outcome, job, discard, ends, integrated, cx);
                    if completed {
                        view.announce_branches_above(before, cx);
                    }
                }
                Err(error) if gitvane_core::remote_routing::is_outcome_unknown(&error) => {
                    view.warn(copy::outcome_unknown(job), Some(error.to_string()), cx);
                }
                Err(error) => {
                    if retry_path == view.path {
                        let operations = retry_operations
                            .iter()
                            .map(|operation| match operation {
                                MutationOperation::MergeWithChanges { operation, .. } => {
                                    operation.as_ref().clone()
                                }
                                operation => operation.clone(),
                            })
                            .collect::<Vec<_>>();
                        if matches!(operations.as_slice(), [MutationOperation::StartMerge { .. }])
                            && view.integration_blocked(
                                crate::model::SwitchDialogOperation::Merge(Box::new(
                                    OperationPlan { operations, job, failure },
                                )),
                                &error,
                                cx,
                            )
                        {
                            return;
                        }
                    }
                    let prompt =
                        save_required_plan(&error, job, failure, &retry_operations, retry_path);
                    match prompt {
                        Some(prompt) if view.discard_prompt.is_none() => {
                            view.reload(cx);
                            view.reread_conflicts(cx);
                            view.open_discard_prompt(prompt, cx)
                        }
                        _ => {
                            view.report_operation_error(failure, &error, cx);
                            if !matches!(view.state, RepositoryState::Unavailable(_)) {
                                view.load_recoverable(cx);
                                view.reload(cx);
                                view.reread_conflicts(cx);
                            }
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn finish_plan_outcome(
        &mut self,
        outcome: OperationOutcome,
        job: &'static str,
        discard: Option<(String, DiscardCaptureOutcome)>,
        ends: bool,
        integrated: bool,
        cx: &mut Context<Self>,
    ) {
        self.load_recoverable(cx);
        self.reload(cx);
        match outcome {
            OperationOutcome::Completed => {
                self.close_finished(ends, cx);
                match discard {
                    Some((summary, capture)) => {
                        self.announce_discard(summary, &capture, self.path.clone(), cx)
                    }
                    None if integrated => self.announce(copy::INTEGRATION_APPLIED, cx),
                    None => self.announce(copy::job_finished(job), cx),
                }
            }
            OperationOutcome::HeadKept(detail) => {
                self.close_finished(ends, cx);
                let (severity, summary) = (MessageSeverity::Warning, copy::ABORT_KEPT_HEAD);
                self.messages.update(cx, |messages, cx| {
                    messages.push_severity(severity, summary, Some(detail), None, cx)
                });
            }
            OperationOutcome::Paused => self.announce(copy::REBASE_PAUSED, cx),
            OperationOutcome::Conflicted(session) => {
                let scope = match (session, self.operations.conflicts.as_ref()) {
                    (Some(session), _) => ConflictScope::Session(session),
                    (None, Some(conflicts)) => conflicts.scope().clone(),
                    (None, None) => ConflictScope::Repository,
                };
                self.warn(copy::INTEGRATION_CONFLICTED, None, cx);
                self.open_conflicts(scope, cx);
            }
        }
    }

    pub(super) fn spawn_merge_finish(
        &mut self,
        action: OperationAction,
        message: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let reading = self.runtime.merge_token(self.path.clone());
        let failure = match action {
            OperationAction::Abort => copy::ABORT_FAILED,
            _ => copy::CONTINUE_FAILED,
        };
        self.spawn_tracked(copy::JOB_LOADING_CONFLICTS, reading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(token) => {
                    let plan = finish_plan(OperationKind::Merge, action, token)
                        .map(|plan| plan.with_merge_message(message));
                    view.run_plan(Some(plan), cx);
                }
                Err(error) => view.report_operation_error(failure, &error, cx),
            }
        });
    }

    pub(super) fn spawn_preview(
        &mut self,
        source: String,
        target: String,
        honour_defaults: bool,
        cx: &mut Context<Self>,
    ) {
        let settings_loading = honour_defaults.then(|| self.runtime.branch_integration_settings());
        let loading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::PreviewBranchIntegration {
                source_ref: source,
                target_ref: Some(target),
            },
            ReadResult::into_preview_branch_integration,
        );
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let settings = match settings_loading {
                Some(loading) => {
                    match track(
                        &jobs,
                        &messages,
                        copy::JOB_LOADING_INTEGRATION_SETTINGS,
                        loading,
                        cx,
                    )
                    .await
                    {
                        Ok(settings) => Some(settings),
                        Err(error) => {
                            if let Some(view) = this.upgrade() {
                                view.update(cx, |view, cx| {
                                    view.report_operation_error(
                                        copy::INTEGRATION_SETTINGS_FAILED,
                                        &error,
                                        cx,
                                    )
                                });
                            }
                            return;
                        }
                    }
                }
                None => None,
            };
            let outcome =
                track(&jobs, &messages, copy::JOB_PREVIEWING_INTEGRATION, loading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(preview) => match IntegrationDialog::new(preview) {
                            Ok(dialog) => view.present_integration(dialog, settings, cx),
                            Err(refusal) => view.refuse_operation(refusal, cx),
                        },
                        Err(error) => view.report_operation_error(
                            copy::INTEGRATION_PREVIEW_FAILED,
                            &error,
                            cx,
                        ),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn present_integration(
        &mut self,
        mut dialog: IntegrationDialog,
        settings: Option<BranchIntegrationSettings>,
        cx: &mut Context<Self>,
    ) {
        let chosen = settings.as_ref().and_then(|settings| dialog.default_choice(settings)).filter(
            |operation| {
                *operation != shared_types::BranchIntegrationOperation::Rebase
                    || dialog.rewrite_warning().is_none()
            },
        );
        let Some(operation) = chosen else {
            self.operations.dialog = Some(dialog);
            self.integration_modal.open();
            return;
        };
        dialog.choose(operation);
        match dialog.confirm() {
            Ok(request) => self.spawn_integrate(request, cx),
            Err(refusal) => self.refuse_operation(refusal, cx),
        }
    }

    fn spawn_integrate(&mut self, request: BranchIntegrationRequest, cx: &mut Context<Self>) {
        let working = self.runtime.mutation_operation(
            self.path.clone(),
            MutationOperation::IntegrateBranches { request: request.clone() },
            MutationResult::into_integrate_branches,
        );
        self.spawn_tracked(copy::JOB_INTEGRATING, working, cx, move |view, outcome, cx| {
            match outcome {
                Ok(outcome) => match session_from_outcome(&outcome, &request) {
                    Some(session) => {
                        view.warn(copy::INTEGRATION_CONFLICTED, None, cx);
                        view.load_recoverable(cx);
                        view.open_conflicts(ConflictScope::Session(Box::new(session)), cx);
                    }
                    None => {
                        view.close_finished(false, cx);
                        view.warn_leftover(outcome.leftover(), cx);
                        view.announce(copy::INTEGRATION_APPLIED, cx);
                        view.load_recoverable(cx);
                        view.reload(cx);
                    }
                },
                Err(error) => view.report_operation_error(copy::INTEGRATION_FAILED, &error, cx),
            }
        });
    }

    pub(super) fn replace_conflicts(&mut self, scope: ConflictScope, cx: &mut Context<Self>) {
        if self.guard_conflicts_choices(cx) {
            self.open_conflicts(scope, cx);
        }
    }

    fn close_finished(&mut self, ends_conflicts: bool, cx: &mut Context<Self>) {
        if ends_conflicts {
            self.forget_conflict_choices(cx);
        }
        self.operations.close_finished(ends_conflicts);
        if !ends_conflicts {
            self.reread_conflicts(cx);
        }
    }

    fn reread_conflicts(&mut self, cx: &mut Context<Self>) {
        let open = self.operations.conflicts.as_ref().map(ConflictsModel::scope).cloned();
        match open {
            Some(ConflictScope::Session(session)) if session.pause.is_some() => {
                self.reread_session(session, cx)
            }
            Some(scope) => self.open_conflicts(scope, cx),
            None => {}
        }
    }

    // see NGG-4439: a refused later pick leaves the panel with an old pause.
    fn reread_session(&mut self, open: Box<BranchIntegrationSession>, cx: &mut Context<Self>) {
        let loading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::BranchIntegrationSessions {},
            ReadResult::into_branch_integration_sessions,
        );
        self.spawn_loading(copy::JOB_LOADING_SESSIONS, loading, cx, move |view, outcome, cx| {
            let sessions = match outcome {
                Ok(sessions) => sessions,
                Err(error) => {
                    return view.report_operation_error(copy::SESSIONS_LOAD_FAILED, &error, cx);
                }
            };
            let fresh = sessions.iter().find(|fresh| {
                fresh.request == open.request
                    && fresh.source_worktree_path == open.source_worktree_path
            });
            let fresh = fresh.cloned();
            view.operations.sessions = sessions;
            view.operations.session_abort = None;
            let shown = view.operations.conflicts.as_ref().map(ConflictsModel::scope);
            if shown != Some(&ConflictScope::Session(open)) {
                return;
            }
            match fresh {
                Some(session) => view.open_conflicts(ConflictScope::Session(Box::new(session)), cx),
                None => view.operations.close_conflicts(),
            }
        });
    }

    pub(crate) fn open_release_conflict(
        &mut self,
        request: BranchIntegrationRequest,
        cx: &mut Context<Self>,
    ) {
        let loading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::BranchIntegrationSessions {},
            ReadResult::into_branch_integration_sessions,
        );
        self.spawn_loading(copy::JOB_LOADING_SESSIONS, loading, cx, move |view, outcome, cx| {
            let sessions = match outcome {
                Ok(sessions) => sessions,
                Err(error) => {
                    return view.report_operation_error(copy::SESSIONS_LOAD_FAILED, &error, cx);
                }
            };
            let found = sessions.iter().find(|session| session.request == request).cloned();
            view.operations.sessions = sessions;
            if let Some(session) = found {
                view.replace_conflicts(ConflictScope::Session(Box::new(session)), cx);
            }
        });
    }

    fn open_conflicts(&mut self, scope: ConflictScope, cx: &mut Context<Self>) {
        let epoch = self.operations.begin_conflicts_load();
        let loading = match &scope {
            ConflictScope::Repository | ConflictScope::Stash(_) => {
                self.runtime.merge_conflicts(self.path.clone())
            }
            ConflictScope::Worktree(path) => self.runtime.merge_conflicts(path.clone()),
            ConflictScope::Session(session) => {
                let session: BranchIntegrationSession = (**session).clone();
                self.runtime.session_conflicts(self.path.clone(), session)
            }
        };
        let kept = self.runtime.conflict_choices(self.kept_path(&scope));
        let loading = async move { Ok((loading.await?, kept.await)) };
        self.spawn_tracked(copy::JOB_LOADING_CONFLICTS, loading, cx, move |view, outcome, cx| {
            match outcome {
                Ok((conflicts, kept)) => {
                    let open = view.operations.conflicts.as_ref();
                    let fresh = open.is_none_or(|open| *open.scope() != scope);
                    if !view.operations.finish_conflicts_load(epoch, scope, &conflicts) {
                        return;
                    }
                    let lost = view.operations.take_lost_choices();
                    if !lost.is_empty() {
                        let step = copy::conflict_choices_lost(&lost);
                        view.messages.update(cx, |messages, cx| {
                            messages.push_next_step(copy::CONFLICT_CHOICES_LOST, step, None, cx)
                        });
                    }
                    let restored = kept.and_then(|kept| {
                        let open = view.operations.conflicts.as_mut();
                        if let Some((open, kept)) = open.zip(kept.filter(|_| fresh)) {
                            open.restore_choices(&kept)?;
                        }
                        view.keep_conflict_choices(cx);
                        Ok(())
                    });
                    if let Err(error) = restored {
                        view.report_operation_error(copy::CONFLICT_CHOICES_UNREAD, &error, cx);
                    }
                    view.dismiss_commit_card(cx);
                    view.settle_hover(None, cx);
                }
                Err(error) => view.report_operation_error(copy::CONFLICTS_LOAD_FAILED, &error, cx),
            }
        });
    }

    pub(super) fn spawn_rebase_build(
        &mut self,
        upstream: String,
        head: String,
        cx: &mut Context<Self>,
    ) {
        let planning = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::BuildRebase { upstream_oid: upstream.clone(), head_oid: head.clone() },
            ReadResult::into_build_rebase_plan,
        );
        let previewing = self.runtime.preview_destructive(
            self.path.clone(),
            shared_types::DestructiveOperation::RewriteRange {
                upstream_oid: Some(upstream),
                head_oid: head,
            },
        );
        let loading = async move {
            let plan = planning.await?;
            Ok((plan, previewing.await))
        };
        let epoch = self.operations.build_epoch;
        self.spawn_tracked(copy::JOB_BUILDING_REBASE, loading, cx, move |view, outcome, cx| {
            if view.operations.build_epoch != epoch {
                return;
            }
            match outcome {
                Ok((plan, preview)) => {
                    let consequence = view.read_destructive_consequence(preview, true, cx);
                    match RebaseDraft::new(plan).map(|mut draft| {
                        draft.consequence = consequence;
                        draft
                    }) {
                        Ok(draft) if view.operations.rebase.is_some() => {
                            view.operations.replacement = Some(draft)
                        }
                        Ok(draft) => {
                            view.operations.rebase = Some(draft);
                            view.rebase_modal.open();
                        }
                        Err(refusal) => view.refuse_operation(refusal, cx),
                    }
                }
                Err(Error::RebaseRangeEmpty) => view.announce(copy::REBASE_NOTHING_TO_REBASE, cx),
                Err(error) => view.report_operation_error(copy::REBASE_BUILD_FAILED, &error, cx),
            }
        });
    }

    fn spawn_more_commits(&mut self, cx: &mut Context<Self>) {
        let Some(page) =
            self.operations.dialog.as_mut().and_then(IntegrationDialog::begin_page_load)
        else {
            return;
        };
        let loading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::BranchIntegrationMovedCommits {
                source_oid: page.source_oid.clone(),
                target_oid: page.target_oid.clone(),
                offset: page.offset,
                limit: INTEGRATION_COMMIT_PAGE_SIZE,
            },
            ReadResult::into_branch_integration_moved_commits,
        );
        self.spawn_tracked(
            copy::JOB_LOADING_MOVED_COMMITS,
            loading,
            cx,
            move |view, outcome, cx| {
                let loaded = outcome.as_ref().ok().cloned();
                if let Some(dialog) = view.operations.dialog.as_mut() {
                    dialog.finish_page_load(&page, loaded);
                }
                if let Err(error) = outcome {
                    view.report_operation_error(copy::INTEGRATION_COMMITS_FAILED, &error, cx);
                }
            },
        );
    }

    pub(super) fn finish_operation_job_on_release(&self, cx: &mut Context<Self>) {
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        cx.on_release(move |view, cx| {
            if let Some((id, ..)) = view.operations.job
                && let Err(error) =
                    jobs.update(cx, |jobs, cx| jobs.finish(id, JobOutcome::Cancelled, cx))
            {
                push_note(&messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
            }
        })
        .detach();
    }

    pub(super) fn job_action(
        &self,
        label: &'static str,
        cx: &Context<Self>,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> JobAction {
        let view = cx.entity().downgrade();
        let messages = self.messages.clone();
        JobAction {
            label,
            run: Rc::new(move |cx| {
                if view.update(cx, |view, cx| run(view, cx)).is_err() {
                    let messages = messages.clone();
                    cx.defer(move |cx| push_note(&messages, copy::RETRY_UNAVAILABLE, None, cx));
                }
            }),
        }
    }

    pub(super) fn sync_operation_job(&mut self, cx: &mut Context<Self>) {
        let data = match &self.state {
            RepositoryState::Ready(data) => Some(data),
            _ => None,
        };
        let current = data.and_then(|data| {
            let there = self.pick_already_there();
            let offered: Vec<_> = data
                .job_actions()
                .filter(|(_, action)| !(there && *action == OperationAction::Continue))
                .collect();
            data.operation().map(|kind| (kind, data.open_sequence, there, offered))
        });
        let tracked = self.operations.job;
        if tracked.map(|(_, kind, sequence, there)| (kind, sequence, there))
            == current.as_ref().map(|(kind, sequence, there, _)| (*kind, *sequence, *there))
        {
            return;
        }
        let kept = tracked
            .filter(|(_, kind, ..)| current.as_ref().is_some_and(|(next, ..)| next == kind))
            .map(|(id, ..)| id);
        if let Some((id, ..)) = self.operations.job.take()
            && kept.is_none()
            && let Err(error) =
                self.jobs.update(cx, |jobs, cx| jobs.finish(id, JobOutcome::Finished, cx))
        {
            push_note(&self.messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
        }
        let Some((kind, sequence, there, offered)) = current else {
            return;
        };
        let actions: Vec<_> = offered
            .into_iter()
            .map(|(label, action)| {
                self.job_action(label, cx, move |view, cx| view.operation_action(action, cx))
            })
            .collect();
        let label = copy::operation_job_label(kind.job_label(), &self.repository_label);
        let id = self.jobs.update(cx, |jobs, cx| match kept {
            Some(id) => jobs.revise(id, label, actions, cx).map(|()| id),
            None => Ok(jobs.start_waiting(label, actions, cx)),
        });
        match id {
            Ok(id) => self.operations.job = Some((id, kind, sequence, there)),
            Err(error) => {
                push_note(&self.messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx)
            }
        }
    }

    pub(super) fn pick_already_there(&self) -> bool {
        let RepositoryState::Ready(data) = &self.state else {
            return false;
        };
        data.operation() == Some(OperationKind::CherryPick)
            && data.open_sequence.is_none()
            && self.working.staged_count() == 0
            && self.working.change_counts().is_some_and(|counts| counts.conflicted == 0)
    }

    pub(super) fn offered_operations(&self) -> OfferedOperations {
        match &self.state {
            RepositoryState::Ready(data) => {
                data.offered_operations(self.pick_already_there(), self.loose_conflicts())
            }
            _ => OfferedOperations::default(),
        }
    }

    pub(super) fn state_item(&self, space: ToolbarSpace, cx: &mut Context<Self>) -> Option<Div> {
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let handler = self.operation_handler(cx);
        let bisect = self.bisect_item(cx);
        let loose = data.operation().is_none() && bisect.is_none();
        let operation = STOPPED_ACTIONS
            .into_iter()
            .zip(self.offered_operations())
            .filter(|(_, offered)| *offered)
            .map(|((slug, label, action), _)| StateAction {
                id: operation_button_id(slug),
                label: label.into(),
                on_click: action_press(&handler, action),
                primary: action == OperationAction::Continue || loose,
            });
        let (selector, line, actions) = match bisect {
            Some((line, actions)) => {
                (BISECT_BAR_SELECTOR, line, actions.into_iter().chain(operation).collect())
            }
            None => {
                let actions: Vec<StateAction> = operation.collect();
                if actions.is_empty() {
                    return None;
                }
                let line =
                    data.operation().map_or(copy::CONFLICTS_UNRESOLVED, OperationKind::job_label);
                (OPERATIONS_BAR_SELECTOR, line.into(), actions)
            }
        };
        let confirmation = data
            .operation()
            .filter(|_| self.operations.confirming_abort && data.abort_discards())
            .map(|kind| sequence_abort(kind, &handler));
        let continues = operation_button_id(OPERATION_CONTINUE_SLUG);
        let mut shown = 0;
        let (primary, rest): (Vec<_>, Vec<_>) = actions.into_iter().partition(|action| {
            let room = space.action_text() || shown < theme::STATE_TIGHT_BUTTONS;
            let keep = action.primary && (room || action.id == continues);
            shown += usize::from(keep);
            keep
        });
        let history = [
            (false, REPOSITORY_UNDO_ID, copy::UNDO_LABEL, OperationAction::Undo),
            (true, REPOSITORY_REDO_ID, copy::REDO_LABEL, OperationAction::Redo),
        ];
        let folded = !space.command_text() && self.undo_unavailable_reason().is_none();
        let rest = rest.into_iter().chain(history.into_iter().filter(|_| folded).map(
            |(redo, id, label, action)| StateAction {
                id: id.into(),
                label: label.into(),
                on_click: action_press_if(
                    self.undo.confirmation.is_none() && self.undo.step(redo).is_ok(),
                    &handler,
                    action,
                ),
                primary: false,
            },
        ));
        let view = cx.entity();
        let items = rest
            .filter_map(|StateAction { id, label, on_click, .. }| {
                let (run, view) = (on_click?, view.clone());
                Some(OverflowItem {
                    id,
                    label,
                    selected: None,
                    on_click: Box::new(move |event, window, cx| {
                        view.update(cx, |view, cx| view.dismiss_row_menu(cx));
                        run(event, window, cx)
                    }),
                })
            })
            .collect();
        let menu = self.row_menu(STATE_MENU_ID, copy::STATE_MENU, items, cx);
        Some(stopped_item(selector, line, primary, menu).children(confirmation))
    }

    fn loose_conflicts(&self) -> bool {
        matches!(&self.state, RepositoryState::Ready(data) if data.operation().is_none())
            && self.working.change_counts().is_some_and(|counts| counts.conflicted > 0)
    }

    fn abort_discards(&self) -> bool {
        matches!(&self.state, RepositoryState::Ready(data) if data.abort_discards())
    }

    fn conflict_result_field(&self, cx: &mut Context<Self>) -> Option<TextInput> {
        let file = self.operations.conflicts.as_ref()?.selected()?;
        let text = file.editor.as_ref().filter(|_| file.choice.is_none())?.text();
        let language = syntax_language(&file.path);
        let entity = cx.entity();
        Some(
            text_input(
                CONFLICT_RESULT_EDITOR_ID,
                &text,
                copy::CONFLICT_RESULT_PLACEHOLDER,
                move |edited, _, cx| {
                    entity.update(cx, |view, cx| {
                        if let Some(conflicts) = view.operations.conflicts.as_mut() {
                            conflicts.edit_result(edited);
                            view.keep_conflict_choices(cx);
                            cx.notify();
                        }
                    })
                },
            )
            .language(language),
        )
    }

    pub(super) fn operation_panels(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let RepositoryState::Ready(data) = &self.state else {
            return Vec::new();
        };
        let handler = self.operation_handler(cx);
        let mut panels = Vec::new();
        if let Some(dialog) = &self.operations.dialog {
            panels.push(gpui::div().child(integration_dialog(
                dialog,
                &self.integration_modal.focus,
                &handler,
            )));
        }
        if let Some(conflicts) = &self.operations.conflicts {
            let panel = conflicts_panel(
                conflicts,
                &handler,
                self.conflict_result_field(cx),
                &self.conflict_scrolls,
                conflicts.sides_swapped(data.operation()),
            )
            .track_focus(&self.conflicts_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.conflicts_focus, cx)
                }),
            )
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, _, cx| this.conflict_panel_key(event, cx)),
            );
            panels.push(panel);
        }
        if let Some(draft) = &self.operations.rebase {
            let dirty = draft.dirty();
            let body = rebase_panel(
                draft,
                self.operations.replacement.is_some(),
                &handler,
                &self.rebase_typed_handler(cx),
            )
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .scroll_y(crate::element_ids::REBASE_PANEL_SELECTOR);
            let escape = handler.clone();
            let modal = crate::organisms::modal_shell(
                &crate::organisms::ModalShell {
                    selector: crate::element_ids::REBASE_MODAL_SELECTOR,
                    width_px: theme::FORM_DIALOG_WIDTH_PX,
                    height_px: theme::REBASE_MODAL_HEIGHT_PX,
                    focus: &self.rebase_modal.focus,
                },
                crate::organisms::ModalSections {
                    header: gpui::div(),
                    toolbar: gpui::div(),
                    body: gpui::div().flex().flex_col().flex_1().min_h_0().child(body),
                    footer: crate::organisms::modal_footer()
                        .h(gpui::px(theme::REBASE_FOOTER_HEIGHT_PX))
                        .flex_shrink_0()
                        .children(dirty.then_some(copy::REBASE_EDITED_ESCAPE_HINT)),
                },
                move |_: &KeyDownEvent, _, cx| {
                    if !dirty {
                        escape(OperationAction::CancelRebase, cx)
                    }
                },
            );
            panels.push(gpui::div().child(modal).on_key_down(cx.listener(
                |this, event: &KeyDownEvent, _, cx| this.type_rebase_message(event, cx),
            )));
        }
        if !self.operations.recoveries.is_empty() {
            panels.push(paused_rebases(
                &recovery_rows(&self.operations.recoveries),
                self.operations.abort_confirmation,
                &handler,
            ));
        }
        if !self.operations.sessions.is_empty() {
            panels.push(recovered_sessions(
                &session_rows(&self.operations.sessions),
                self.operations.session_abort,
                &handler,
            ));
        }
        panels
    }

    pub(super) fn operation_handler(
        &self,
        cx: &mut Context<Self>,
    ) -> ActionHandler<OperationAction> {
        Self::bind(&cx.entity(), Self::operation_action)
    }

    fn conflict_panel_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = &event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        let Some(conflicts) = self.operations.conflicts.as_mut() else {
            return;
        };
        let handled = match (modifiers.secondary(cx), modifiers.shift, key) {
            (true, false, KEY_Z) => conflicts.undo(),
            (true, true, KEY_Z) => conflicts.redo(),
            (true, false, KEY_RIGHT) => conflicts.next_open(),
            _ => false,
        };
        if handled {
            self.keep_conflict_choices(cx);
            self.reveal_conflict_hunk();
            cx.notify();
        }
    }

    pub(super) fn conflicts_leave_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.operations.conflicts_leave_confirm {
            return None;
        }
        Some(conflicts_leave_modal(&self.conflicts_leave.focus, &self.operation_handler(cx)))
    }
}
