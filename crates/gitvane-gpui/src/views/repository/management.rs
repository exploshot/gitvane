use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, Div, KeyDownEvent, MouseButton, MouseDownEvent, Stateful, WeakEntity,
    Window,
};

use super::{RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::{edited_query, search_field};
use crate::copy;
use crate::element_ids::MANAGEMENT_INPUT_ID;
use crate::jobs::track;
use crate::messages::MessageSeverity;
use crate::model::{
    BranchStart, ManagementAction, ManagementBatch, ManagementInput, ManagementModel,
    ManagementPlan, ManagementTab,
};
use crate::organisms::{ManagementHandler, management_panel, management_toolbar};
use crate::runtime::RuntimeFuture;

impl RepositoryView {
    pub(super) fn management_action(&mut self, action: ManagementAction, cx: &mut Context<Self>) {
        match action {
            ManagementAction::Open(tab) => {
                if let RepositoryState::Ready(data) = &self.state {
                    self.management.set_remotes(data.remotes.clone());
                }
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
            ManagementAction::DropStash(index) => self.management.request_drop(index),
            ManagementAction::RemoveBranch(index) => self.management.request_branch_removal(index),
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
                    cx.emit(RepositoryEvent::Open(self.path.join(workdir)));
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
            ManagementAction::Cancel => self.management.cancel(),
        }
        cx.notify();
    }

    pub(super) fn load_management(&mut self, tab: ManagementTab, cx: &mut Context<Self>) {
        match tab {
            ManagementTab::Stashes
            | ManagementTab::Worktrees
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

    fn spawn_management_plan(&mut self, plan: ManagementPlan, cx: &mut Context<Self>) {
        self.spawn_management_batch(plan.into(), cx);
    }

    fn spawn_management_batch(&mut self, batch: ManagementBatch, cx: &mut Context<Self>) {
        let ManagementBatch { operations, job, failure } = batch;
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
                        view.announce(copy::MANAGEMENT_DONE, cx);
                        view.management.set_draft(String::new());
                    }
                    view.reload(cx);
                    if let Some(tab) = view.management.tab() {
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
        let input = tab.input().map(|spec| self.management_field(spec, window, cx));
        Some(management_panel(
            tab,
            &self.management.body(&data.stashes),
            input,
            self.management.confirmation(&data.stashes),
            &handler,
        ))
    }

    pub(super) fn management_field(
        &self,
        spec: ManagementInput,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (ManagementInput, Stateful<Div>) {
        let focused = self.management_focus.is_focused(window);
        let field =
            search_field(MANAGEMENT_INPUT_ID, self.management.draft(), spec.placeholder, focused)
                .track_focus(&self.management_focus)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        window.focus(&this.management_focus, cx)
                    }),
                )
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if let Some(draft) = edited_query(this.management.draft(), &event.keystroke) {
                        this.management.set_draft(draft);
                        cx.notify();
                    }
                }));
        (spec, field)
    }

    pub(super) fn management_handler(&self, cx: &mut Context<Self>) -> ManagementHandler {
        let entity = cx.entity();
        Rc::new(move |action: ManagementAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.management_action(action, cx))
        })
    }
}
