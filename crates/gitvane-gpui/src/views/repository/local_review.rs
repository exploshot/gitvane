use std::rc::Rc;

use gpui::{
    App, AsyncApp, Context, Div, KeyDownEvent, ParentElement, Pixels, Point, SharedString, Styled,
    WeakEntity, Window, div,
};
use shared_errors::{Error, Result};
use shared_types::{BranchRef, LocalPullRequestId};

use super::{DiffSlot, RepositoryState, RepositoryView};
use crate::atoms::{FieldKey, field_key, split_gutter};
use crate::copy;
use crate::element_ids::{
    REPO_PR_DETAIL_SPLIT_HANDLE_ID, REPO_PR_ROW_PREFIX, REVIEW_SIDE_HANDLE_ID,
    REVIEW_TREE_HANDLE_ID,
};
use crate::jobs::{JobCanceller, is_cancelled, track_cancellable};
use crate::messages::MessageSeverity;
use crate::model::{
    DiffStatus, FooterBranch, HeadChip, LocalReviewAction, LocalReviewField, MergeChoice,
    RepositoryPullRequestsBody, SplitSide,
};
use crate::molecules::RowContext;
use crate::organisms::{
    LocalReviewHandler, LocalReviewWorkspace, ReviewGutters, local_review_workspace,
};
use crate::runtime::RuntimeFuture;

impl RepositoryView {
    pub fn footer_label(&self) -> SharedString {
        match self.remote_host.as_deref() {
            Some(location) => {
                SharedString::from(copy::footer_remote_repository(&self.repository_label, location))
            }
            None => SharedString::from(self.path.to_string_lossy().into_owned()),
        }
    }

    pub fn footer_branch(&self) -> Option<FooterBranch> {
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let changes = self.working.change_count()?;
        Some(FooterBranch::from_head(HeadChip::of(data, Some(changes)), changes))
    }

    pub fn review_label(&self) -> Option<SharedString> {
        self.local_review.record().map(|record| SharedString::from(record.title.clone()))
    }

    pub(super) fn open_local_review(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(id) = key.strip_prefix(REPO_PR_ROW_PREFIX).map(str::to_owned) else {
            let error = Error::Validation { reason: copy::LOCAL_REVIEW_MISSING.to_owned() };
            self.report_operation_error(copy::LOCAL_REVIEW_LOAD_FAILED, &error, cx);
            return;
        };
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
        let loading = self.runtime.local_review_diff(self.path.clone(), record);
        self.load_diff_with(&subject, loading, DiffSlot::Review, cx);
    }

    fn select_local_review_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(title) = self.review_diff.file_titles().nth(index).cloned() else {
            let error = Error::Validation { reason: copy::LOCAL_REVIEW_FILE_MISSING.to_owned() };
            self.report_operation_error(copy::LOCAL_REVIEW_LOAD_FAILED, &error, cx);
            return;
        };
        self.local_review.select_file(Some(index));
        self.open_diff(cx);
        self.scroll_to_file(&title, cx);
        self.select_dependency_file();
    }

    fn reload_local_review(&mut self, cx: &mut Context<Self>) {
        let Some((generation, id)) = self.local_review.begin_reload() else {
            return;
        };
        let loading =
            self.runtime.open_local_review(self.path.clone(), LocalPullRequestId::new(id));
        self.spawn_tracked(
            copy::JOB_LOADING_LOCAL_REVIEW,
            loading,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok(snapshot) => {
                        if view.local_review.apply(generation, snapshot) {
                            view.load_local_review_diff(cx);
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
            LocalReviewAction::Focus(field) => {
                self.repository_pull_requests.local_form_mut().focus(None);
                self.local_review.focus(Some(field));
            }
            LocalReviewAction::AdvanceHead => self.advance_local_review(cx),
            LocalReviewAction::RunChecks => self.run_local_checks(cx),
            LocalReviewAction::Ask(choice) => self.local_review.ask(choice),
            LocalReviewAction::CancelMerge => self.local_review.cancel_ask(),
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
        }
        cx.notify();
    }

    fn mutate_local_review<T: 'static>(
        &mut self,
        draft: Result<T>,
        job: &'static str,
        failure: &'static str,
        start: impl FnOnce(&Self, T) -> RuntimeFuture<Option<String>>,
        cx: &mut Context<Self>,
    ) -> bool {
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
                        view.messages.update(cx, |messages, cx| {
                            messages.push_severity(
                                MessageSeverity::Warning,
                                copy::LOCAL_REVIEW_PROJECTION_FAILED,
                                Some(detail),
                                None,
                                cx,
                            )
                        });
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

    pub(super) fn local_review_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(field) = self.local_review.focused() else {
            return false;
        };
        match field_key(self.local_review.text(field), &event.keystroke, false, cx) {
            FieldKey::Submit if field == LocalReviewField::Reply => {
                self.reply_local_review_thread(cx)
            }
            FieldKey::Submit | FieldKey::Idle => {}
            FieldKey::Next => self.local_review.focus_next(),
            FieldKey::Leave => self.local_review.focus(None),
            FieldKey::Edit(edited) => self.local_review.set_text(field, edited),
        }
        cx.notify();
        true
    }

    fn local_review_workspace(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let files = (self.review_diff.status() == DiffStatus::Ready)
            .then(|| self.review_diff.file_titles().cloned().collect());
        let view = self.local_review.view(files);
        let entity = cx.entity();
        let on_file_context: RowContext =
            Rc::new(move |index: usize, position: Point<Pixels>, cx: &mut App| {
                entity.update(cx, |view, cx| view.open_review_file_menu(index, position, cx))
            });
        let shown =
            view.is_some() && !self.diff_pane.is_closed() && self.review_diff.subject().is_some();
        let diff = shown.then(|| self.diff_surface(window, cx));
        let gutters = ReviewGutters {
            tree: self.split_handle(REVIEW_TREE_HANDLE_ID, SplitSide::ReviewTree, cx),
            side: self.split_handle(REVIEW_SIDE_HANDLE_ID, SplitSide::ReviewSide, cx),
        };
        local_review_workspace(
            LocalReviewWorkspace {
                view: view.as_ref(),
                availability: self.local_review.availability(),
                tree_width: self.review_tree.width(),
                side_width: self.review_side.width(),
                diff,
                diff_focused: self.diff_pane.is_expanded(),
            },
            gutters,
            &self.local_review_handler(cx),
            &on_file_context,
        )
    }

    fn local_review_handler(&self, cx: &mut Context<Self>) -> LocalReviewHandler {
        let entity = cx.entity();
        Rc::new(move |action: LocalReviewAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.local_review_action(action, cx))
        })
    }

    pub(super) fn pull_requests_surface(
        &self,
        branches: &[BranchRef],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.local_review.is_open() {
            return self.local_review_workspace(window, cx);
        }
        let panel = Self::subview_body(self.subview, self.pull_requests_panel(branches, cx));
        let list = div().flex().flex_col().flex_1().min_w_0().min_h_0().child(panel);
        let layout = div().flex().flex_1().min_h_0().child(list);
        if !matches!(self.pull_requests_body(), Some(RepositoryPullRequestsBody::Linked(_))) {
            return layout;
        }
        let handle = self.split_handle(REPO_PR_DETAIL_SPLIT_HANDLE_ID, SplitSide::PullRequest, cx);
        layout.child(split_gutter(Some(handle))).child(self.pull_request_detail_surface(cx))
    }
}
