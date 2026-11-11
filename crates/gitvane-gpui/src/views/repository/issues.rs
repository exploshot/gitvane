use std::rc::Rc;

use gitvane_core::issue_intake::{IssueCursor, IssueListing};
use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, Stateful,
    WeakEntity, Window,
};
use workspace_runtime::mutations::MutationOperation;

use super::{RepositoryState, RepositoryView};
use crate::atoms::{edited_query, search_field};
use crate::copy;
use crate::element_ids::{ISSUES_INPUT_ID, ISSUES_PREFIX_INPUT_ID};
use crate::jobs::track;
use crate::messages::MessageSeverity;
use crate::model::{IssuesAction, IssuesBody, IssuesModel, failure_detail};
use crate::organisms::{IssuesHandler, issues_panel, issues_toolbar};

struct IssuesInput {
    id: &'static str,
    placeholder: &'static str,
    focus: FocusHandle,
    read: fn(&IssuesModel) -> &str,
    write: fn(&mut IssuesModel, String),
}

impl RepositoryView {
    pub(super) fn issues_action(&mut self, action: IssuesAction, cx: &mut Context<Self>) {
        match action {
            IssuesAction::Open if self.issues.is_open() => self.issues.close(),
            IssuesAction::Open => {
                self.close_panels();
                self.issues.open();
                self.refresh_issues(cx);
            }
            IssuesAction::Close => self.issues.close(),
            IssuesAction::Refresh => self.refresh_issues(cx),
            IssuesAction::LoadMore => {
                if let Some((generation, cursor)) = self.issues.begin_more() {
                    self.load_issues(generation, cursor, cx);
                }
            }
            IssuesAction::CycleState => self.issues.cycle_state(),
            IssuesAction::CycleSort => self.issues.cycle_sort(),
            IssuesAction::OpenIssue(index) => {
                if let Some(target) = self.issues.target(index) {
                    let opening = self.runtime.open_issue(
                        self.path.clone(),
                        target.connection_id,
                        target.issue_id,
                    );
                    self.spawn_issue_write(
                        copy::JOB_OPENING_ISSUE,
                        copy::ISSUE_OPEN_FAILED,
                        None,
                        opening,
                        cx,
                    );
                }
            }
            IssuesAction::StartWork(index) => match self.issues.start_work(index) {
                Some(Ok(operation)) => self.start_issue_work(operation, cx),
                Some(Err(error)) => {
                    self.report_operation_error(copy::ISSUE_BRANCH_FAILED, &error, cx)
                }
                None => {}
            },
            IssuesAction::Link(index) => match self.issues.link_target(index) {
                Some(Ok((connection_id, prefix))) => {
                    let linking =
                        self.runtime.link_issues(self.path.clone(), connection_id, prefix);
                    self.spawn_issue_write(
                        copy::JOB_LINKING_ISSUES,
                        copy::ISSUES_LINK_FAILED,
                        Some(copy::ISSUES_LINKED),
                        linking,
                        cx,
                    );
                }
                Some(Err(error)) => {
                    self.report_operation_error(copy::ISSUES_LINK_FAILED, &error, cx)
                }
                None => {}
            },
        }
        cx.notify();
    }

    fn refresh_issues(&mut self, cx: &mut Context<Self>) {
        let generation = self.issues.begin_refresh();
        self.load_issues(generation, IssueCursor::new(), cx);
    }

    fn load_issues(&mut self, generation: u64, cursor: IssueCursor, cx: &mut Context<Self>) {
        let appended = !cursor.is_empty();
        let reading = self.runtime.issue_listing(self.path.clone(), cursor);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_ISSUES, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(listing) => view.apply_issues(generation, listing, appended, cx),
                        Err(error) => {
                            if view.issues.apply_failed(generation) {
                                view.report_operation_error(copy::ISSUES_LOAD_FAILED, &error, cx);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn apply_issues(
        &mut self,
        generation: u64,
        listing: IssueListing,
        appended: bool,
        cx: &mut Context<Self>,
    ) {
        let stale = listing.stale;
        let detail = failure_detail(&listing.failures);
        if !self.issues.apply(generation, listing, appended) {
            return;
        }
        if stale {
            self.warn_issues(copy::ISSUES_STALE, None, cx);
        }
        if detail.is_some() {
            self.warn_issues(copy::ISSUES_LIST_FAILURE, detail, cx);
        }
    }

    fn warn_issues(&self, line: &'static str, detail: Option<String>, cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            messages.push_severity(MessageSeverity::Warning, line, detail, None, cx)
        });
    }

    fn spawn_issue_write(
        &mut self,
        job: &'static str,
        failure: &'static str,
        done: Option<&'static str>,
        working: crate::runtime::RuntimeFuture<()>,
        cx: &mut Context<Self>,
    ) {
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, job, working, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| match outcome {
                    Ok(()) => {
                        if let Some(line) = done {
                            view.announce(line, cx);
                            view.issues.clear_prefix();
                            view.refresh_issues(cx);
                        }
                    }
                    Err(error) => view.report_operation_error(failure, &error, cx),
                });
            }
        })
        .detach();
    }

    fn start_issue_work(&mut self, operation: MutationOperation, cx: &mut Context<Self>) {
        let working = self.runtime.mutate_all(self.path.clone(), vec![operation]);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_STARTING_ISSUE_WORK, working, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| match outcome {
                    Ok(_) => {
                        view.announce(copy::ISSUE_BRANCH_CREATED, cx);
                        view.reload(cx);
                    }
                    Err(error) => {
                        view.report_operation_error(copy::ISSUE_BRANCH_FAILED, &error, cx)
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn issues_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let enabled = matches!(self.state, RepositoryState::Ready(_));
        issues_toolbar(self.issues.is_open(), enabled, &self.issues_handler(cx))
    }

    pub(super) fn issues_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.issues.is_open() || !matches!(self.state, RepositoryState::Ready(_)) {
            return None;
        }
        let body = self.issues.body();
        let input = if matches!(body, IssuesBody::Unlinked(_)) {
            self.issues_input(
                window,
                cx,
                IssuesInput {
                    id: ISSUES_PREFIX_INPUT_ID,
                    placeholder: copy::ISSUES_PREFIX_PLACEHOLDER,
                    focus: self.issues_prefix_focus.clone(),
                    read: IssuesModel::prefix,
                    write: IssuesModel::set_prefix,
                },
            )
        } else {
            self.issues_input(
                window,
                cx,
                IssuesInput {
                    id: ISSUES_INPUT_ID,
                    placeholder: copy::ISSUES_PLACEHOLDER,
                    focus: self.issues_focus.clone(),
                    read: IssuesModel::draft,
                    write: IssuesModel::set_draft,
                },
            )
        };
        Some(issues_panel(
            &body,
            self.issues.state(),
            self.issues.sort(),
            input,
            self.issues.has_more(),
            &self.issues_handler(cx),
        ))
    }

    fn issues_input(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
        input: IssuesInput,
    ) -> Stateful<Div> {
        let IssuesInput { id, placeholder, focus, read, write } = input;
        let focused = focus.is_focused(window);
        let target = focus.clone();
        search_field(id, read(&self.issues), placeholder, focused)
            .track_focus(&focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _: &MouseDownEvent, window, cx| window.focus(&target, cx)),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if let Some(value) = edited_query(read(&this.issues), &event.keystroke) {
                    write(&mut this.issues, value);
                    cx.notify();
                }
            }))
    }

    fn issues_handler(&self, cx: &mut Context<Self>) -> IssuesHandler {
        let entity = cx.entity();
        Rc::new(move |action: IssuesAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.issues_action(action, cx))
        })
    }
}
