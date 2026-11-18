use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClipboardItem, Context, Div, KeyDownEvent, Window, div, px};
use shared_errors::Result;
use shared_types::{AgentWorktreeLease, MergeCleanupRecoveryOutcome, StagedPathStatus, StashEntry};
use workspace_runtime::mutations::MutationResult;

use super::{LEASES_MESSAGE_GROUP, RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::{FieldKey, field_key};
use crate::copy;
use crate::messages::{MessageKind, MessageSeverity, ToastAction};
use crate::model::{
    BRANCH_INPUT, BranchStart, ConsequenceRead, ConsequenceRequest, Listing, ManagementAction,
    ManagementBatch, ManagementInput, ManagementModel, ManagementPlan, ManagementRefusal,
    ManagementTab, RepositorySettingsTab, RepositorySubview, SubtreeMode, branch_busy_blocker,
};
use crate::organisms::{
    BranchDeleteForm, ManagementForm, ManagementHandler, branch_delete_form, health_base_picker,
    management_form, management_panel, management_toolbar, submodule_inspector,
};
use crate::runtime::RuntimeFuture;
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

impl RepositoryView {
    pub(super) fn management_action(&mut self, action: ManagementAction, cx: &mut Context<Self>) {
        match action {
            ManagementAction::Open(tab) => {
                if let RepositoryState::Ready(data) = &self.state {
                    self.management.set_remotes(data.remotes.clone());
                }
                self.show_subview(RepositorySubview::History, cx);
                self.close_panels();
                self.management.open(tab);
                self.load_management(tab, cx);
            }
            ManagementAction::Close => {
                self.management.close();
                self.settings.close();
            }
            ManagementAction::AddWorktree => {
                self.spawn_or_refuse(self.management.add_worktree(&self.path), cx)
            }
            ManagementAction::CreateBranch => {
                self.spawn_or_refuse(self.management.create_branch(self.branch_start()), cx)
            }
            ManagementAction::ChooseDeleteBranch(index) => {
                if let Some(name) = self.deletable_branch_names().into_iter().nth(index) {
                    self.management.choose_delete_target(name);
                }
            }
            ManagementAction::ToggleDeleteConfirm => self.management.toggle_delete_confirmed(),
            ManagementAction::DeleteBranch => {
                let plan = match &self.state {
                    RepositoryState::Ready(data) => {
                        self.management.delete_branch(&data.deletable_branches())
                    }
                    _ => return self.refuse_management(copy::REPOSITORY_UNAVAILABLE, cx),
                };
                self.spawn_or_refuse(plan, cx)
            }
            ManagementAction::AddRemote => self.spawn_or_refuse(self.management.add_remote(), cx),
            ManagementAction::RenameRemote(index) => {
                self.spawn_or_refuse(self.management.rename_remote(index), cx)
            }
            ManagementAction::RemoveRemote(index) => self.management.request_remote_removal(index),
            ManagementAction::SaveStash => {
                let plan = self.management.save_stash();
                self.spawn_management_plan(plan, cx);
            }
            ManagementAction::RemoveWorktree(index) => self.management.request_removal(index),
            ManagementAction::RemoveWorktreeWithBranch(index) => {
                if let Some(request) = self.management.request_removal_with_branch(index) {
                    self.load_consequence(request, cx);
                }
            }
            ManagementAction::PruneWorktrees => self.management.request_prune(),
            ManagementAction::BreakLease(index) => self.management.request_lease_break(index),
            ManagementAction::SetWorktreeLock(index, locked) => {
                match self.management.lock_plan(index, locked) {
                    Some(plan) => self.spawn_management_plan(plan, cx),
                    None => self.refuse_management(copy::WORKTREE_LEASE_REFUSAL, cx),
                }
            }
            ManagementAction::DropStash(index) => self.management.request_drop(index),
            ManagementAction::RemoveBranch(index) => self.management.request_branch_removal(index),
            ManagementAction::PopStash(index) => {
                self.plan_stash(index, ManagementModel::pop_stash, cx)
            }
            ManagementAction::ToggleHealthSelection(index) => {
                self.management.toggle_health_selection(index)
            }
            ManagementAction::RemoveSelected => self.management.request_selected_removal(),
            ManagementAction::OpenHealthGraph(index) => match self.management.health_tip(index) {
                Some(oid) => self.reveal_commit(&oid, cx),
                None => self.refuse_management(copy::HEALTH_NO_TIP, cx),
            },
            ManagementAction::SetHealthBaseMenu(true) => match &self.state {
                RepositoryState::Ready(data) => self.management.open_base_menu(&data.branches),
                _ => self.refuse_management(copy::REPOSITORY_UNAVAILABLE, cx),
            },
            ManagementAction::SetHealthBaseMenu(false) => self.management.close_base_menu(),
            ManagementAction::PickHealthBase(index) => {
                if self.management.choose_base(index) {
                    self.management_action(ManagementAction::Open(ManagementTab::BranchHealth), cx)
                } else {
                    self.management.close_base_menu();
                    self.refuse_management(copy::HEALTH_BASE_UNKNOWN, cx);
                }
            }
            ManagementAction::SetStaleDays => match self.management.apply_stale_days() {
                Ok(()) => {
                    self.management_action(ManagementAction::Open(ManagementTab::BranchHealth), cx)
                }
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            ManagementAction::ApplyStash(index) => {
                self.plan_stash(index, ManagementModel::apply_stash, cx)
            }
            ManagementAction::InspectSubmodule(index) => {
                if let Some(path) = self.management.submodule_path(index) {
                    self.inspect_submodule(path, cx);
                }
            }
            ManagementAction::InitSubmodule(_)
            | ManagementAction::SyncSubmoduleUrl(_)
            | ManagementAction::UpdateSubmodule(_) => {
                if let Some(plan) = self.management.submodule_plan(action) {
                    self.spawn_management_plan(plan, cx);
                }
            }
            ManagementAction::RemoveSubmodule(index) => {
                self.management.request_submodule_removal(index)
            }
            ManagementAction::OpenSubmodule(index) => {
                if let Some(workdir) = self.management.submodule_workdir(index) {
                    cx.emit(RepositoryEvent::OpenSubmodule(self.path.join(workdir)));
                }
            }
            ManagementAction::CloseInspection => self.management.close_inspection(),
            ManagementAction::CopyOid(field) => {
                if let Some(oid) = self.management.inspector_copy(field) {
                    cx.write_to_clipboard(ClipboardItem::new_string(oid));
                }
            }
            ManagementAction::PullSubtree(index) => {
                self.act_on_subtree(SubtreeMode::Pull, index, cx)
            }
            ManagementAction::PushSubtree(index) => {
                self.act_on_subtree(SubtreeMode::Push, index, cx)
            }
            ManagementAction::SubmitSubtree => {
                self.spawn_or_refuse(self.management.submit_subtree(), cx)
            }
            ManagementAction::RefreshSubmodules => self.reload(cx),
            ManagementAction::AddSubtree => self.spawn_or_refuse(self.management.add_subtree(), cx),
            ManagementAction::ToggleSubtreeForm => self.management.toggle_subtree_form(),
            ManagementAction::CopySubtreeSplit(index) => self.copy_subtree_oid(index, false, cx),
            ManagementAction::CopySubtreeLastSync(index) => self.copy_subtree_oid(index, true, cx),
            ManagementAction::Confirm => {
                if self.management.pending_blocked() {
                    let refusal = self.management.pending_refusal();
                    self.management.cancel();
                    self.refuse_management(refusal, cx);
                    cx.notify();
                    return;
                }
                if let Some(lease_id) = self.management.take_lease_break() {
                    self.spawn_lease_break(lease_id, cx);
                    cx.notify();
                    return;
                }
                if let Some(selected) = self.management.confirm_selected_removal() {
                    match selected {
                        Ok(batch) => self.spawn_management_batch(batch, cx),
                        Err(refusal) => self.refuse_management(refusal.line(), cx),
                    }
                } else {
                    let plan = match &self.state {
                        RepositoryState::Ready(data) => self.management.confirm(&data.stashes),
                        _ => None,
                    };
                    if let Some(plan) = plan {
                        self.spawn_management_plan(plan, cx);
                    }
                }
            }
            ManagementAction::FocusField(field) => self.management.focus_field(field),
            ManagementAction::ToggleOption => self.management.toggle_option(),
            ManagementAction::OpenWorktree(index) => {
                match self.management.worktree_path(index).map(PathBuf::from) {
                    Some(path) => cx.emit(RepositoryEvent::Open(path)),
                    None => self.refuse_management(copy::REFUSAL_WORKTREE_MISSING, cx),
                }
            }
            ManagementAction::WorktreeMenu(index, position) => {
                let target =
                    self.management.worktree_target(index).ok_or(copy::REFUSAL_TARGET_CHANGED);
                self.open_context_menu(target, position, cx);
            }
            ManagementAction::Cancel => self.management.cancel(),
        }
        cx.notify();
    }

    fn act_on_subtree(&mut self, mode: SubtreeMode, index: usize, cx: &mut Context<Self>) {
        match self.management.draft_subtree(mode, index) {
            Ok(true) => cx.notify(),
            Ok(false) => self.spawn_or_refuse(self.management.submit_subtree(), cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn copy_subtree_oid(&mut self, index: usize, last_sync: bool, cx: &mut Context<Self>) {
        match self.management.subtree_oid(index, last_sync) {
            Ok(oid) => cx.write_to_clipboard(ClipboardItem::new_string(oid)),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    pub(super) fn load_management(&mut self, tab: ManagementTab, cx: &mut Context<Self>) {
        match tab {
            ManagementTab::Worktrees => self.load_leases(cx),
            ManagementTab::Stashes
            | ManagementTab::Submodules
            | ManagementTab::Subtrees
            | ManagementTab::Remotes => {}
            ManagementTab::BranchHealth => {
                let base = match &self.state {
                    RepositoryState::Ready(data) => self
                        .management
                        .health_base()
                        .filter(|base| data.branches.iter().any(|branch| branch.full_name == *base))
                        .map(str::to_owned)
                        .or_else(|| data.head_branch().map(|branch| branch.full_name.clone())),
                    _ => None,
                };
                match base {
                    Some(base_ref) => {
                        let reading = self.runtime.branch_hygiene(
                            self.path.clone(),
                            base_ref,
                            self.management.stale_after_days(),
                        );
                        self.spawn_management_read(
                            copy::JOB_LOADING_BRANCH_HEALTH,
                            copy::BRANCH_HEALTH_LOAD_FAILED,
                            reading,
                            ManagementModel::set_hygiene,
                            cx,
                        );
                    }
                    None => {
                        self.management.close();
                        self.refuse_management(copy::HEALTH_NO_BASE, cx);
                    }
                }
            }
        }
    }

    pub(super) fn plan_stash(
        &mut self,
        index: usize,
        plan: fn(&[StashEntry], usize) -> Option<ManagementPlan>,
        cx: &mut Context<Self>,
    ) {
        if let RepositoryState::Ready(data) = &self.state
            && let Some(plan) = plan(&data.stashes, index)
        {
            self.spawn_management_plan(plan, cx);
        }
    }

    pub(super) fn branch_form_start(&self) -> Option<String> {
        self.graph_selected.clone().or_else(|| match &self.state {
            RepositoryState::Ready(data) => {
                data.head_branch().map(|branch| branch.target_sha.clone())
            }
            _ => None,
        })
    }

    pub(super) fn has_deletable_branch(&self) -> bool {
        !self.deletable_branch_names().is_empty()
    }

    fn deletable_branch_names(&self) -> Vec<String> {
        match &self.state {
            RepositoryState::Ready(data) => {
                data.deletable_branches().into_iter().map(|branch| branch.name.clone()).collect()
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn branch_popover(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let create = self.management_form(window, cx)?;
        let choices = self.deletable_branch_names();
        let delete = branch_delete_form(
            BranchDeleteForm {
                choices: &choices,
                selected: self.management.delete_target(),
                confirmed: self.management.delete_confirmed(),
            },
            &self.management_handler(cx),
        );
        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p(px(theme::MENU_PADDING_PX))
                .child(create)
                .child(delete)
                .into_any_element(),
        )
    }

    fn branch_start(&self) -> BranchStart {
        match &self.graph_selected {
            Some(oid) => BranchStart::Commit(oid.clone()),
            None => BranchStart::Head,
        }
    }

    pub(super) fn refuse_management(&mut self, line: &'static str, cx: &mut Context<Self>) {
        self.warn(line, None, cx);
    }

    fn push_management_lines(
        &mut self,
        severity: MessageSeverity,
        summary: &'static str,
        lines: &[String],
        cx: &mut Context<Self>,
    ) {
        self.messages.update(cx, |messages, cx| messages.push_lines(severity, summary, lines, cx));
    }

    fn spawn_management_read<T: Send + 'static>(
        &mut self,
        job: &'static str,
        failure: &'static str,
        reading: RuntimeFuture<T>,
        apply: fn(&mut ManagementModel, T),
        cx: &mut Context<Self>,
    ) {
        self.spawn_tracked(job, reading, cx, move |view, outcome, cx| match outcome {
            Ok(value) => apply(&mut view.management, value),
            Err(error) => view.report_operation_error(failure, &error, cx),
        });
    }

    fn inspect_submodule(&mut self, path: String, cx: &mut Context<Self>) {
        let reading = self.runtime.inspect_submodule(self.path.clone(), path.clone());
        let view = cx.entity().downgrade();
        let messages = self.messages.clone();
        self.spawn_tracked(
            copy::JOB_INSPECTING_SUBMODULE,
            reading,
            cx,
            move |this, outcome, cx| match outcome {
                Ok(inspection) => this.management.set_inspection(inspection),
                Err(error) => {
                    let retry = ToastAction::new(copy::SUBMODULE_RETRY, move |_, cx| {
                        let path = path.clone();
                        if view.update(cx, |view, cx| view.inspect_submodule(path, cx)).is_err() {
                            let messages = messages.clone();
                            cx.defer(move |cx| {
                                messages.update(cx, |messages, cx| {
                                    messages.push(copy::SUBMODULE_RETRY_UNAVAILABLE, None, cx)
                                })
                            });
                        }
                    });
                    this.report_operation_error_with_action(
                        copy::SUBMODULE_INSPECT_FAILED,
                        &error,
                        Some(retry),
                        cx,
                    );
                }
            },
        );
    }

    fn load_consequence(&mut self, request: ConsequenceRequest, cx: &mut Context<Self>) {
        let ConsequenceRequest { operation, worktree_path, generation } = request;
        let reading = self.runtime.preview_destructive(self.path.clone(), operation);
        self.spawn_tracked(copy::JOB_PREVIEWING_REMOVAL, reading, cx, move |view, outcome, cx| {
            let read = match outcome {
                Ok(consequence) => ConsequenceRead::Ready(Box::new(consequence)),
                Err(error) => {
                    view.report_operation_error(copy::REMOVAL_PREVIEW_FAILED, &error, cx);
                    ConsequenceRead::Failed
                }
            };
            view.management.set_consequence(&worktree_path, generation, read);
            cx.notify();
        });
    }

    fn load_leases(&mut self, cx: &mut Context<Self>) {
        let generation = self.lease_loads.begin();
        self.management.begin_lease_read();
        let reading = self.runtime.agent_leases(self.path.clone());
        self.spawn_tracked(copy::JOB_LOADING_LEASES, reading, cx, move |view, outcome, cx| {
            if view.lease_loads.admits(generation) {
                view.apply_leases(outcome, cx);
            }
        });
    }

    fn apply_leases(&mut self, outcome: Result<Vec<AgentWorktreeLease>>, cx: &mut Context<Self>) {
        let listing = Listing::from_read(outcome);
        if !listing.superseded() {
            let repository = Some(self.repository_label.clone());
            self.messages.update(cx, |messages, cx| {
                messages.report_listing(
                    LEASES_MESSAGE_GROUP,
                    MessageKind::RepositoryWorktreesFailed,
                    repository,
                    copy::LEASES_LOAD_FAILED,
                    listing.failure(),
                    cx,
                )
            });
        }
        self.management.set_leases(listing);
    }

    fn spawn_lease_break(&mut self, lease_id: String, cx: &mut Context<Self>) {
        let working = self.runtime.break_agent_lease(self.path.clone(), lease_id);
        self.spawn_tracked(
            copy::JOB_BREAKING_LEASE,
            working,
            cx,
            |view, outcome, cx| match outcome {
                Ok(()) => {
                    view.announce(copy::MANAGEMENT_DONE, cx);
                    view.load_management(ManagementTab::Worktrees, cx);
                }
                Err(error) => view.report_operation_error(copy::LEASE_BREAK_FAILED, &error, cx),
            },
        );
    }

    fn spawn_or_refuse(
        &mut self,
        planned: core::result::Result<ManagementPlan, ManagementRefusal>,
        cx: &mut Context<Self>,
    ) {
        match planned {
            Ok(plan) => self.spawn_management_plan(plan, cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn spawn_management_plan(&mut self, plan: ManagementPlan, cx: &mut Context<Self>) {
        self.spawn_management_batch(plan.into(), cx);
    }

    fn spawn_management_batch(&mut self, batch: ManagementBatch, cx: &mut Context<Self>) {
        let ManagementBatch { operations, skip_labels, job, failure } = batch;
        self.release_shown_stash(&operations);
        let working = self.runtime.mutate_each(self.path.clone(), operations);
        self.ref_mutations += 1;
        self.spawn_tracked(job, working, cx, move |view, outcome, cx| {
            view.ref_mutations = view.ref_mutations.saturating_sub(1);
            let results = match outcome {
                Ok(results) => results,
                Err(error) => vec![Err(error)],
            };
            let mut failed = false;
            for (index, error) in results
                .iter()
                .enumerate()
                .filter_map(|(i, result)| result.as_ref().err().map(|e| (i, e)))
            {
                match skip_labels.get(index).zip(branch_busy_blocker(error)) {
                    Some((name, blocker)) => view.messages.update(cx, |messages, cx| {
                        messages.push_severity(
                            MessageSeverity::Warning,
                            copy::health_skipped_busy(name, &blocker),
                            None,
                            None,
                            cx,
                        )
                    }),
                    None => {
                        failed = true;
                        view.report_operation_error(failure, error, cx);
                    }
                }
            }
            if !failed {
                let attention =
                    results.iter().flatten().flat_map(prune_attention).collect::<Vec<_>>();
                if attention.is_empty() {
                    view.announce(copy::MANAGEMENT_DONE, cx);
                } else {
                    view.push_management_lines(
                        MessageSeverity::Error,
                        copy::WORKTREES_PRUNE_UNRECOVERED,
                        &attention,
                        cx,
                    );
                }
                let skipped = results.iter().flatten().flat_map(subtree_skips).collect::<Vec<_>>();
                if !skipped.is_empty() {
                    view.push_management_lines(
                        MessageSeverity::Warning,
                        copy::SUBTREE_PUSH_SKIPPED,
                        &skipped,
                        cx,
                    );
                }
                view.management.clear_drafts();
            }
            view.reload(cx);
            if let Some(tab) = view.management.tab().filter(|tab| *tab != ManagementTab::Worktrees)
            {
                view.load_management(tab, cx);
            }
        });
    }

    pub(super) fn management_toolbar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let active = self.management.tab()?;
        let enabled = matches!(self.state, RepositoryState::Ready(_));
        Some(management_toolbar(Some(active), enabled, &self.management_handler(cx)))
    }

    pub(super) fn management_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let tab = self.management.tab()?;
        let handler = self.management_handler(cx);
        let picker = self
            .management
            .base_label()
            .filter(|_| tab == ManagementTab::BranchHealth)
            .map(|label| health_base_picker(label, self.management.base_choices(), &handler));
        let form = self.management_form(window, cx).or_else(|| {
            (tab == ManagementTab::Submodules).then(|| self.submodule_inspector(&handler)).flatten()
        });
        let form = match picker {
            Some(picker) => {
                Some(div().flex().flex_col().min_w_0().gap_2().child(picker).children(form))
            }
            None => form,
        };
        Some(management_panel(
            tab,
            &self.management.body(&data.stashes),
            form,
            self.management.confirmation(&data.stashes),
            &self.management.consequence_view(),
            &handler,
        ))
    }

    pub(super) fn submodule_inspector(&self, handler: &ManagementHandler) -> Option<Div> {
        self.management
            .submodule_inspector()
            .map(|inspector| submodule_inspector(&inspector, handler))
    }

    fn form_spec(&self) -> Option<ManagementInput> {
        if self.management.branch_form_open() {
            return Some(BRANCH_INPUT);
        }
        let tab = self.management.tab().or_else(|| {
            (self.settings.tab() == Some(RepositorySettingsTab::Submodules))
                .then_some(ManagementTab::Subtrees)
        })?;
        match tab {
            ManagementTab::Subtrees => self.management.subtree_input(),
            other => other.input(),
        }
    }

    pub(super) fn management_form(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let spec = self.form_spec()?;
        let focus = self.management_focus.clone();
        let focused = self.management.focused_field().filter(|_| focus.is_focused(window));
        let shell = div().track_focus(&focus).key_context(TEXT_FIELD_CONTEXT).on_key_down(
            cx.listener(|this, event: &KeyDownEvent, _, cx| this.management_key(event, cx)),
        );
        let form = ManagementForm {
            spec,
            drafts: self.management.drafts(),
            focused,
            option_enabled: self.management.option_enabled(),
            focus,
        };
        Some(management_form(form, shell, &self.management_handler(cx)))
    }

    fn management_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(spec) = self.form_spec() else {
            return;
        };
        let Some(text) = self.management.focused_text() else {
            return;
        };
        match field_key(text, &event.keystroke, false) {
            FieldKey::Submit => self.management_action(spec.submit, cx),
            FieldKey::Next => {
                self.management.focus_next(spec.fields.len());
                cx.notify();
            }
            FieldKey::Edit(edited) => {
                self.management.edit_focused(|_| Some(edited));
                cx.notify();
            }
            FieldKey::Leave | FieldKey::Idle => {}
        }
    }

    pub(super) fn management_handler(&self, cx: &mut Context<Self>) -> ManagementHandler {
        let entity = cx.entity();
        Rc::new(move |action: ManagementAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.management_action(action, cx))
        })
    }
}

fn prune_attention(result: &MutationResult) -> Vec<String> {
    let MutationResult::PruneWorktrees(pruned) = result else {
        return Vec::new();
    };
    let staged = pruned
        .staged_path_outcomes
        .iter()
        .filter(|outcome| outcome.status == StagedPathStatus::RequiresAttention)
        .map(|outcome| outcome.path.clone());
    let cleanup = pruned
        .cleanup_recovery
        .iter()
        .filter(|outcome| outcome.status == StagedPathStatus::RequiresAttention)
        .map(cleanup_line);
    staged.chain(cleanup).collect()
}

fn subtree_skips(result: &MutationResult) -> Vec<String> {
    match result {
        MutationResult::PushSubtree(outcome) => outcome.skipped.lines(),
        _ => Vec::new(),
    }
}

fn cleanup_line(outcome: &MergeCleanupRecoveryOutcome) -> String {
    copy::cleanup_recovery_line(&outcome.path, outcome.detail.as_deref(), &outcome.recovery_command)
}
