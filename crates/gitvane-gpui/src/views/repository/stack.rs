use crate::element_ids;
use crate::messages::{MessageKey, MessageKind, MessageSeverity, push_severity};
use crate::views::bind;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;
use texts::Caption;

use gpui::{
    AnyElement, App, Context, Deferred, Div, Entity, IntoElement, KeyDownEvent, Pixels, Point,
    Stateful,
};

use gitvane_core::remote_stacks::RemoteStackGap;
use gitvane_core::stack_land::{RememberedLanding, StackLandRun, StackLandState};
use shared_errors::{Error, StackRejection};
use shared_types::{AgentRunId, RefKind, StackDiscoveryState};
use workspace_runtime::mutations::MutationOperation;

use super::lfs_push::LfsResend;
use super::{LoadKind, RepositoryState, RepositorySubview, RepositoryView};
use crate::clipboard::copy_to_clipboard;
use crate::copy;
use crate::element_ids::{INSPECTOR_SPLIT_HANDLE_ID, STACK_INPUT_ID};
use crate::model::times::epoch_seconds;
use crate::model::{
    ConflictScope, PullRequestRowView, PullRequestStateFilter, RepositoryPullRequestsBody,
    RepositorySurface, SidebarKey, SplitSide, StackAction, StackOutcome, StackPlan, StackRefusal,
    import_issues, landing_summary, remote_stack_notice, repository_name, submission_notice,
};
use crate::molecules::{IssueHover, hovercard_host, keyed_hover, pull_request_hovercard};
use crate::organisms::{
    DetailPlacement, IntentAction, StackCards, StackFormView, StackHandler, StackMarks, StackSide,
    StackTree, stack_panel,
};
use crate::runtime::{credential_warning_sink, drain_warnings};
use crate::theme;
use crate::views::open_external;
use texts::Label;

const PREVIOUS_TIP: &str = "ORIG_HEAD";

fn merged_layer_behind(error: &Error) -> Option<String> {
    match error {
        Error::Stack { reason: StackRejection::RestackTrunkBehind { branch_name, .. } } => {
            Some(branch_name.clone())
        }
        _ => None,
    }
}

impl RepositoryView {
    fn select_stack(&mut self, selection: Result<String, StackRefusal>, cx: &mut Context<Self>) {
        match selection {
            Ok(id) => {
                self.stack.close_form();
                self.stack.clear_restack_preview();
                self.load_stacks(Some(id), cx);
            }
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    pub(super) fn stack_action(&mut self, action: StackAction, cx: &mut Context<Self>) {
        if !matches!(action, StackAction::ToggleMenu) {
            self.stack.close_menu();
        }
        match action {
            StackAction::ToggleMenu => self.stack.toggle_menu(),
            StackAction::OpenImport => match self.stack.open_import() {
                Ok(()) => cx.notify(),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::Refresh => {
                self.stack.forget_imports();
                let wanted = self.stack.selected_id();
                self.load_stacks(wanted, cx);
            }
            StackAction::Select(index) => {
                self.stack_pr_card.dismiss();
                let selection = self.stack.selection_for(index);
                let current = self.stack.selected_id();
                let reselected =
                    selection.as_ref().is_ok_and(|id| current.as_deref() == Some(id.as_str()));
                if !reselected {
                    if selection.is_ok() {
                        self.stack.dismiss_upstream();
                    }
                    self.select_stack(selection, cx);
                }
            }
            StackAction::SelectUpstreamStack => {
                self.stack_pr_card.dismiss();
                let selection = self.stack.upstream_stack_id();
                self.select_stack(selection, cx);
            }
            StackAction::Preview => self.run_stack(self.stack.preview_plan(), cx),
            StackAction::PreviewSubtree => self.run_stack(self.stack.subtree_plan(), cx),
            StackAction::PreviewSubmission => self.run_stack(self.stack.submission_plan(), cx),
            StackAction::SubmitSubtree => self.run_stack(self.stack.submit_subtree_plan(), cx),
            StackAction::ToggleDraft => self.stack.toggle_draft(),
            StackAction::Submit => {
                if let Err(refusal) = self.stack.request_submit() {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::PreviewLand => self.run_stack(self.stack.land_plan(), cx),
            StackAction::ContinueLand => self.run_stack(self.stack.land_plan(), cx),
            StackAction::ForgetLanding => {
                if let Some(plan) = self.stack.forget_landing() {
                    self.spawn_stack_plan(plan, cx);
                }
            }
            StackAction::StopLanding => {
                self.stack.stop_landing();
                self.announce(copy::STACK_LANDING_STOPPED_HERE, cx);
            }
            StackAction::ConfirmLand => {
                if let Some(plan) = self.stack.confirm_land() {
                    self.run_stack(plan, cx);
                }
            }
            StackAction::CancelLand => self.stack.cancel_land(),
            StackAction::CheckUpstream => {
                let plan = self.stack.upstream_plan();
                self.run_stack(plan, cx);
            }
            StackAction::ContinueUpstreamScan => {
                let plan = self.stack.continue_upstream_plan();
                self.run_stack(plan, cx);
            }
            StackAction::ReparentUpstream => self.run_stack(self.stack.reparent_plan(), cx),
            StackAction::DismissUpstream => self.stack.dismiss_upstream(),
            StackAction::SetMode(mode) => {
                self.stack_pr_card.dismiss();
                self.stack.mode = mode
            }
            StackAction::SelectBranch(index) => match self.stack.focus_branch(index) {
                Ok(()) => self.select_focused_stack_pull_request(cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::Apply => {
                if let Err(refusal) = self.stack.request_apply() {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::DiscardPreview => self.stack.clear_preview(),
            StackAction::Continue(index) => self.run_stack(self.stack.continue_plan(index), cx),
            StackAction::Skip(index) => self.run_stack(self.stack.skip_plan(index), cx),
            StackAction::Import(index) => {
                if let Err(refusal) = self.stack.request_import(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::ToggleMembership(position) => {
                if let Err(refusal) = self.stack.toggle_membership(position) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::CloseImportReview => self.stack.close_import_review(),
            StackAction::Recover(index) => self.run_stack(self.stack.recover_plan(index), cx),
            StackAction::Adopt(index) => self.run_stack(self.stack.adopt_plan(index), cx),
            StackAction::CheckoutRemote(index) => {
                self.run_stack(self.stack.remote_checkout_plan(index), cx)
            }
            StackAction::AdoptRemote(index) => {
                self.run_stack(self.stack.remote_adopt_plan(index), cx)
            }
            StackAction::Checkout(index) => match self.stack.branch_name(index) {
                Ok(name) => self.spawn_switch(name, None, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::AdoptTip(index) => {
                if !self.stack.request_adopt_rewritten(Some(index)) {
                    self.run_stack(self.stack.adopt_tip_plan(index), cx)
                }
            }
            StackAction::OpenPullRequest(index) => match self.stack.pull_request_number(index) {
                Ok(number) => self.show_repository_pull_request(number, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::OpenDiff(index) => match self.stack.diff_oids(index) {
                Ok((old, new)) => self.compare_commits(old, new, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::CopyName(index) => match self.stack.branch_name(index) {
                Ok(name) => copy_to_clipboard(name, copy::COPIED_BRANCH_NAME, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::OpenPlan => self.open_stack_plan(cx),
            StackAction::OpenRename => {
                if let Err(refusal) = self.stack.open_rename() {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::CloseForm => self.stack.close_form(),
            StackAction::Rename => self.run_stack(self.stack.rename_plan(), cx),
            StackAction::Abort(index) => {
                if let Err(refusal) = self.stack.request_abort(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::SelectPause(index) => {
                if let Err(refusal) = self.stack.select_pause(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::OpenResolver => match self.stack.resolver_path() {
                Ok(path) => self.replace_conflicts(ConflictScope::Worktree(path), cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::ResolveWithAgent => self.run_stack(self.stack.conflict_agent_plan(), cx),
            StackAction::AcceptAgentProposal => self.run_stack(self.stack.accept_agent_plan(), cx),
            StackAction::RejectAgentProposal => self.run_stack(self.stack.reject_agent_plan(), cx),
            StackAction::ResolveBranch(index) => match self.stack.resolve_branch(index) {
                Ok(path) => self.replace_conflicts(ConflictScope::Worktree(path), cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::Restore(index) => {
                if let Err(refusal) = self.stack.request_restore(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::RefreshCheckout(index) => {
                if let Err(refusal) = self.stack.request_refresh_checkout(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::Confirm => {
                if let Some(plan) = self.stack.confirm() {
                    self.spawn_stack_plan(plan, cx);
                }
            }
            StackAction::Cancel => self.stack.cancel(),
            StackAction::ToggleCommits(index) => {
                if let Err(refusal) = self.stack.toggle_commits(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::ToggleRestore(index) => {
                if let Err(refusal) = self.stack.toggle_restore(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::ShowPullRequest(number) => {
                self.stack_pr_card.dismiss();
                self.show_repository_pull_request(number, cx);
            }
            StackAction::ToggleRestoreOverflow => self.stack.toggle_restore_overflow(),
            StackAction::ToggleCandidateOverflow => self.stack.toggle_candidate_overflow(),
            StackAction::ToggleRecoveries => self.stack.toggle_recoveries(),
            StackAction::ToggleUpstreamReview => self.stack.toggle_upstream_review(),
            StackAction::ToggleOperation(index) => {
                if let Err(refusal) = self.stack.toggle_operation(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::ToggleLane(index) => {
                if let Err(refusal) = self.stack.toggle_lane(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::History(index) => self.reveal_stack_history(index, None, cx),
            StackAction::HistoryCommit(index, commit) => {
                self.reveal_stack_history(index, Some(commit), cx);
            }
        }
        cx.notify();
    }

    fn reveal_stack_history(
        &mut self,
        index: usize,
        commit: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        match self.stack.history_oid(index, commit) {
            Ok(oid) => self.reveal_commit(&oid, cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn run_stack(&mut self, plan: Result<StackPlan, StackRefusal>, cx: &mut Context<Self>) {
        match plan {
            Ok(StackPlan::Preview(..)) if self.stack.request_adopt_rewritten(None) => {}
            Ok(plan) => self.spawn_stack_plan(plan, cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn load_stack_imports(&mut self, generation: u64, cx: &mut Context<Self>) {
        let reading = self.runtime.read_stack_imports(self.path.clone());
        self.spawn_stack_loading(
            copy::JOB_DETECTING_STACK_IMPORTS,
            generation,
            reading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(readout) => {
                    let details = readout
                        .unsupported
                        .iter()
                        .map(|unsupported| {
                            copy::stack_import_unsupported(unsupported.tool, &unsupported.found)
                        })
                        .collect();
                    for detail in view.stack.unannounced_unsupported(details) {
                        view.warn(copy::STACK_IMPORT_UNSUPPORTED, Some(detail), cx);
                    }
                    view.stack.set_imports(readout.offers);
                }
                Err(error) => {
                    view.report_operation_error(copy::STACK_IMPORT_DETECT_FAILED, &error, cx);
                }
            },
        );
    }

    fn spawn_stack_loading<T: 'static>(
        &mut self,
        label: impl Into<Caption>,
        generation: u64,
        work: impl std::future::Future<Output = shared_errors::Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, shared_errors::Result<T>, &mut Context<Self>) + 'static,
    ) {
        let label: Caption = label.into();
        self.spawn_loading(label, work, cx, move |view, outcome, cx| {
            if !view.stack.admits(generation) {
                return;
            }
            apply(view, outcome, cx);
        });
    }

    fn announce_remote_stack_gap(&self, gap: Option<RemoteStackGap>, cx: &mut Context<Self>) {
        let group = self.notice_group(element_ids::STACK_REMOTE_NOTICE_GROUP);
        self.messages.update(cx, |messages, cx| {
            let keychain_open = messages.keychain_waiting(cx) == Some(true);
            match gap.as_ref().and_then(|gap| remote_stack_notice(gap, keychain_open)) {
                Some(notice) => {
                    messages.dismiss_group_except(&group, &[notice.code.as_str()], cx);
                    let key = MessageKey {
                        code: Some(notice.code),
                        ..MessageKey::bare(group, MessageKind::StackRemoteNotice)
                    };
                    messages.push_keyed_severity(
                        key,
                        MessageSeverity::Warning,
                        copy::STACK_REMOTE_LOAD_FAILED,
                        Some(notice.detail),
                        cx,
                    );
                }
                None => messages.dismiss_group(&group, cx),
            }
        });
    }

    pub(super) fn recall_landings(&mut self, cx: &mut Context<Self>) {
        let (sink, warnings) = credential_warning_sink();
        let reading = self.runtime.recall_landings(self.path.clone(), sink);
        self.spawn_single_flight(
            LoadKind::StackLandings,
            copy::JOB_RECALLING_LANDINGS,
            reading,
            cx,
            move |view, outcome, cx| {
                view.warn_stack(
                    copy::STACK_CREDENTIAL_WARNING.as_str(),
                    drain_warnings(warnings),
                    cx,
                );
                match outcome {
                    Ok(landings) => {
                        for landing in view.stack.set_recalled(landings) {
                            view.announce_remembered_landing(landing, cx);
                        }
                    }
                    Err(error) => {
                        view.report_operation_error(copy::STACK_RECALL_FAILED, &error, cx);
                    }
                }
            },
        );
    }

    pub(super) fn load_stacks(&mut self, wanted: Option<String>, cx: &mut Context<Self>) {
        let generation = self.stack.begin_load();
        let retry_target = wanted.clone();
        let reading = self.runtime.read_stacks(self.path.clone(), wanted);
        self.spawn_single_flight(
            LoadKind::Stacks,
            copy::COMMON_LOADING_STACKS,
            reading,
            cx,
            move |view, outcome, cx| {
                if !view.stack.admits(generation) {
                    return;
                }
                match outcome {
                    Ok(data) => {
                        let available = !matches!(
                            data.listing.discovery_state,
                            StackDiscoveryState::RepositoryUnavailable
                        );
                        let remote_gap = data.remote.gap.clone();
                        view.stack.set_data(data, epoch_seconds(SystemTime::now()));
                        view.select_focused_stack_pull_request(cx);
                        view.announce_remote_stack_gap(remote_gap, cx);
                        view.warn_unavailable_trunk(cx);
                        for detail in view.stack.take_failures() {
                            view.warn(copy::STACK_OPERATION_FAILED_LINE, Some(detail), cx);
                        }
                        if let Some(target) = view.stack.pending_agent_probe() {
                            view.probe_conflict_agent(generation, target, cx);
                        }
                        if available && !view.stack.imports_detected() {
                            view.load_stack_imports(generation, cx);
                        }
                        view.load_plan(cx);
                        if let Some(plan) = view.stack.take_preview_request() {
                            view.run_stack(plan, cx);
                        }
                    }
                    Err(error) => {
                        view.stack.mark_restores_unloaded();
                        view.stack.take_preview_request();
                        let retry = view.retry_action(copy::COMMON_RETRY, cx, move |view, cx| {
                            view.load_stacks(retry_target.clone(), cx)
                        });
                        let retry = retry.tracked(view.jobs.clone(), copy::COMMON_LOADING_STACKS);
                        view.report_operation_error_with_action(
                            copy::STACK_LOAD_FAILED,
                            &error,
                            Some(retry),
                            cx,
                        );
                    }
                }
            },
        );
    }

    fn probe_conflict_agent(
        &mut self,
        generation: u64,
        target: (String, String),
        cx: &mut Context<Self>,
    ) {
        let (operation_id, branch_name) = target;
        let reading =
            self.runtime.read_conflict_agent(self.path.clone(), operation_id, branch_name);
        self.spawn_stack_loading(
            copy::JOB_CHECKING_CONFLICT_AGENT,
            generation,
            reading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(readout) => {
                    let pending = view.stack.set_conflict_agent(readout.lane, readout.draft);
                    if let Some(run_id) = pending {
                        view.follow_conflict_agent(run_id, cx);
                    }
                }
                Err(error) => {
                    view.report_operation_error(
                        copy::STACK_CONFLICT_AGENT_CHECK_FAILED,
                        &error,
                        cx,
                    );
                }
            },
        );
    }

    fn follow_conflict_agent(&mut self, run_id: AgentRunId, cx: &mut Context<Self>) {
        let (operation_id, branch_name) = match self.stack.conflict_agent_target() {
            Ok(target) => target,
            Err(refusal) => return self.refuse_management(refusal.line(), cx),
        };
        let following = self.runtime.follow_conflict_agent(
            self.path.clone(),
            operation_id,
            branch_name,
            run_id,
        );
        self.spawn_tracked(
            copy::JOB_FOLLOWING_CONFLICT_AGENT,
            following,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(proposal) => view.stack.set_agent_proposal(run_id, proposal),
                Err(error) => {
                    view.report_operation_error(copy::STACK_CONFLICT_AGENT_RUN_FAILED, &error, cx);
                }
            },
        );
    }

    pub(super) fn advance_landing(&mut self, cx: &mut Context<Self>) {
        let pull_requests = &self.repository_pull_requests;
        let step = self.stack.landing_step(|number| pull_requests.open_pull_request(number));
        if let Some(plan) = step {
            self.spawn_stack_plan(plan, cx);
        }
    }

    fn announce_remembered_landing(&mut self, landing: RememberedLanding, cx: &mut Context<Self>) {
        let (title, detail) = match landing.state {
            Ok(receipt) => (copy::STACK_LAND_REMEMBERED, landing_summary(&receipt)),
            Err(failure) => (copy::STACK_RECALL_FAILED, failure),
        };
        let stack_id = landing.stack_id.as_str().to_owned();
        let action = self.retry_action(copy::STACK_ACTION_OPEN_STACK, cx, move |view, cx| {
            view.open_surface(RepositorySurface::Stack, cx);
            view.load_stacks(Some(stack_id.clone()), cx);
        });
        self.messages.update(cx, |messages, cx| {
            let severity = MessageSeverity::Warning;
            messages.push_severity(severity, title, Some(detail), Some(action), cx)
        });
    }

    fn report_landing(
        &mut self,
        run: &StackLandRun,
        waited_on: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = run.receipt.failure.clone() else {
            let still_waiting = run.receipt.results_bottom_to_top.iter().any(|result| {
                result.state == StackLandState::Queued
                    && waited_on == Some(result.change_request_number)
            });
            if !still_waiting {
                self.announce(copy::STACK_DONE, cx);
            }
            return;
        };
        if !run.receipt.restack_needed {
            self.warn(copy::STACK_LAND_STOPPED, Some(detail), cx);
            return;
        }
        let landed = run.receipt.stack_id.as_str().to_owned();
        let action = self.retry_action(copy::STACK_ACTION_PREVIEW, cx, move |view, cx| {
            view.stack.preview_restack_of(landed.clone());
            let wanted = view.stack.wanted_stack_id();
            view.load_stacks(wanted, cx);
        });
        push_severity(
            &self.messages,
            MessageSeverity::Warning,
            copy::STACK_LAND_STOPPED,
            Some(detail),
            Some(action),
            cx,
        );
    }

    pub(super) fn checked_out_tip(&self, path: &Path) -> Option<(PathBuf, String)> {
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let tip = if path == self.path {
            data.head_branch()?.target_sha.clone()
        } else {
            data.worktrees
                .listed()?
                .iter()
                .find(|tree| Path::new(&tree.path) == path && tree.branch_name.is_some())?
                .head_oid
                .clone()?
        };
        Some((path.to_path_buf(), tip))
    }

    pub(super) fn rewritten_from(
        &self,
        path: &Path,
        operations: &[MutationOperation],
    ) -> Option<(PathBuf, String)> {
        operations.iter().find_map(|operation| match operation {
            MutationOperation::ContinueBranchIntegrationRebase {
                source_worktree_path,
                request,
                ..
            } => Some((source_worktree_path.into(), request.expected_source_oid.clone())),
            MutationOperation::ContinueNativeRebase { .. }
            | MutationOperation::SkipNativeRebase { .. } => {
                Some((path.to_path_buf(), PREVIOUS_TIP.to_owned()))
            }
            MutationOperation::AmendCommit { .. }
            | MutationOperation::HistoryEdit { .. }
            | MutationOperation::ExecuteRebase { .. }
            | MutationOperation::RunNativeRebase { .. }
            | MutationOperation::ContinueRebase { .. }
            | MutationOperation::IntegrateBranches { .. }
            | MutationOperation::MergeWithChanges { .. } => self.checked_out_tip(path),
            _ => None,
        })
    }

    pub(super) fn announce_branches_above(
        &mut self,
        before: Option<(PathBuf, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some((path, old_tip)) = before else {
            return;
        };
        let reading = self.runtime.stranded_by(path, old_tip);
        self.spawn_tracked(copy::COMMON_LOADING_STACKS, reading, cx, |view, outcome, cx| {
            let (above, stack) = match outcome {
                Ok(found) => found,
                Err(error) => {
                    return view.report_operation_error(copy::BRANCHES_ABOVE_FAILED, &error, cx);
                }
            };
            let Some(detail) = texts::consequence::branches_above(&above) else {
                return;
            };
            let stack = match stack {
                Ok(stack) => stack,
                Err(error) => {
                    view.report_operation_error(copy::STACK_LOAD_FAILED, &error, cx);
                    None
                }
            };
            let action = stack.map(|id| {
                view.retry_action(copy::STACK_ACTION_OPEN_STACK, cx, move |view, cx| {
                    view.open_surface(RepositorySurface::Stack, cx);
                    view.load_stacks(Some(id.clone()), cx);
                })
            });
            view.messages.update(cx, |messages, cx| {
                let severity = MessageSeverity::Warning;
                messages.push_severity(severity, copy::BRANCHES_KEPT_OLD, Some(detail), action, cx)
            });
        });
    }

    pub(super) fn spawn_stack_plan(&mut self, plan: StackPlan, cx: &mut Context<Self>) {
        let (job, failure) = plan.job_and_failure();
        let generation = self.stack.generation();
        let closes_form = plan.closes_form();
        let done_line = plan.done_line();
        let reloads_on_failure = matches!(
            plan,
            StackPlan::Submit(..)
                | StackPlan::RecoverSubmission(_)
                | StackPlan::PreviewLand(_)
                | StackPlan::Land(..)
                | StackPlan::ContinueLanding(..)
        );
        let landing = plan.landing_stop();
        let waited_on = plan.waited_on();
        let warning_title = if matches!(plan, StackPlan::AdoptRemote { .. }) {
            copy::STACK_ADOPT_BIND_WARNING
        } else {
            copy::STACK_CREDENTIAL_WARNING
        };
        let (sink, warnings) = credential_warning_sink();
        let resend = match &plan {
            StackPlan::Submit(submission) => Some(LfsResend::Submission(submission.clone())),
            _ => None,
        };
        let path = self.path.clone();
        let working = self.runtime.run_stack_plan(self.path.clone(), plan, sink);
        self.spawn_tracked(job, working, cx, move |view, outcome, cx| {
            view.warn_stack(warning_title.as_str(), drain_warnings(warnings), cx);
            match outcome {
                Ok(StackOutcome::Previewed(preview)) => {
                    if view.stack.admits(generation) {
                        view.stack.set_preview(*preview);
                    }
                }
                Ok(StackOutcome::SubmissionPreviewed(preview)) => {
                    if view.stack.admits(generation) {
                        view.stack.set_submission(*preview);
                    }
                }
                Ok(StackOutcome::UpstreamChecked(check)) => {
                    if check.incomplete {
                        view.warn(copy::STACK_UPSTREAM_INCOMPLETE, None, cx);
                    }
                    if view.stack.admits(generation) {
                        view.stack.set_upstream(*check);
                    }
                }
                Ok(StackOutcome::Submitted(receipt)) => {
                    match submission_notice(&receipt) {
                        Some((line, detail)) => view.warn(line, Some(detail), cx),
                        None => view.announce(copy::STACK_DONE, cx),
                    }
                    view.stack.clear_preview();
                    view.reload(cx);
                }
                Ok(StackOutcome::LandPreviewed(offer)) => {
                    if view.stack.admits(generation) {
                        let repository = match repository_name(&view.path) {
                            Some(name) => name.to_owned(),
                            None => view.path.display().to_string(),
                        };
                        view.stack.set_land_offer(*offer, repository);
                    }
                }
                Ok(StackOutcome::Landed(run)) => {
                    let settling =
                        run.receipt.results_bottom_to_top.iter().any(|result| result.settling);
                    view.report_landing(&run, waited_on, cx);
                    if let Some(stop) = &landing {
                        view.stack.set_landed(stop, *run);
                    }
                    if !settling {
                        view.reload(cx);
                    }
                }
                Ok(StackOutcome::LayerRead(number, observed)) => {
                    if let Some(plan) = view.stack.layer_read(number, observed) {
                        view.spawn_stack_plan(plan, cx);
                    }
                }
                Ok(StackOutcome::Recovered) => {
                    view.announce(copy::STACK_RECOVERED, cx);
                    view.stack.clear_preview();
                    view.reload(cx);
                }
                Ok(StackOutcome::CheckoutsRefreshed(count)) => {
                    view.announce(
                        Label::sentence(move || copy::stack_checkouts_refreshed(count)),
                        cx,
                    );
                    view.stack.clear_preview();
                    view.reload(cx);
                }
                Ok(StackOutcome::Imported(imported)) => {
                    match import_issues(&imported) {
                        Some(detail) => view.warn(copy::STACK_IMPORT_UNVERIFIED, Some(detail), cx),
                        None => view.announce(copy::STACK_DONE, cx),
                    }
                    view.stack.forget_imports();
                    let tool = imported.record.snapshot.tool;
                    let handoff = Label::sentence(move || copy::stack_import_handoff(tool));
                    view.announce(handoff, cx);
                    view.stack.clear_preview();
                    view.reload(cx);
                }
                Ok(StackOutcome::ConflictAgentStarted(run_id)) => {
                    view.announce(copy::STACK_CONFLICT_AGENT_STARTED, cx);
                    match view.stack.track_agent_run(run_id) {
                        Ok(()) => view.follow_conflict_agent(run_id, cx),
                        Err(refusal) => view.refuse_management(refusal.line(), cx),
                    }
                }
                Ok(StackOutcome::ConflictAgentSettled) => {
                    view.stack.forget_agent_run();
                    view.announce(copy::STACK_DONE, cx);
                    view.reload(cx);
                }
                Ok(StackOutcome::Done) => {
                    match done_line {
                        Some(line) => view.announce(line, cx),
                        None => view.announce(copy::STACK_DONE, cx),
                    }
                    view.stack.clear_preview();
                    if closes_form {
                        view.stack.close_form();
                    }
                    view.reload(cx);
                }
                Err(error) => {
                    if let Some(resend) = resend
                        && view.ask_about_lfs_push(&error, &path, resend, cx)
                    {
                        return;
                    }
                    if let Some(stop) = &landing
                        && view.stack.fail_landing(stop)
                    {
                        view.recall_landings(cx);
                    }
                    let title = {
                        let cause = error.clone();
                        ::texts::Label::sentence(move || copy::stack_failure(failure, &cause))
                    };
                    match merged_layer_behind(&error) {
                        Some(branch_name) => {
                            let action = view.retry_action(
                                copy::STACK_ACTION_MARK_MERGED,
                                cx,
                                move |view, cx| {
                                    if let Err(refusal) =
                                        view.stack.request_mark_merged(&branch_name)
                                    {
                                        view.refuse_management(refusal.line(), cx);
                                    }
                                    cx.notify();
                                },
                            );
                            view.report_operation_error_with_action(
                                title,
                                &error,
                                Some(action),
                                cx,
                            );
                        }
                        None => view.report_operation_error(title, &error, cx),
                    }
                    if reloads_on_failure {
                        view.stack.clear_preview();
                        view.reload(cx);
                    }
                }
            }
        });
    }

    fn warn_unavailable_trunk(&mut self, cx: &mut Context<Self>) {
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        let branches = &data.branches;
        let unavailable = self.stack.unannounced_empty_trunk(|trunk| {
            branches
                .iter()
                .any(|branch| matches!(branch.kind, RefKind::LocalBranch) && branch.name == trunk)
        });
        if unavailable {
            self.warn(copy::STACK_TRUNK_UNAVAILABLE, None, cx);
        }
    }

    fn warn_stack(&mut self, title: &'static str, warnings: Vec<String>, cx: &mut Context<Self>) {
        for warning in warnings {
            self.warn(title, Some(warning), cx);
        }
    }

    fn stack_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let action = SidebarKey::of(&event.keystroke).and_then(|key| self.stack.key_action(key));
        if let Some(action) = action {
            self.stack_action(action, cx);
        }
    }

    pub(super) fn stack_panel(&self, cx: &mut Context<Self>) -> Div {
        let form = self.stack.renaming().then(|| StackFormView {
            subject: self.stack.form_subject(),
            input: self.search_field(STACK_INPUT_ID),
        });
        let linked = matches!(
            self.repository_pull_requests.body(),
            Some(RepositoryPullRequestsBody::Linked(_))
        );
        let body = self.stack.body(
            epoch_seconds(SystemTime::now()),
            self.stack_pull_requests(),
            linked,
            self.repository_data().and_then(|data| data.trunk()),
        );
        let plan = self.plan_surface(cx);
        let confirmation = self.stack.confirmation().map(|text| (text, self.stack.cancel_label()));
        let on_action: StackHandler = bind(&cx.entity(), Self::stack_action);
        stack_panel(
            &body,
            form,
            plan,
            self.stack_plan.has_draft(),
            confirmation,
            self.stack_side(cx),
            &on_action,
        )
    }

    fn stack_pull_requests(&self) -> &[PullRequestRowView] {
        match self.repository_pull_requests.body() {
            Some(RepositoryPullRequestsBody::Linked(view)) => &view.rows,
            _ => &[],
        }
    }

    fn hover_stack_pull_request(
        &mut self,
        key: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.hover_card(|view| &mut view.stack_pr_card, key, entered, pointer, None, cx);
    }

    fn stack_pull_request_hover(entity: &Entity<Self>) -> IssueHover {
        let entity = entity.clone();
        Rc::new(move |key: &str, entered: bool, pointer: Point<Pixels>, cx: &mut App| {
            entity.update(cx, |view, cx| view.hover_stack_pull_request(key, entered, pointer, cx));
        })
    }

    fn stack_pull_request_host(&self, cx: &mut Context<Self>) -> Option<Deferred> {
        let key = self.stack_pr_card.open()?;
        let row = self.stack_pull_requests().iter().find(|row| row.key == key)?;
        let on_hover = keyed_hover(&Self::stack_pull_request_hover(&cx.entity()), key);
        Some(hovercard_host(
            self.stack_pull_request_hovercard(row, cx).into_any_element(),
            theme::COMMIT_CARD_WIDTH_PX,
            self.stack_pr_card.anchor(),
            on_hover,
            None,
        ))
    }

    pub fn stack_pull_request_hovercard(
        &self,
        row: &PullRequestRowView,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let entity = cx.entity();
        let number = row.number;
        let on_open: crate::atoms::SharedClickHandler = Rc::new(move |_, _, cx| {
            entity.update(cx, |view, cx| {
                view.stack_pr_card.dismiss();
                view.show_repository_pull_request(number, cx);
            });
        });
        let messages = self.messages.clone();
        let on_browser = row.web_url.clone().map(|url| -> crate::atoms::ClickHandler {
            Box::new(move |_, _, cx| {
                open_external(Ok(Some(url.clone())), copy::REVIEW_OPEN_FAILED, &messages, None, cx)
            })
        });
        pull_request_hovercard(row, on_open, on_browser)
    }

    fn focused_pull_request_detail(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let focused = self.stack.focused_pull_request_number(self.stack_pull_requests())?;
        let selected = self.repository_pull_requests.selected_row()?;
        (selected.number == focused)
            .then(|| self.pull_request_detail_body(DetailPlacement::Inline, cx))
    }

    fn select_focused_stack_pull_request(&mut self, cx: &mut Context<Self>) {
        let focused = self.stack.focused_pull_request_number(self.stack_pull_requests());
        let selected = self.repository_pull_requests.selected_row().map(|row| row.number);
        if let Some(number) = focused.filter(|number| selected != Some(*number)) {
            self.select_repository_pull_request(number, cx);
        }
    }

    pub(super) fn show_repository_pull_request(&mut self, number: u64, cx: &mut Context<Self>) {
        let model = &mut self.repository_pull_requests;
        let unlisted = !model.lists(number);
        let switched = unlisted && model.set_state_filter(PullRequestStateFilter::All);
        self.select_repository_pull_request(number, cx);
        if unlisted && self.subview == RepositorySubview::PullRequests {
            if switched {
                self.reload_repository_pull_requests(cx);
            } else if !self.repository_pull_requests.is_loading() {
                self.settle_requested_selection(self.repository_pull_requests.generation(), cx);
            }
        }
        self.show_subview(RepositorySubview::PullRequests, cx);
    }

    pub(super) fn select_repository_pull_request(&mut self, number: u64, cx: &mut Context<Self>) {
        if let Some((repository, number)) = self.repository_pull_requests.request_selection(number)
        {
            self.load_ci_insights(repository, number, cx);
        }
        self.load_outbox(cx);
    }

    fn stack_side<'a>(&'a self, cx: &'a mut Context<Self>) -> StackSide<'a> {
        let on_intent: IntentAction = bind(&cx.entity(), Self::detail_intent);
        let handle = (!self.inspector.is_collapsed())
            .then(|| self.split_handle(INSPECTOR_SPLIT_HANDLE_ID, SplitSide::Inspector, cx));
        let entity = cx.entity();
        let on_key = Rc::new(move |event: &KeyDownEvent, cx: &mut App| {
            entity.update(cx, |view, cx| view.stack_key(event, cx))
        });
        let dismiss_entity = cx.entity();
        let on_dismiss: crate::molecules::DismissHandler = Rc::new(move |cx: &mut App| {
            dismiss_entity.update(cx, |view, cx| {
                view.stack_pr_card.dismiss();
                cx.notify();
            })
        });
        let on_hover = Self::stack_pull_request_hover(&cx.entity());
        let card_host = self.stack_pull_request_host(cx);
        let pull_request = self.focused_pull_request_detail(cx);
        StackSide {
            marks: StackMarks { marks: &self.agent_marks, open_run: Self::view_run(&cx.entity()) },
            cards: StackCards {
                on_hover,
                on_dismiss,
                links: self.title_links(&cx.entity()),
                focus: (&self.stack_badge_focus, &**cx),
            },
            card_host,
            tree: StackTree { handle: self.stack_focus_handle.clone(), on_key },
            layout: &self.inspector,
            on_intent,
            handle,
            pull_request,
        }
    }
}
