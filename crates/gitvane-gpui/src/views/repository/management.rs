use crate::messages::{MessageKind, MessageSeverity, failure_detail, push_severity};
use crate::views::bind;
use std::path::PathBuf;
use std::rc::Rc;
use texts::Caption;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Div, SharedString, div};
use shared_errors::Result;
use shared_types::{AgentWorktreeLease, MergeCleanupRecoveryOutcome, StagedPathStatus, StashEntry};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::team_identity::RebindPlan;
use workspace_runtime::transport::TransportOperation;

use super::lfs_push::LfsResend;
use super::{LEASES_MESSAGE_GROUP, LoadKind, RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::ActionHandler;
use crate::clipboard::copy_to_clipboard;
use crate::copy;
use crate::model::{
    AgentFolders, ConsequenceRead, ConsequenceRequest, DraftEdit, Listing, ManagementAction,
    ManagementBatch, ManagementModel, ManagementPlan, ManagementRefusal, ManagementTab,
    RepositorySubview, RequestPlan, SubtreeFetchPlan, SubtreeMode, SubtreePushPlan,
    SubtreeSubmission, TeamDocumentNamePlan, TeamDocumentSyncPlan, TerminalFolder,
    WorktreeModalAction, WriteAction, branch_busy_blocker, push_warning_lines,
};
use crate::organisms::{
    ManagementContent, ManagementForm, ManagementHandler, health_base_picker, manage_modal,
    management_confirmation, management_dialog, management_form, management_page,
};
use crate::runtime::RuntimeFuture;
use texts::Label;

impl RepositoryView {
    pub(super) fn management_action(&mut self, action: ManagementAction, cx: &mut Context<Self>) {
        if let Some(reason) = self.kind().refusal_for(action.write_action()) {
            return self.refuse_management(reason.as_str(), cx);
        }
        match action {
            ManagementAction::Open(tab) => {
                if let RepositoryState::Ready(data) = &self.state {
                    self.management.set_remotes(data.remotes.clone());
                    self.show_fetch_choices();
                }
                self.show_subview(RepositorySubview::History, cx);
                if self.close_panels(cx) {
                    self.management.open(tab);
                    if tab == ManagementTab::Worktrees {
                        self.worktrees_modal.open();
                    }
                    self.load_management(tab, cx);
                }
            }
            ManagementAction::Close => {
                self.management.close();
                self.settings.close();
            }
            ManagementAction::CreateBranch => match self.management.branch_form_sha() {
                Some(sha) => self.spawn_or_refuse(self.management.create_branch(sha), cx),
                None => self.refuse_management(copy::BRANCH_TARGET_UNAVAILABLE.as_str(), cx),
            },
            ManagementAction::OpenRemoteAdd => self.management.open_remote_add(),
            ManagementAction::SubmitRemote => match self.management.submit_remote() {
                Ok(batch) if batch.operations.is_empty() => self.management.clear_drafts(),
                Ok(batch) => self.spawn_management_batch(batch, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            ManagementAction::SyncTeamDocument => match self.management.sync_team_document() {
                Ok(plan) => self.spawn_team_document_sync(plan, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            ManagementAction::CreateTeamDocument => match self.management.create_team_document() {
                Ok(plan) => self.spawn_team_document_create(plan, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            ManagementAction::RebindTeamDocument => match self.management.rebind_team_document() {
                Ok(plan) => self.spawn_team_document_rebind_plan(plan, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            ManagementAction::EditRemote(index) => {
                if let Err(refusal) = self.management.edit_remote(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            ManagementAction::RemoveRemote(index) => self.management.request_remote_removal(index),
            ManagementAction::ToggleFetchByHand(index) => {
                if let Some(remote) = self.management.remote_name(index) {
                    self.toggle_fetch_by_hand(&remote, cx)
                }
            }
            ManagementAction::SaveStash => {
                let plan = self.management.save_stash();
                self.spawn_management_plan(plan, cx);
            }
            ManagementAction::RemoveWorktree(index) => self.management.request_removal(index),
            ManagementAction::ForceRemoveWorktree(index) => {
                self.management.request_force_removal(index)
            }
            ManagementAction::RemoveWorktreeWithBranch(index) => {
                if let Some(request) = self.management.request_removal_with_branch(index) {
                    self.load_consequence(request, cx);
                }
            }
            ManagementAction::PruneWorktrees => self.management.request_prune(),
            ManagementAction::BreakLease(index) => self.management.request_lease_break(index),
            ManagementAction::DropStash(index) => match &self.state {
                RepositoryState::Ready(data) => {
                    if let Some(request) = self.management.request_drop(index, &data.stashes) {
                        self.load_consequence(request, cx);
                    }
                }
                _ => self.refuse_management(copy::COMMON_REPOSITORY_UNAVAILABLE.as_str(), cx),
            },
            ManagementAction::RemoveBranch(index) => {
                if let Some(request) = self.management.request_branch_removal(index) {
                    self.load_consequence(request, cx);
                }
            }
            ManagementAction::PopStash(index) => {
                self.plan_stash(index, ManagementModel::pop_stash, cx)
            }
            ManagementAction::ToggleHealthSelection(index) => {
                self.management.toggle_health_selection(index)
            }
            ManagementAction::RemoveSelected => {
                if let Some(request) = self.management.request_selected_removal() {
                    self.load_consequence(request, cx);
                }
            }
            ManagementAction::OpenHealthGraph(index) => match self.management.health_tip(index) {
                Some(oid) => self.reveal_commit(&oid, cx),
                None => self.refuse_management(copy::HEALTH_NO_TIP.as_str(), cx),
            },
            ManagementAction::SetHealthBaseMenu(true) => match &self.state {
                RepositoryState::Ready(data) => self.management.open_base_menu(&data.branches),
                _ => self.refuse_management(copy::COMMON_REPOSITORY_UNAVAILABLE.as_str(), cx),
            },
            ManagementAction::SetHealthBaseMenu(false) => self.management.close_base_menu(),
            ManagementAction::PickHealthBase(index) => {
                if self.management.choose_base(index) {
                    self.management_action(ManagementAction::Open(ManagementTab::BranchHealth), cx)
                } else {
                    self.management.close_base_menu();
                    self.refuse_management(copy::HEALTH_BASE_UNKNOWN.as_str(), cx);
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
            ManagementAction::CheckoutSubmoduleCommit(index) => {
                self.management.request_submodule_checkout(index)
            }
            ManagementAction::OpenSubmodule(index) => {
                if let Some(workdir) = self.management.submodule_workdir(index) {
                    cx.emit(RepositoryEvent::OpenSubmodule(self.path.join(workdir)));
                }
            }
            ManagementAction::CloseInspection => self.management.close_inspection(),
            ManagementAction::CopyOid(field) => {
                if let Some(oid) = self.management.inspector_copy(field) {
                    copy_to_clipboard(oid, copy::COPIED_COMMIT_ID, cx);
                }
            }
            ManagementAction::PullSubtree(index) => {
                self.act_on_subtree(SubtreeMode::Pull, index, cx)
            }
            ManagementAction::PushSubtree(index) => {
                self.act_on_subtree(SubtreeMode::Push, index, cx)
            }
            ManagementAction::SubmitSubtree => {
                self.spawn_subtree_or_refuse(self.management.submit_subtree(), cx)
            }
            ManagementAction::RefreshSubmodules => self.reload(cx),
            ManagementAction::OpenSubmoduleAdd => self.management.open_submodule_add(),
            ManagementAction::OpenSubmoduleAddress(index) => {
                self.management.open_submodule_address(index)
            }
            ManagementAction::SubmitSubmoduleForm => self.submit_submodule_form(cx),
            ManagementAction::CloseForm => self.management.clear_drafts(),
            ManagementAction::AddSubtree => {
                let planned = self.management.add_subtree().map(SubtreeSubmission::Fetch);
                self.spawn_subtree_or_refuse(planned, cx)
            }
            ManagementAction::ToggleSubtreeForm => {
                if self.management.tab() != Some(ManagementTab::Subtrees) {
                    self.management_action(ManagementAction::Open(ManagementTab::Subtrees), cx);
                }
                self.management.toggle_subtree_form();
            }
            ManagementAction::CopySubtreeSplit(index) => self.copy_subtree_oid(index, false, cx),
            ManagementAction::CopySubtreeLastSync(index) => self.copy_subtree_oid(index, true, cx),
            ManagementAction::Confirm => {
                if self.management.pending_blocked() {
                    let refusal = self.management.pending_refusal();
                    self.management.cancel();
                    self.refuse_management(refusal.as_str(), cx);
                    cx.notify();
                    return;
                }
                if let Some(lease_id) = self.management.take_lease_break() {
                    self.spawn_lease_break(lease_id, cx);
                    cx.notify();
                    return;
                }
                if let Some(confirmed) = self.management.take_rebind() {
                    self.spawn_team_document_rebind(confirmed, cx);
                    cx.notify();
                    return;
                }
                if let Some(plan) = self.management.take_subtree_address() {
                    self.spawn_subtree_fetch(plan, cx);
                    cx.notify();
                    return;
                }
                if let Some(selected) = self.management.confirm_selected_removal() {
                    match selected {
                        Ok(batch) => self.spawn_management_batch(batch, cx),
                        Err(refusal) => self.refuse_management(refusal.line(), cx),
                    }
                } else {
                    let removed = self.management.removal_path();
                    let plan = match &self.state {
                        RepositoryState::Ready(data) => self.management.confirm(&data.stashes),
                        _ => None,
                    };
                    if let Some(plan) = plan {
                        if let Some(path) = removed {
                            cx.emit(RepositoryEvent::WorktreeRemoving(path));
                        }
                        self.spawn_management_plan(plan, cx);
                    }
                }
            }
            ManagementAction::ToggleOption => self.management.toggle_option(),
            ManagementAction::OpenWorktree(index) => {
                match self.management.worktree_path(index).map(PathBuf::from) {
                    Some(path) => cx.emit(RepositoryEvent::Open(path)),
                    None => self.refuse_management(copy::REFUSAL_WORKTREE_MISSING.as_str(), cx),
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
            Ok(false) => self.spawn_subtree_or_refuse(self.management.submit_subtree(), cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn copy_subtree_oid(&mut self, index: usize, last_sync: bool, cx: &mut Context<Self>) {
        match self.management.subtree_oid(index, last_sync) {
            Ok(oid) => copy_to_clipboard(oid, copy::COPIED_COMMIT_ID, cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    pub(super) fn load_management(&mut self, tab: ManagementTab, cx: &mut Context<Self>) {
        match tab {
            ManagementTab::Worktrees => self.load_leases(cx),
            ManagementTab::Stashes
            | ManagementTab::Submodules
            | ManagementTab::Subtrees
            | ManagementTab::Remotes
            | ManagementTab::TeamDocuments => {}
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
                        let reading = self.runtime.read_operation(
                            self.path.clone(),
                            ReadOperation::BranchHygiene {
                                base_ref,
                                stale_after_days: self.management.stale_after_days(),
                            },
                            ReadResult::into_branch_hygiene,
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
                        self.refuse_management(copy::HEALTH_NO_BASE.as_str(), cx);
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

    pub(super) fn refuse_management(&mut self, line: &'static str, cx: &mut Context<Self>) {
        self.warn(line, None, cx);
    }

    fn push_management_lines(
        &mut self,
        severity: MessageSeverity,
        summary: impl Into<Caption>,
        lines: &[String],
        cx: &mut Context<Self>,
    ) {
        let summary: Caption = summary.into();
        self.messages.update(cx, |messages, cx| messages.push_lines(severity, summary, lines, cx));
    }

    fn spawn_management_read<T: Send + 'static>(
        &mut self,
        job: impl Into<Caption>,
        failure: impl Into<Caption>,
        reading: RuntimeFuture<T>,
        apply: fn(&mut ManagementModel, T),
        cx: &mut Context<Self>,
    ) {
        let job: Caption = job.into();
        let failure: Caption = failure.into();
        self.spawn_loading(job, reading, cx, move |view, outcome, cx| match outcome {
            Ok(value) => apply(&mut view.management, value),
            Err(error) => view.report_operation_error(failure, &error, cx),
        });
    }

    fn inspect_submodule(&mut self, path: String, cx: &mut Context<Self>) {
        let reading = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::SubmoduleInspection { submodule_path: path.clone() },
            ReadResult::into_inspect_submodule,
        );
        self.spawn_tracked(
            copy::JOB_INSPECTING_SUBMODULE,
            reading,
            cx,
            move |this, outcome, cx| match outcome {
                Ok(inspection) => {
                    if this.management.set_inspection(inspection) {
                        this.submodule_modal.open();
                    }
                    this.load_submodule_history(cx);
                }
                Err(error) => {
                    let retry = this.retry_action(copy::COMMON_RETRY, cx, move |view, cx| {
                        view.inspect_submodule(path.clone(), cx)
                    });
                    let retry = retry.tracked(this.jobs.clone(), copy::JOB_INSPECTING_SUBMODULE);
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
        let ConsequenceRequest { operation, subject, generation } = request;
        let reading = self.runtime.preview_destructive(self.path.clone(), operation);
        self.spawn_tracked(copy::JOB_PREVIEWING_REMOVAL, reading, cx, move |view, outcome, cx| {
            let read = view.read_destructive_consequence(outcome, false, cx);
            view.management.set_consequence(&subject, generation, read);
            cx.notify();
        });
    }

    pub(super) fn read_destructive_consequence(
        &mut self,
        outcome: Result<shared_types::OperationConsequence>,
        checks_remote: bool,
        cx: &mut Context<Self>,
    ) -> ConsequenceRead {
        match outcome {
            Ok(consequence) => ConsequenceRead::Ready(Box::new(consequence)),
            Err(error) => {
                self.report_operation_error(copy::REMOVAL_PREVIEW_FAILED, &error, cx);
                ConsequenceRead::Failed { checks_remote }
            }
        }
    }

    fn load_leases(&mut self, cx: &mut Context<Self>) {
        let generation = self.lease_loads.begin();
        self.management.begin_lease_read();
        let reading = self.runtime.agent_leases(self.path.clone());
        self.spawn_single_flight(
            LoadKind::Leases,
            copy::JOB_LOADING_LEASES,
            reading,
            cx,
            move |view, outcome, cx| {
                if view.lease_loads.admits(generation) {
                    view.apply_leases(outcome, cx);
                }
            },
        );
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
                    view.announce(
                        Label::sentence(move || copy::job_finished(copy::JOB_BREAKING_LEASE)),
                        cx,
                    );
                    view.load_management(ManagementTab::Worktrees, cx);
                }
                Err(error) => view.report_operation_error(copy::LEASE_BREAK_FAILED, &error, cx),
            },
        );
    }

    pub(super) fn spawn_or_refuse(
        &mut self,
        planned: core::result::Result<ManagementPlan, ManagementRefusal>,
        cx: &mut Context<Self>,
    ) {
        match planned {
            Ok(plan) => self.spawn_management_plan(plan, cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn spawn_subtree_or_refuse(
        &mut self,
        planned: core::result::Result<SubtreeSubmission, ManagementRefusal>,
        cx: &mut Context<Self>,
    ) {
        match planned {
            Ok(SubtreeSubmission::Fetch(plan)) => {
                match self.management.request_subtree_address(plan) {
                    Ok(Some(plan)) => self.spawn_subtree_fetch(plan, cx),
                    Ok(None) => cx.notify(),
                    Err(refusal) => self.refuse_management(refusal.line(), cx),
                }
            }
            Ok(SubtreeSubmission::Push(plan)) => self.spawn_subtree_push(plan, cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn spawn_team_document_create(&mut self, plan: TeamDocumentNamePlan, cx: &mut Context<Self>) {
        let RequestPlan { request, job, failure } = plan;
        let creating = self.runtime.create_team_document(self.path.clone(), request);
        self.spawn_tracked(job, creating, cx, move |view, outcome, cx| match outcome {
            Ok(()) => {
                view.announce(copy::TEAM_DOCUMENT_CREATED, cx);
                view.management.clear_drafts();
            }
            Err(error) => view.report_operation_error(failure, &error, cx),
        });
    }

    fn spawn_team_document_rebind_plan(
        &mut self,
        plan: TeamDocumentNamePlan,
        cx: &mut Context<Self>,
    ) {
        let RequestPlan { request, job, failure } = plan;
        let planning = self.runtime.team_document_rebind_plan(self.path.clone(), request);
        self.spawn_tracked(job, planning, cx, move |view, outcome, cx| match outcome {
            Ok(Some(plan)) => {
                view.management.request_rebind(plan);
                cx.notify();
            }
            Ok(None) => view.announce(copy::TEAM_DOCUMENTS_ALREADY_BOUND, cx),
            Err(error) => view.report_operation_error(failure, &error, cx),
        });
    }

    fn spawn_team_document_rebind(&mut self, confirmed: RebindPlan, cx: &mut Context<Self>) {
        let moving = self.runtime.rebind_team_documents(self.path.clone(), confirmed);
        self.spawn_tracked(copy::JOB_REBINDING_TEAM_DOCUMENT, moving, cx, |view, outcome, cx| {
            match outcome {
                Ok(moved) => {
                    let line = Label::sentence(move || {
                        copy::team_documents_rebound(&moved.documents, &moved.contested)
                    });
                    view.announce(line, cx);
                    view.management.clear_drafts();
                }
                Err(error) => {
                    view.report_operation_error(copy::TEAM_DOCUMENT_REBIND_FAILED, &error, cx)
                }
            }
        });
    }

    fn spawn_team_document_sync(&mut self, plan: TeamDocumentSyncPlan, cx: &mut Context<Self>) {
        let RequestPlan { request, job, failure } = plan;
        let syncing = self.runtime.transport(
            self.path.clone(),
            TransportOperation::TeamDocumentSync { request },
            None,
        );
        let working = async move {
            let settlement = syncing.await?;
            let warning = settlement.warning;
            let outcome = settlement.result?.into_team_document_sync()?;
            let skipped = outcome
                .skipped
                .iter()
                .map(|entry| format!("{}: {}", entry.ref_name, entry.reason))
                .collect();
            Ok((skipped, warning))
        };
        self.spawn_tracked(job, working, cx, move |view, outcome, cx| {
            view.finish_ref_transport(outcome, job, failure, copy::TEAM_DOCUMENT_SKIPPED, cx);
        });
    }

    fn spawn_subtree_fetch(&mut self, plan: SubtreeFetchPlan, cx: &mut Context<Self>) {
        let RequestPlan { request, job, failure } = plan;
        let fetching = self.runtime.transport(self.path.clone(), request, None);
        let working = async move {
            let settlement = fetching.await?;
            let warning = settlement.warning;
            settlement.result?;
            Ok((Vec::new(), warning))
        };
        self.ref_mutations += 1;
        self.spawn_tracked(job, working, cx, move |view, outcome, cx| {
            view.ref_mutations = view.ref_mutations.saturating_sub(1);
            view.finish_ref_transport(outcome, job, failure, copy::SUBTREE_PUSH_SKIPPED, cx);
            view.reload(cx);
        });
    }

    pub(super) fn spawn_subtree_push(&mut self, plan: SubtreePushPlan, cx: &mut Context<Self>) {
        let resend = LfsResend::Subtree(Box::new(plan.clone()));
        let path = self.path.clone();
        let RequestPlan { request, job, failure } = plan;
        let pushing = self.runtime.transport(
            self.path.clone(),
            TransportOperation::PushSubtree { request },
            None,
        );
        let working = async move {
            let settlement = pushing.await?;
            let settled = settlement.warning;
            let outcome = settlement.result?.into_push_subtree()?;
            let lines: Vec<String> =
                settled.into_iter().chain(push_warning_lines(&outcome.warnings)).collect();
            let warning = (!lines.is_empty()).then(|| lines.join("\n"));
            Ok((texts::outcomes::subtree_skips(&outcome.skipped), warning))
        };
        self.ref_mutations += 1;
        self.spawn_tracked(job, working, cx, move |view, outcome, cx| {
            view.ref_mutations = view.ref_mutations.saturating_sub(1);
            if let Err(error) = &outcome
                && view.ask_about_lfs_push(error, &path, resend, cx)
            {
                return;
            }
            view.finish_ref_transport(outcome, job, failure, copy::SUBTREE_PUSH_SKIPPED, cx);
            view.reload(cx);
        });
    }

    fn finish_ref_transport(
        &mut self,
        outcome: Result<(Vec<String>, Option<String>)>,
        job: ::texts::Text,
        failure: impl Into<Caption>,
        skipped_title: impl Into<Caption>,
        cx: &mut Context<Self>,
    ) {
        let failure: Caption = failure.into();
        let skipped_title: Caption = skipped_title.into();
        match outcome {
            Ok((skipped, warning)) => {
                self.announce(Label::sentence(move || copy::job_finished(job)), cx);
                if !skipped.is_empty() {
                    self.push_management_lines(
                        MessageSeverity::Warning,
                        skipped_title,
                        &skipped,
                        cx,
                    );
                }
                if let Some(warning) = warning {
                    push_severity(
                        &self.messages,
                        MessageSeverity::Warning,
                        warning,
                        None,
                        None,
                        cx,
                    );
                }
                self.management.clear_drafts();
            }
            Err(error) => self.report_operation_error(failure, &error, cx),
        }
    }

    pub(super) fn spawn_management_plan(&mut self, plan: ManagementPlan, cx: &mut Context<Self>) {
        self.spawn_management_batch(plan.into(), cx);
    }

    fn spawn_management_batch(&mut self, batch: ManagementBatch, cx: &mut Context<Self>) {
        let ManagementBatch { operations, skip_labels, job, failure } = batch;
        self.release_shown_stash(&operations);
        let reinspect = operations.iter().any(|operation| {
            matches!(
                operation,
                MutationOperation::CheckoutSubmoduleCommit { .. }
                    | MutationOperation::SetSubmoduleUrl { .. }
                    | MutationOperation::UpdateSubmoduleToRecordedCommit { .. }
                    | MutationOperation::InitSubmodule { .. }
            )
        });
        let removes_submodule = operations
            .iter()
            .any(|operation| matches!(operation, MutationOperation::RemoveSubmodule { .. }));
        let adds_worktree = operations.iter().any(|operation| {
            matches!(
                operation,
                MutationOperation::AddWorktree { .. }
                    | MutationOperation::AddWorktreeFromStart { .. }
            )
        });
        let retry_operations = operations.clone();
        let retry_path = self.path.clone();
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
                    Some((name, blocker)) => push_severity(
                        &view.messages,
                        MessageSeverity::Warning,
                        copy::health_skipped_busy(name, &blocker),
                        None,
                        None,
                        cx,
                    ),
                    None => {
                        failed = true;
                        if adds_worktree {
                            view.worktrees_modal.finish_add(Some(failure_detail(error)));
                        }
                        let prompt = retry_operations.get(index).and_then(|operation| {
                            crate::model::save_required_plan(
                                error,
                                job,
                                failure,
                                std::slice::from_ref(operation),
                                retry_path.clone(),
                            )
                        });
                        match prompt {
                            Some(prompt) if view.discard_prompt.is_none() => {
                                view.open_discard_prompt(prompt, cx);
                            }
                            _ => view.report_operation_error(failure, error, cx),
                        }
                        let stash =
                            retry_operations.get(index).and_then(|operation| match operation {
                                MutationOperation::PopStash { request } => Some(&request.oid),
                                MutationOperation::ApplyStash { request } => Some(&request.oid),
                                _ => None,
                            });
                        if let shared_errors::Error::StashMutationRefused { reason, .. } = error
                            && matches!(
                                reason,
                                shared_errors::StashMutationRefusal::ConflictsOnApply { .. }
                            )
                            && let Some(oid) = stash
                        {
                            let scope = crate::model::ConflictScope::Stash(oid.clone());
                            view.replace_conflicts(scope, cx);
                        }
                    }
                }
            }
            if !failed {
                let attention =
                    results.iter().flatten().flat_map(result_attention).collect::<Vec<_>>();
                if attention.is_empty() {
                    view.announce(Label::sentence(move || copy::job_finished(job)), cx);
                } else {
                    view.push_management_lines(
                        MessageSeverity::Error,
                        copy::MANAGEMENT_NEEDS_ATTENTION,
                        &attention,
                        cx,
                    );
                }
                view.management.clear_drafts();
                if adds_worktree {
                    view.worktrees_modal.finish_add(None);
                }
                if removes_submodule {
                    view.management.close_inspection();
                }
            }
            view.reload(cx);
            if let Some(path) =
                view.management.inspected_path().map(str::to_owned).filter(|_| reinspect)
            {
                view.inspect_submodule(path, cx);
            }
            if let Some(tab) = view.management.tab().filter(|tab| *tab != ManagementTab::Worktrees)
            {
                view.load_management(tab, cx);
            }
        });
    }

    pub(super) fn management_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let tab = self.management.tab()?;
        if self.submodule_modal_open() || self.discards_modal_open() {
            return None;
        }
        let handler = bind(&cx.entity(), Self::management_action);
        let (badges, mut page) = match self.worktrees_page(cx) {
            Some(worktrees) => worktrees,
            None => {
                let picker = self
                    .management
                    .base_label()
                    .filter(|_| tab == ManagementTab::BranchHealth)
                    .map(|label| {
                        health_base_picker(label, self.management.base_choices(), &handler)
                    });
                let content = ManagementContent {
                    kind: self.kind(),
                    tab,
                    body: &self.management.body(&data.stashes),
                    picker,
                    form: self.pinned_form(cx),
                };
                (Vec::new(), management_page(content, &handler))
            }
        };
        let confirmation = self.management.confirmation(&data.stashes).map(|text| {
            management_confirmation(&text, &self.management.consequence_view(), &handler)
        });
        let dialog = self.management_dialog(&handler, cx);
        page.body = page.body.children(confirmation).children(dialog);
        let creating = self.worktrees_modal.creating();
        let confirming = self.management.confirmation(&data.stashes).is_some();
        let worktrees = bind(&cx.entity(), Self::worktree_modal_action);
        let escape = if confirming {
            WorktreeModalAction::Manage(ManagementAction::Cancel)
        } else if self.management.form_open() {
            WorktreeModalAction::Manage(ManagementAction::CloseForm)
        } else if creating {
            WorktreeModalAction::DismissCreate
        } else {
            WorktreeModalAction::Manage(ManagementAction::Close)
        };
        Some(manage_modal(tab, badges, page, &self.page_focus.trap, &handler, move |_, _, cx| {
            worktrees(escape.clone(), cx)
        }))
    }

    pub(super) fn refused(&self, action: WriteAction) -> Option<SharedString> {
        self.kind().refusal(action).map(SharedString::from)
    }

    fn pinned_form(&self, cx: &mut Context<Self>) -> Option<Div> {
        let tab = self.management.tab().filter(|tab| *tab != ManagementTab::Subtrees)?;
        let spec = tab.input()?;
        let form = ManagementForm {
            kind: self.kind(),
            spec,
            drafts: self.management.drafts(),
            option_enabled: self.management.option_enabled(),
        };
        let shell = div().track_focus(&self.management_focus);
        let edits = self.draft_edit_handler(cx);
        Some(management_form(form, shell, &bind(&cx.entity(), Self::management_action), &edits))
    }

    fn management_dialog(
        &self,
        handler: &ManagementHandler,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let form = ManagementForm {
            kind: self.kind(),
            spec: self.management.dialog_input()?,
            drafts: self.management.drafts(),
            option_enabled: self.management.option_enabled(),
        };
        Some(management_dialog(
            self.management.dialog_title()?,
            form,
            &self.form_focus.trap,
            handler,
            &self.draft_edit_handler(cx),
        ))
    }

    pub fn asks_removal(&self) -> bool {
        self.management.removal_path().is_some()
    }

    pub fn set_terminal_folders(&mut self, folders: Vec<TerminalFolder>, agents: AgentFolders) {
        self.management.set_terminal_folders(folders, agents);
    }

    pub(super) fn draft_edit_handler(&self, cx: &mut Context<Self>) -> ActionHandler<DraftEdit> {
        let entity = cx.entity();
        Rc::new(move |edit: DraftEdit, cx: &mut App| {
            entity.update(cx, |view, cx| {
                view.management.focus_field(edit.index);
                view.management.edit_focused(|_| Some(edit.text));
                cx.notify();
            })
        })
    }
}

fn result_attention(result: &MutationResult) -> Vec<String> {
    let staged = match result {
        MutationResult::PruneWorktrees(pruned) => pruned.staged_path_outcomes.as_slice(),
        _ => &[],
    }
    .iter()
    .filter(|outcome| outcome.status == StagedPathStatus::RequiresAttention)
    .map(|outcome| outcome.path.clone());
    let cleanup = result
        .cleanup_recovery()
        .iter()
        .filter(|outcome| outcome.status == StagedPathStatus::RequiresAttention)
        .map(cleanup_line);
    staged.chain(cleanup).collect()
}

fn cleanup_line(outcome: &MergeCleanupRecoveryOutcome) -> String {
    copy::cleanup_recovery_line(&outcome.path, outcome.detail.as_deref(), &outcome.recovery_command)
}
