use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, AsyncApp, Context, Div, KeyDownEvent, WeakEntity, Window, div};
use workspace_runtime::mutations::MutationResult;

use super::{RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::{FieldKey, field_key};
use crate::copy;
use crate::jobs::track;
use crate::messages::MessageSeverity;
use crate::model::{
    BranchStart, ConsequenceRead, ConsequenceRequest, Listing, ManagementAction, ManagementBatch,
    ManagementInput, ManagementModel, ManagementPlan, ManagementTab, RepositorySettingsTab,
    RepositorySubview,
};
use crate::organisms::{
    ManagementForm, ManagementHandler, management_form, management_panel, management_toolbar,
};
use crate::runtime::RuntimeFuture;
use crate::shortcuts::TEXT_FIELD_CONTEXT;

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
            ManagementAction::AddWorktree => match self.management.add_worktree(&self.path) {
                Ok(plan) => self.spawn_management_plan(plan, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            ManagementAction::CreateBranch => {
                match self.management.create_branch(self.branch_start()) {
                    Ok(plan) => self.spawn_management_plan(plan, cx),
                    Err(refusal) => self.refuse_management(refusal.line(), cx),
                }
            }
            ManagementAction::AddRemote => match self.management.add_remote() {
                Ok(plan) => self.spawn_management_plan(plan, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            ManagementAction::RenameRemote(index) => match self.management.rename_remote(index) {
                Ok(plan) => self.spawn_management_plan(plan, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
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
                let plan = match &self.state {
                    RepositoryState::Ready(data) => {
                        ManagementModel::pop_stash(&data.stashes, index)
                    }
                    _ => None,
                };
                if let Some(plan) = plan {
                    self.spawn_management_plan(plan, cx);
                }
            }
            ManagementAction::ToggleHealthSelection(index) => {
                self.management.toggle_health_selection(index)
            }
            ManagementAction::RemoveSelected => self.management.request_selected_removal(),
            ManagementAction::OpenHealthGraph(index) => match self.management.health_tip(index) {
                Some(oid) => self.reveal_commit(&oid, cx),
                None => self.refuse_management(copy::HEALTH_NO_TIP, cx),
            },
            ManagementAction::SetHealthBase(index) => {
                let chosen = match &self.state {
                    RepositoryState::Ready(data) => {
                        self.management.choose_base(index, &data.branches)
                    }
                    _ => false,
                };
                if chosen {
                    self.management_action(ManagementAction::Open(ManagementTab::BranchHealth), cx);
                } else {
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
                let plan = match &self.state {
                    RepositoryState::Ready(data) => {
                        ManagementModel::apply_stash(&data.stashes, index)
                    }
                    _ => None,
                };
                if let Some(plan) = plan {
                    self.spawn_management_plan(plan, cx);
                }
            }
            ManagementAction::InspectSubmodule(index) => {
                if let Some(path) = self.management.submodule_path(index) {
                    let reading = self.runtime.inspect_submodule(self.path.clone(), path);
                    self.spawn_management_read(
                        copy::JOB_INSPECTING_SUBMODULE,
                        copy::SUBMODULE_INSPECT_FAILED,
                        reading,
                        ManagementModel::set_inspection,
                        cx,
                    );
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
            ManagementAction::PullSubtree(index) => {
                match self.management.subtree_pull_plan(index) {
                    Ok(plan) => self.spawn_management_plan(plan, cx),
                    Err(refusal) => self.refuse_management(refusal.line(), cx),
                }
            }
            ManagementAction::AddSubtree => match self.management.add_subtree() {
                Ok(plan) => self.spawn_management_plan(plan, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            ManagementAction::Confirm => {
                if self.management.pending_blocked() {
                    self.management.cancel();
                    self.refuse_management(copy::WORKTREE_LEASE_REFUSAL, cx);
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
            ManagementAction::ToggleSquash => self.management.toggle_squash(),
            ManagementAction::OpenWorktree(index) => {
                match self.management.worktree_path(index).map(PathBuf::from) {
                    Some(path) => cx.emit(RepositoryEvent::Open(path)),
                    None => self.refuse_management(copy::REFUSAL_WORKTREE_MISSING, cx),
                }
            }
            ManagementAction::Cancel => self.management.cancel(),
        }
        cx.notify();
    }

    pub(super) fn load_management(&mut self, tab: ManagementTab, cx: &mut Context<Self>) {
        match tab {
            ManagementTab::Worktrees => self.load_leases(cx),
            ManagementTab::Stashes
            | ManagementTab::Submodules
            | ManagementTab::Subtrees
            | ManagementTab::Branches
            | ManagementTab::Remotes => {}
            ManagementTab::BranchHealth => {
                let base = match &self.state {
                    RepositoryState::Ready(data) => self
                        .management
                        .health_base()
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

    fn branch_start(&self) -> BranchStart {
        match &self.graph_selected {
            Some(oid) => BranchStart::Commit(oid.clone()),
            None => BranchStart::Head,
        }
    }

    pub(super) fn refuse_management(&mut self, line: &'static str, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(MessageSeverity::Warning, line, None, None, cx)
        });
    }

    fn spawn_management_read<T: Send + 'static>(
        &mut self,
        job: &'static str,
        failure: &'static str,
        reading: RuntimeFuture<T>,
        apply: fn(&mut ManagementModel, T),
        cx: &mut Context<Self>,
    ) {
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, job, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(value) => apply(&mut view.management, value),
                        Err(error) => view.report_operation_error(failure, &error, cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn load_consequence(&mut self, request: ConsequenceRequest, cx: &mut Context<Self>) {
        let ConsequenceRequest { operation, worktree_path, generation } = request;
        let reading = self.runtime.preview_destructive(self.path.clone(), operation);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_PREVIEWING_REMOVAL, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    let read = match outcome {
                        Ok(consequence) => ConsequenceRead::Ready(consequence),
                        Err(error) => {
                            view.report_operation_error(copy::REMOVAL_PREVIEW_FAILED, &error, cx);
                            ConsequenceRead::Failed
                        }
                    };
                    view.management.set_consequence(&worktree_path, generation, read);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn load_leases(&mut self, cx: &mut Context<Self>) {
        let reading = self.runtime.agent_leases(self.path.clone());
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_LEASES, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(leases) => view.management.set_leases(Listing::Listed(leases)),
                        Err(error) => {
                            view.management.set_leases(Listing::Unavailable(error.clone()));
                            view.report_operation_error(copy::LEASES_LOAD_FAILED, &error, cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn spawn_lease_break(&mut self, lease_id: String, cx: &mut Context<Self>) {
        let working = self.runtime.break_agent_lease(self.path.clone(), lease_id);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_BREAKING_LEASE, working, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(()) => {
                            view.announce(copy::MANAGEMENT_DONE, cx);
                            view.load_management(ManagementTab::Worktrees, cx);
                        }
                        Err(error) => {
                            view.report_operation_error(copy::LEASE_BREAK_FAILED, &error, cx)
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn spawn_management_plan(&mut self, plan: ManagementPlan, cx: &mut Context<Self>) {
        self.spawn_management_batch(plan.into(), cx);
    }

    fn spawn_management_batch(&mut self, batch: ManagementBatch, cx: &mut Context<Self>) {
        let ManagementBatch { operations, job, failure } = batch;
        self.release_shown_stash(&operations);
        let working = self.runtime.mutate_each(self.path.clone(), operations);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, job, working, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    let results = match outcome {
                        Ok(results) => results,
                        Err(error) => vec![Err(error)],
                    };
                    let mut failed = false;
                    for error in results.iter().filter_map(|result| result.as_ref().err()) {
                        failed = true;
                        view.report_operation_error(failure, error, cx);
                    }
                    if !failed {
                        if results.iter().flatten().any(left_staged_paths) {
                            view.refuse_management(copy::WORKTREES_PRUNE_UNRECOVERED, cx);
                        }
                        view.announce(copy::MANAGEMENT_DONE, cx);
                        view.management.clear_drafts();
                    }
                    view.reload(cx);
                    if let Some(tab) =
                        view.management.tab().filter(|tab| *tab != ManagementTab::Worktrees)
                    {
                        view.load_management(tab, cx);
                    }
                });
            }
        })
        .detach();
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
        let form = self.management_form(window, cx);
        Some(management_panel(
            tab,
            &self.management.body(&data.stashes),
            form,
            self.management.confirmation(&data.stashes),
            &self.management.consequence_view(),
            &handler,
        ))
    }

    fn form_spec(&self) -> Option<ManagementInput> {
        let tab = self.management.tab().or_else(|| {
            (self.settings.tab() == Some(RepositorySettingsTab::Submodules))
                .then_some(ManagementTab::Subtrees)
        })?;
        tab.input()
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
            squash: self.management.squash(),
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

fn left_staged_paths(result: &MutationResult) -> bool {
    matches!(result, MutationResult::PruneWorktrees(pruned) if !pruned.unrecovered_staged_paths.is_empty())
}
