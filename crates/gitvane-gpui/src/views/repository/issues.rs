use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, Div, KeyDownEvent, MouseButton, MouseDownEvent, WeakEntity, Window,
};
use workspace_runtime::mutations::MutationOperation;

use super::{RepositoryState, RepositoryView};
use crate::atoms::{edited_query, search_field};
use crate::copy;
use crate::element_ids::ISSUES_INPUT_ID;
use crate::jobs::track;
use crate::messages::MessageSeverity;
use crate::model::IssuesAction;
use crate::organisms::{IssuesHandler, issues_panel, issues_toolbar};

impl RepositoryView {
    pub(super) fn issues_action(&mut self, action: IssuesAction, cx: &mut Context<Self>) {
        match action {
            IssuesAction::Open if self.issues.is_open() => self.issues.close(),
            IssuesAction::Open => {
                self.management.close();
                self.settings.close();
                self.issues.open();
                self.load_issues(0, cx);
            }
            IssuesAction::Close => self.issues.close(),
            IssuesAction::Refresh => {
                self.issues.begin_load();
                self.load_issues(0, cx);
            }
            IssuesAction::LoadMore => {
                if let Some(offset) = self.issues.next_offset() {
                    self.load_issues(offset, cx);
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
            IssuesAction::Link(index) => {
                if let Some((connection_id, prefix)) = self.issues.link_target(index) {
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
            }
        }
        cx.notify();
    }

    fn load_issues(&mut self, offset: u32, cx: &mut Context<Self>) {
        let reading = self.runtime.issue_listing(self.path.clone(), offset);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_ISSUES, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(listing) => {
                            if listing.stale {
                                view.messages.update(cx, |messages, cx| {
                                    messages.push_severity(
                                        MessageSeverity::Warning,
                                        copy::ISSUES_STALE,
                                        None,
                                        None,
                                        cx,
                                    )
                                });
                            }
                            if !listing.failures.is_empty() {
                                let detail = format!("{:?}", listing.failures);
                                view.messages.update(cx, |messages, cx| {
                                    messages.push_severity(
                                        MessageSeverity::Warning,
                                        copy::ISSUES_LIST_FAILURE,
                                        Some(detail),
                                        None,
                                        cx,
                                    )
                                });
                            }
                            view.issues.apply(listing, offset > 0);
                        }
                        Err(error) => {
                            view.issues.apply_failed();
                            view.report_operation_error(copy::ISSUES_LOAD_FAILED, &error, cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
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
                            view.issues.begin_load();
                            view.load_issues(0, cx);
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
        let focused = self.issues_focus.is_focused(window);
        let input =
            search_field(ISSUES_INPUT_ID, self.issues.draft(), copy::ISSUES_PLACEHOLDER, focused)
                .track_focus(&self.issues_focus)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        window.focus(&this.issues_focus, cx)
                    }),
                )
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if let Some(draft) = edited_query(this.issues.draft(), &event.keystroke) {
                        this.issues.set_draft(draft);
                        cx.notify();
                    }
                }));
        Some(issues_panel(
            &self.issues.body(),
            self.issues.state(),
            self.issues.sort(),
            input,
            self.issues.next_offset().is_some(),
            &self.issues_handler(cx),
        ))
    }

    fn issues_handler(&self, cx: &mut Context<Self>) -> IssuesHandler {
        let entity = cx.entity();
        Rc::new(move |action: IssuesAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.issues_action(action, cx))
        })
    }
}
