use crate::messages::plain_failure;
use crate::messages::{MessageSeverity, push_severity};
use crate::model::RepositoryKind;
use crate::views::bind;
use std::rc::Rc;
use texts::Caption;
use texts::errors::shown;

use gitvane_core::stack_plan::local_branch_names;
use gpui::{
    AnyElement, App, AsyncApp, Context, Div, IntoElement, ParentElement, Pixels, Point,
    SharedString, Styled, WeakEntity, div,
};
use shared_errors::{Error, Result};
use shared_types::LocalPullRequestId;
use workspace_runtime::agent_author::PullRequestRef;
use workspace_runtime::agent_bus::ReviewBridgeOutcome;

use super::{DiffReading, DiffSlot, RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::split_gutter;
use crate::copy;
use crate::element_ids::{
    REPO_PR_DETAIL_SPLIT_HANDLE_ID, REVIEW_SIDE_HANDLE_ID, REVIEW_TREE_HANDLE_ID,
};
use crate::jobs::{JobCanceller, is_cancelled, track_cancellable};
use crate::model::{
    DiffStatus, FooterBranch, FooterHead, HeadChip, LocalReviewAction, LocalReviewField,
    MergeChoice, RepositoryPullRequestsBody, SplitSide,
    times::{MILLIS_PER_SECOND, absolute_label},
};
use crate::molecules::RowContext;
use crate::organisms::{
    LocalReviewWorkspace, ReviewGutters, local_review_workspace, review_send_dialog,
};
use crate::runtime::RuntimeFuture;
use gpui_base::v_flex;

impl RepositoryView {
    pub fn footer_label(&self) -> SharedString {
        match (self.remote_host.as_deref(), self.shows_path()) {
            (Some(location), _) => {
                SharedString::from(copy::footer_remote_repository(&self.repository_label, location))
            }
            (None, true) => SharedString::from(copy::home_relative(&self.path)),
            (None, false) => self.repository_label.clone(),
        }
    }

    pub fn footer_branch(&self, cx: &App) -> Option<FooterBranch> {
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let changes = self.working.change_count()?;
        let mut branch = FooterBranch::from_head(
            HeadChip::of(data, self.working.unborn_branch(), Some(changes)),
            changes,
        );
        match self.kind() {
            RepositoryKind::Git => {}
            RepositoryKind::Jujutsu => branch.head = FooterHead::Jujutsu,
            RepositoryKind::Lore => branch.head = FooterHead::Lore,
        }
        let status = data.fetch_status.listed();
        branch.fetch_age = match status {
            Some(status) => copy::fetch_age(status.fetched_at),
            None => copy::FETCH_AGE_UNAVAILABLE.to_owned(),
        };
        branch.fetch_hint = match data.fetch_status.failure() {
            Some(error) => plain_failure(error.to_string()),
            None => match status
                .and_then(|status| status.fetched_at)
                .and_then(|at| at.checked_mul(MILLIS_PER_SECOND))
                .and_then(absolute_label)
            {
                Some(label) => label,
                None => copy::FETCHED_UNAVAILABLE.to_owned(),
            },
        };
        let state = data
            .common_directory
            .as_ref()
            .zip(cx.try_global::<crate::model::FetchHistory>())
            .and_then(|(common, history)| {
                let upstream = data.head_branch()?.upstream.as_deref()?;
                let remote = data
                    .remotes
                    .iter()
                    .filter(|remote| upstream.starts_with(&format!("{}/", remote.name)))
                    .max_by_key(|remote| remote.name.len())?;
                history.0.get(&(common.clone(), remote.name.clone()))
            });
        branch.fetch_failed = state.is_some_and(|state| state.failures > 0);
        if let Some(error) = state.and_then(|state| state.last_error.as_deref()) {
            branch.fetch_hint.push('\n');
            branch.fetch_hint.push_str(&plain_failure(error.to_owned()));
        }
        Some(branch)
    }

    pub fn review_label(&self) -> Option<SharedString> {
        self.local_review.record().map(|record| SharedString::from(record.title.clone()))
    }

    pub fn open_local_review(&mut self, id: String, cx: &mut Context<Self>) {
        self.review_diff.reset();
        self.local_review.open(id);
        self.reload_local_review(cx);
    }

    pub(super) fn close_local_review(&mut self) {
        self.review_diff.reset();
        self.dependencies_mut(DiffSlot::Review).clear();
        self.local_review.close();
    }

    fn load_local_review_diff(&mut self, cx: &mut Context<Self>) {
        let Some(record) = self.local_review.record().cloned() else {
            return;
        };
        self.local_review.select_file(None);
        self.dependencies_mut(DiffSlot::Review)
            .set_commit(record.head_oid.as_str(), &[record.base_oid.as_str().to_owned()]);
        let subject = record.title.clone();
        let reading = DiffReading::new(self.path.clone(), |path| {
            self.runtime.local_review_diff(path, record)
        });
        self.load_diff_with(&subject, reading, DiffSlot::Review, cx);
    }

    fn select_local_review_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.review_diff.file_entries().get(index) else {
            let error = Error::Validation { reason: copy::LOCAL_REVIEW_FILE_MISSING.to_owned() };
            self.report_operation_error(copy::LOCAL_REVIEW_LOAD_FAILED, &error, cx);
            return;
        };
        let path = entry.path.clone();
        self.local_review.select_file(Some(index));
        self.open_diff(cx);
        self.show_loaded_file(&path, cx);
        self.select_dependency_file();
    }

    fn reload_local_review(&mut self, cx: &mut Context<Self>) {
        let Some((generation, id)) = self.local_review.begin_reload() else {
            return;
        };
        let loading =
            self.runtime.open_local_review(self.path.clone(), LocalPullRequestId::new(id));
        self.spawn_loading(
            copy::JOB_LOADING_LOCAL_REVIEW,
            loading,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok(snapshot) => {
                        if view.local_review.apply(generation, snapshot) {
                            view.load_local_review_diff(cx);
                            view.load_local_review_runs(cx);
                        }
                    }
                    Err(error) => {
                        if view.local_review.fail(generation) {
                            view.report_operation_error(copy::LOCAL_REVIEW_LOAD_FAILED, &error, cx);
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    fn load_local_review_runs(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.local_review.id().map(str::to_owned) else {
            return;
        };
        let loading = self.runtime.pull_request_runs(
            self.path.clone(),
            PullRequestRef::Local(id.clone()),
            self.local_review.runs_mut().stamp(),
        );
        self.spawn_loading(copy::JOB_LOADING_REVIEW_RUNS, loading, cx, move |view, outcome, cx| {
            if view.local_review.id() != Some(id.as_str()) {
                return;
            }
            match outcome {
                Ok(None) => {}
                Ok(Some(found)) => {
                    if let Some(count) = view.local_review.runs_mut().settle(found) {
                        view.messages.update(cx, |messages, cx| {
                            let text = copy::review_runs_unreadable(count);
                            messages.push_severity(MessageSeverity::Warning, text, None, None, cx)
                        });
                    }
                }
                Err(error) => {
                    view.local_review.runs_mut().clear();
                    view.report_operation_error(copy::REVIEW_RUNS_LOAD_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
    }

    pub(super) fn local_review_action(
        &mut self,
        action: LocalReviewAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            LocalReviewAction::Close => {
                self.close_local_review();
                self.refresh_coupling(cx);
            }
            LocalReviewAction::SelectTab(tab) => self.local_review.select_tab(tab),
            LocalReviewAction::Edit(field, text) => self.local_review.set_text(field, text),
            LocalReviewAction::Menu(menu) => self.local_review.set_menu(menu),
            LocalReviewAction::AdvanceHead => self.advance_local_review(cx),
            LocalReviewAction::RunChecks => self.run_local_checks(cx),
            LocalReviewAction::Ask(choice) => self.local_review.ask(choice),
            LocalReviewAction::CancelMerge => self.local_review.cancel_ask(),
            LocalReviewAction::Runs(intent) => {
                if let Some(run) = self.local_review.runs_mut().apply(intent) {
                    cx.emit(RepositoryEvent::OpenAgentRun(run));
                }
            }
            LocalReviewAction::ConfirmMerge => {
                if let Some(choice) = self.local_review.take_ask() {
                    self.merge_local_review(choice, cx);
                }
            }
            LocalReviewAction::SelectThread(id) => self.local_review.select_thread(id),
            LocalReviewAction::ToggleResolved(id) => self.resolve_local_review_thread(&id, cx),
            LocalReviewAction::SendReply => self.reply_local_review_thread(cx),
            LocalReviewAction::SelectFile(index) => self.select_local_review_file(index, cx),
            LocalReviewAction::ReviseWithAgent => self.revise_local_review_with_agent(cx),
            LocalReviewAction::CancelAgentRun => self.local_review.cancel_agent_run(),
            LocalReviewAction::SettleSuggestion(id, accept) => {
                self.settle_local_agent_suggestion(&id, accept, cx);
            }
            LocalReviewAction::AskSend => self.ask_local_review_send(cx),
            LocalReviewAction::CancelSend => self.local_review.cancel_send(),
            LocalReviewAction::ConfirmSend => self.send_local_review_comments(cx),
            LocalReviewAction::ToggleUnverified(index) => {
                self.local_review.toggle_unverified(index)
            }
        }
        cx.notify();
    }

    fn ask_local_review_send(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.local_review.id().map(str::to_owned) else {
            return;
        };
        let finding = self.runtime.local_review_send_target(self.path.clone(), id.clone());
        self.spawn_tracked(None, finding, cx, move |view, outcome, cx| {
            match outcome {
                Ok(Some(run)) => {
                    view.local_review.ask_send(&id, run);
                    if view.local_review.sending().is_some() {
                        view.local_review_send.open();
                    }
                }
                Ok(None) => view.messages.update(cx, |messages, cx| {
                    let line = copy::LOCAL_REVIEW_SEND_NO_RUN;
                    messages.push_severity(MessageSeverity::Info, line, None, None, cx)
                }),
                Err(error) => {
                    view.report_operation_error(copy::LOCAL_REVIEW_SEND_TARGET_FAILED, &error, cx)
                }
            }
            cx.notify();
        });
    }

    fn send_local_review_comments(&mut self, cx: &mut Context<Self>) {
        let Some((id, message, run)) = self.local_review.take_send() else {
            return;
        };
        let sending = self.runtime.send_local_review_comments(self.path.clone(), id, message, run);
        self.spawn_tracked(copy::JOB_BRIDGING_REVIEW_COMMENT, sending, cx, |view, outcome, cx| {
            match outcome {
                Ok(bridge) => {
                    let text = shown(ReviewBridgeOutcome::from_bridge(&bridge).text()).to_owned();
                    push_severity(&view.messages, MessageSeverity::Info, text, None, None, cx);
                }
                Err(error) => {
                    view.report_operation_error(copy::REVIEW_AGENT_BRIDGE_FAILED, &error, cx)
                }
            }
        });
    }

    pub(super) fn local_review_send_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sending = self.local_review.sending()?;
        let on_action = bind(&cx.entity(), Self::local_review_action);
        Some(review_send_dialog(sending, &self.local_review_send.focus, &on_action))
    }

    fn mutate_local_review<T: 'static>(
        &mut self,
        draft: Result<T>,
        job: ::texts::Text,
        failure: impl Into<Caption>,
        start: impl FnOnce(&Self, T) -> RuntimeFuture<Option<String>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let failure: Caption = failure.into();
        let draft = match draft {
            Ok(draft) => draft,
            Err(error) => {
                self.report_operation_error(failure, &error, cx);
                return false;
            }
        };
        if !self.local_review.begin_busy() {
            return false;
        }
        let running = start(self, draft);
        self.spawn_tracked(job, running, cx, move |view, outcome, cx| {
            view.local_review.finish_busy();
            match outcome {
                Ok(projection_failure) => {
                    if let Some(detail) = projection_failure {
                        push_severity(
                            &view.messages,
                            MessageSeverity::Warning,
                            copy::LOCAL_REVIEW_PROJECTION_FAILED,
                            Some(detail),
                            None,
                            cx,
                        );
                    }
                    view.reload_repository_pull_requests(cx);
                }
                Err(error) => view.report_operation_error(failure, &error, cx),
            }
            view.reload_local_review(cx);
            cx.notify();
        });
        true
    }

    fn advance_local_review(&mut self, cx: &mut Context<Self>) {
        let draft = self.local_review.advance_draft();
        self.mutate_local_review(
            draft,
            copy::JOB_ADVANCING_LOCAL_REVIEW,
            copy::LOCAL_REVIEW_ADVANCE_FAILED,
            |view, (record, head)| {
                view.runtime.advance_local_review(view.path.clone(), record, head)
            },
            cx,
        );
    }

    fn run_local_checks(&mut self, cx: &mut Context<Self>) {
        let draft = self.local_review.checks_draft();
        self.mutate_local_review(
            draft,
            copy::JOB_RUNNING_LOCAL_CHECKS,
            copy::LOCAL_REVIEW_CHECKS_FAILED,
            |view, record| view.runtime.run_local_checks(view.path.clone(), record),
            cx,
        );
    }

    fn revise_local_review_with_agent(&mut self, cx: &mut Context<Self>) {
        let record = match self.local_review.checks_draft() {
            Ok(record) => record,
            Err(error) => {
                self.report_operation_error(copy::LOCAL_REVIEW_REVISE_FAILED, &error, cx);
                return;
            }
        };
        let Some(cancel) = self.local_review.begin_agent_run() else {
            return;
        };
        let canceller: JobCanceller = {
            let cancel = cancel.clone();
            Rc::new(move |_, _: &mut App| cancel.cancel())
        };
        let running =
            self.runtime.revise_local_review_with_agent(self.path.clone(), record, cancel);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track_cancellable(
                &jobs,
                &messages,
                copy::JOB_REVISING_LOCAL_REVIEW,
                canceller,
                running,
                cx,
            )
            .await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.local_review.finish_agent_run();
                    if let Err(error) = outcome
                        && !is_cancelled(&error)
                    {
                        view.report_operation_error(copy::LOCAL_REVIEW_REVISE_FAILED, &error, cx);
                    }
                    view.reload_local_review(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn settle_local_agent_suggestion(&mut self, id: &str, accept: bool, cx: &mut Context<Self>) {
        let draft = self.local_review.settle_draft(id, accept);
        self.mutate_local_review(
            draft,
            copy::JOB_SETTLING_LOCAL_REVIEW,
            copy::LOCAL_REVIEW_SETTLE_FAILED,
            |view, (record, suggestion, accept)| {
                view.runtime.settle_local_agent_suggestion(
                    view.path.clone(),
                    record,
                    suggestion,
                    accept,
                )
            },
            cx,
        );
    }

    fn merge_local_review(&mut self, choice: MergeChoice, cx: &mut Context<Self>) {
        let draft = self.local_review.merge_draft();
        self.mutate_local_review(
            draft,
            copy::JOB_MERGING_LOCAL_REVIEW,
            copy::LOCAL_REVIEW_MERGE_FAILED,
            move |view, (record, target)| {
                view.runtime.merge_local_review(view.path.clone(), record, target, choice)
            },
            cx,
        );
    }

    fn reply_local_review_thread(&mut self, cx: &mut Context<Self>) {
        if self.local_review.is_busy() {
            return;
        }
        let draft = self.local_review.reply_draft();
        let started = self.mutate_local_review(
            draft,
            copy::JOB_REPLYING_LOCAL_REVIEW,
            copy::LOCAL_REVIEW_REPLY_FAILED,
            |view, (record, thread, body)| {
                view.runtime.reply_local_review_thread(view.path.clone(), record, thread, body)
            },
            cx,
        );
        if started {
            self.local_review.set_text(LocalReviewField::Reply, String::new());
        }
    }

    fn resolve_local_review_thread(&mut self, id: &str, cx: &mut Context<Self>) {
        let draft = self.local_review.resolve_draft(id);
        self.mutate_local_review(
            draft,
            copy::JOB_RESOLVING_LOCAL_REVIEW,
            copy::LOCAL_REVIEW_RESOLVE_FAILED,
            |view, (record, thread, resolved)| {
                view.runtime.resolve_local_review_thread(
                    view.path.clone(),
                    record,
                    thread,
                    resolved,
                )
            },
            cx,
        );
    }

    fn local_review_workspace(&self, available_width: f32, cx: &mut Context<Self>) -> Div {
        let files = (self.review_diff.status() == DiffStatus::Ready)
            .then(|| self.review_diff.file_entries().to_vec());
        let view = self.local_review.view(files);
        let entity = cx.entity();
        let on_file_context: RowContext =
            Rc::new(move |index: usize, position: Point<Pixels>, cx: &mut App| {
                entity.update(cx, |view, cx| view.open_review_file_menu(index, position, cx))
            });
        let shown =
            view.is_some() && !self.diff_pane.is_closed() && self.review_diff.subject().is_some();
        let diff = shown.then(|| self.diff_surface(cx));
        let gutters = ReviewGutters {
            tree: self.split_handle(REVIEW_TREE_HANDLE_ID, SplitSide::ReviewTree, cx),
            side: self.split_handle(REVIEW_SIDE_HANDLE_ID, SplitSide::ReviewSide, cx),
        };
        let branches = self
            .repository_data()
            .into_iter()
            .flat_map(|data| local_branch_names(&data.branches))
            .collect::<Vec<_>>();
        local_review_workspace(
            LocalReviewWorkspace {
                branches: &branches,
                view: view.as_ref(),
                availability: self.local_review.availability(),
                tree_width: self.review_panes.tree().width,
                side_width: self.review_panes.side_width(available_width),
                diff,
            },
            gutters,
            &bind(&cx.entity(), Self::local_review_action),
            &on_file_context,
        )
    }

    pub(super) fn pull_requests_surface(
        &self,
        available_width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.local_review.is_open() {
            return self.local_review_workspace(available_width, cx);
        }
        let linked =
            matches!(self.pull_requests_body(), Some(RepositoryPullRequestsBody::Linked(_)));
        let panel = self.pull_requests_panel(cx);
        let panel = if linked {
            Self::fixed_subview_body(self.subview, panel.flex_1().min_h_0()).into_any_element()
        } else {
            Self::subview_body(self.subview, panel).into_any_element()
        };
        let list = v_flex().flex_1().min_w_0().min_h_0().child(panel);
        let layout = div().flex().flex_1().min_h_0().child(list);
        if !linked {
            return layout;
        }
        let handle = self.split_handle(REPO_PR_DETAIL_SPLIT_HANDLE_ID, SplitSide::PullRequest, cx);
        let width = self.pull_request_detail.width;
        layout
            .child(split_gutter(Some(handle)))
            .child(self.history_scopes.pull_request_detail.clone().cached(Self::pane_style(width)))
    }
}
