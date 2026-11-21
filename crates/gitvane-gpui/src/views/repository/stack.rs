use std::rc::Rc;
use std::time::SystemTime;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, ClipboardItem, Context, Div, KeyDownEvent, MouseButton, MouseDownEvent,
    Stateful, WeakEntity, Window,
};

use shared_types::{AgentRunId, RefKind, StackDiscoveryState};

use super::{RepositoryState, RepositoryView};
use crate::atoms::{edited_query, search_field};
use crate::copy;
use crate::element_ids::{INSPECTOR_SPLIT_HANDLE_ID, STACK_INPUT_ID};
use crate::jobs::{JobAction, JobOutcome, track};
use crate::model::is_browsable;
use crate::model::times::epoch_seconds;
use crate::model::{
    ConflictScope, SplitSide, StackAction, StackAttention, StackField, StackOutcome, StackPlan,
    StackRefusal, import_issues, submission_notice,
};
use crate::organisms::{
    DetailIntent, IntentAction, StackFormView, StackHandler, StackSide, stack_panel,
};
use crate::runtime::{credential_warning_sink, drain_warnings};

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
        match action {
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
                let selection = self.stack.upstream_stack_id();
                self.select_stack(selection, cx);
            }
            StackAction::Preview => self.run_stack(self.stack.preview_plan(), cx),
            StackAction::PreviewSubtree => self.run_stack(self.stack.subtree_plan(), cx),
            StackAction::PreviewSubmission => self.run_stack(self.stack.submission_plan(), cx),
            StackAction::SubmitSubtree => self.run_stack(self.stack.submit_subtree_plan(), cx),
            StackAction::Submit => {
                if let Err(refusal) = self.stack.request_submit() {
                    self.refuse_management(refusal.line(), cx);
                }
            }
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
            StackAction::SetMode(mode) => self.stack.set_mode(mode),
            StackAction::SelectBranch(index) => {
                if let Err(refusal) = self.stack.focus_branch(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::WalkPrevious => self.step_stack_focus(false, cx),
            StackAction::WalkNext => self.step_stack_focus(true, cx),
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
            StackAction::ReviewImport(index) => {
                if let Err(refusal) = self.stack.review_import(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::ToggleMembership(position) => {
                if let Err(refusal) = self.stack.toggle_membership(position) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::DismissImport(index) => {
                if let Err(refusal) = self.stack.dismiss_import(index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::DismissHandoff => self.stack.dismiss_handoff(),
            StackAction::CloseImportReview => self.stack.close_import_review(),
            StackAction::Recover(index) => self.run_stack(self.stack.recover_plan(index), cx),
            StackAction::Adopt(index) => self.run_stack(self.stack.adopt_plan(index), cx),
            StackAction::Checkout(index) => self.run_stack(self.stack.checkout_plan(index), cx),
            StackAction::AdoptTip(index) => self.run_stack(self.stack.adopt_tip_plan(index), cx),
            StackAction::OpenPullRequest(index) => {
                self.run_stack(self.stack.pull_request_plan(index), cx)
            }
            StackAction::OpenDiff(index) => match self.stack.diff_oids(index) {
                Ok((old, new)) => self.load_short_compare(old, new, cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::CopyName(index) => match self.stack.branch_name(index) {
                Ok(name) => cx.write_to_clipboard(ClipboardItem::new_string(name)),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::OpenCreate => {
                let branches = self.local_branch_names();
                self.stack.open_create(branches);
            }
            StackAction::SetSelectOpen(field, open) => self.stack.set_select_open(field, open),
            StackAction::ChooseBranch(field, index) => {
                if let Err(refusal) = self.stack.choose_branch(field, index) {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::OpenRename => {
                if let Err(refusal) = self.stack.open_rename() {
                    self.refuse_management(refusal.line(), cx);
                }
            }
            StackAction::CloseForm => self.stack.close_form(),
            StackAction::Rename => self.run_stack(self.stack.rename_plan(), cx),
            StackAction::Create => self.run_stack(self.stack.create_plan(), cx),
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
                Ok(path) => self.open_conflicts(ConflictScope::Worktree(path), cx),
                Err(refusal) => self.refuse_management(refusal.line(), cx),
            },
            StackAction::ResolveWithAgent => self.run_stack(self.stack.conflict_agent_plan(), cx),
            StackAction::AcceptAgentProposal => self.run_stack(self.stack.accept_agent_plan(), cx),
            StackAction::RejectAgentProposal => self.run_stack(self.stack.reject_agent_plan(), cx),
            StackAction::ResolveBranch(index) => match self.stack.resolve_branch(index) {
                Ok(path) => self.open_conflicts(ConflictScope::Worktree(path), cx),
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
            StackAction::ToggleRestoreOverflow => self.stack.toggle_restore_overflow(),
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
        self.sync_stack_jobs(cx);
        cx.notify();
    }

    pub(super) fn finish_stack_jobs_on_release(&self, cx: &mut Context<Self>) {
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        cx.on_release(move |view, cx| {
            for (id, _) in &view.stack_jobs {
                if let Err(error) =
                    jobs.update(cx, |jobs, cx| jobs.finish(*id, JobOutcome::Cancelled, cx))
                {
                    messages.update(cx, |messages, cx| {
                        messages.push(copy::JOB_UNTRACKED, Some(error.to_string()), cx)
                    });
                }
            }
        })
        .detach();
    }

    fn sync_stack_jobs(&mut self, cx: &mut Context<Self>) {
        let wanted = self.stack.attention();
        let (kept, ended): (Vec<_>, Vec<_>) = std::mem::take(&mut self.stack_jobs)
            .into_iter()
            .partition(|(_, tracked)| wanted.iter().any(|entry| entry.kind == tracked.kind));
        for (id, _) in ended {
            self.settle_stack_job(id, JobOutcome::Finished, cx);
        }
        self.stack_jobs = kept;
        for attention in wanted {
            let tracked =
                self.stack_jobs.iter().position(|(_, tracked)| tracked.kind == attention.kind);
            let label = match attention.entry.detail.is_empty() {
                true => attention.entry.label.clone(),
                false => [attention.entry.label.as_str(), attention.entry.detail.as_str()]
                    .join(copy::STACK_DETAIL_SEPARATOR),
            };
            let actions: Vec<JobAction> = attention
                .entry
                .actions
                .iter()
                .map(|&(action, action_label)| {
                    self.job_action(action_label, cx, move |view, cx| view.stack_action(action, cx))
                })
                .collect();
            match tracked {
                Some(index) if self.stack_jobs[index].1 == attention => {}
                Some(index) => {
                    let id = self.stack_jobs[index].0;
                    if let Err(error) =
                        self.jobs.update(cx, |jobs, cx| jobs.revise(id, label, actions, cx))
                    {
                        self.messages.update(cx, |messages, cx| {
                            messages.push(copy::JOB_UNTRACKED, Some(error.to_string()), cx)
                        });
                    }
                    self.stack_jobs[index].1 = attention;
                }
                None => {
                    let id = self
                        .jobs
                        .update(cx, |jobs, cx| jobs.start_with_actions(label, actions, cx));
                    self.stack_jobs.push((id, attention));
                }
            }
        }
    }

    fn settle_stack_job(&self, id: u64, outcome: JobOutcome, cx: &mut Context<Self>) {
        if let Err(error) = self.jobs.update(cx, |jobs, cx| jobs.finish(id, outcome, cx)) {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::JOB_UNTRACKED, Some(error.to_string()), cx)
            });
        }
    }

    fn step_stack_focus(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Err(refusal) = self.stack.step_focus(forward) {
            self.refuse_management(refusal.line(), cx);
        }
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
            Ok(plan) => self.spawn_stack_plan(plan, cx),
            Err(refusal) => self.refuse_management(refusal.line(), cx),
        }
    }

    fn load_stack_imports(&mut self, generation: u64, cx: &mut Context<Self>) {
        let reading = self.runtime.read_stack_imports(self.path.clone());
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_DETECTING_STACK_IMPORTS, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if !view.stack.admits(generation) {
                        return;
                    }
                    match outcome {
                        Ok(readout) => {
                            let details = readout
                                .unsupported
                                .iter()
                                .map(|unsupported| {
                                    copy::stack_import_unsupported(
                                        unsupported.tool,
                                        &unsupported.found,
                                    )
                                })
                                .collect();
                            for detail in view.stack.unannounced_unsupported(details) {
                                view.warn(copy::STACK_IMPORT_UNSUPPORTED, Some(detail), cx);
                            }
                            view.stack.set_imports(readout.offers);
                        }
                        Err(error) => {
                            view.report_operation_error(
                                copy::STACK_IMPORT_DETECT_FAILED,
                                &error,
                                cx,
                            );
                        }
                    }
                    view.sync_stack_jobs(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn load_stacks(&mut self, wanted: Option<String>, cx: &mut Context<Self>) {
        let generation = self.stack.begin_load();
        let retry_target = wanted.clone();
        let reading = self.runtime.read_stacks(self.path.clone(), wanted);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_STACKS, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if !view.stack.admits(generation) {
                        return;
                    }
                    match outcome {
                        Ok(data) => {
                            let available = !matches!(
                                data.listing.discovery_state,
                                StackDiscoveryState::RepositoryUnavailable
                            );
                            view.stack.set_data(data, epoch_seconds(SystemTime::now()));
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
                            view.sync_stack_jobs(cx);
                        }
                        Err(error) => {
                            let retry = view.retry_action(copy::RETRY, cx, move |view, cx| {
                                view.load_stacks(retry_target.clone(), cx)
                            });
                            view.report_operation_error_with_action(
                                copy::STACK_LOAD_FAILED,
                                &error,
                                Some(retry),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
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
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_CHECKING_CONFLICT_AGENT, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if !view.stack.admits(generation) {
                        return;
                    }
                    match outcome {
                        Ok(readout) => {
                            let pending =
                                view.stack.set_conflict_agent(readout.lane, readout.draft);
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
                    }
                    cx.notify();
                });
            }
        })
        .detach();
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
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_FOLLOWING_CONFLICT_AGENT, following, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(proposal) => view.stack.set_agent_proposal(run_id, proposal),
                        Err(error) => {
                            view.report_operation_error(
                                copy::STACK_CONFLICT_AGENT_RUN_FAILED,
                                &error,
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn spawn_stack_plan(&mut self, plan: StackPlan, cx: &mut Context<Self>) {
        let job = plan.job();
        let failure = plan.failure();
        let generation = self.stack.generation();
        let closes_form = plan.closes_form();
        let done_line = plan.done_line();
        let reloads_on_failure =
            matches!(plan, StackPlan::Submit(_) | StackPlan::RecoverSubmission(_));
        let (sink, warnings) = credential_warning_sink();
        let working = self.runtime.run_stack_plan(self.path.clone(), plan, sink);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, job, working, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.warn_credentials(drain_warnings(warnings), cx);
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
                                view.sync_stack_jobs(cx);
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
                        Ok(StackOutcome::Recovered) => {
                            view.announce(copy::STACK_RECOVERED, cx);
                            view.stack.clear_preview();
                            view.reload(cx);
                        }
                        Ok(StackOutcome::Imported(imported)) => {
                            match import_issues(&imported) {
                                Some(detail) => {
                                    view.warn(copy::STACK_IMPORT_UNVERIFIED, Some(detail), cx)
                                }
                                None => view.announce(copy::STACK_DONE, cx),
                            }
                            view.stack.forget_imports();
                            view.stack.note_handoff(imported.record.snapshot.tool);
                            view.stack.clear_preview();
                            view.reload(cx);
                        }
                        Ok(StackOutcome::PullRequestUrl(url)) => {
                            if is_browsable(&url) {
                                cx.open_url(&url);
                            } else {
                                view.warn(copy::STACK_OPEN_PR_FAILED, None, cx);
                            }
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
                            view.report_operation_error(failure, &error, cx);
                            if reloads_on_failure {
                                view.stack.clear_preview();
                                view.reload(cx);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn local_branch_names(&self) -> Vec<String> {
        let RepositoryState::Ready(data) = &self.state else {
            return Vec::new();
        };
        data.branches
            .iter()
            .filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
            .map(|branch| branch.name.clone())
            .collect()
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

    fn warn_credentials(&mut self, warnings: Vec<String>, cx: &mut Context<Self>) {
        for warning in warnings {
            self.warn(copy::STACK_CREDENTIAL_WARNING, Some(warning), cx);
        }
    }

    pub(super) fn stack_panel(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let form = self.stack.form().map(|kind| StackFormView {
            kind,
            subject: self.stack.form_subject(),
            inputs: kind
                .fields()
                .iter()
                .map(|field| self.stack_input(*field, window, cx))
                .collect(),
            selects: self.stack.create_selects(),
        });
        stack_panel(
            &self.stack.body(epoch_seconds(SystemTime::now())),
            form,
            self.stack.confirmation(),
            self.stack_side(cx),
            &self.stack_handler(cx),
        )
    }

    fn stack_input(
        &self,
        field: StackField,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let focus = &self.stack_focus;
        let target = focus.clone();
        search_field(
            STACK_INPUT_ID,
            self.stack.draft(field),
            copy::STACK_NAME_PLACEHOLDER,
            focus.is_focused(window),
        )
        .track_focus(focus)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _: &MouseDownEvent, window, cx| window.focus(&target, cx)),
        )
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
            if let Some(draft) = edited_query(this.stack.draft(field), &event.keystroke) {
                this.stack.set_draft(field, draft);
                cx.notify();
            }
        }))
    }

    fn stack_side(&self, cx: &mut Context<Self>) -> StackSide<'_> {
        let entity = cx.entity();
        let on_intent: IntentAction = Rc::new(move |intent: DetailIntent, cx: &mut App| {
            entity.update(cx, |view, cx| view.detail_intent(intent, cx));
        });
        let handle = (!self.inspector.is_collapsed())
            .then(|| self.split_handle(INSPECTOR_SPLIT_HANDLE_ID, SplitSide::Inspector, cx));
        StackSide { layout: &self.inspector, on_intent, handle }
    }

    fn stack_handler(&self, cx: &mut Context<Self>) -> StackHandler {
        let entity = cx.entity();
        Rc::new(move |action: StackAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.stack_action(action, cx))
        })
    }
}
