use std::rc::Rc;
use std::time::SystemTime;

use gitvane_core::issue_intake::{IssueCursor, IssueListing};
use gitvane_core::issue_trackers::JiraIssueAction;
use gpui::prelude::*;
use gpui::{
    App, Context, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point,
    Stateful, Window, div,
};
use shared_errors::Error;
use shared_types::provider::ProviderRepository;
use shared_types::{BranchRef, RefKind};
use workspace_runtime::mutations::MutationOperation;

use super::{RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::{edited_query, search_field};
use crate::copy;
use crate::element_ids::{
    ISSUES_INPUT_ID, ISSUES_LIST_ID, ISSUES_PREFIX_INPUT_ID, JIRA_COMMENT_INPUT_ID,
    JIRA_PR_TITLE_INPUT_ID, JIRA_PR_URL_INPUT_ID,
};
use crate::jobs::{is_endpoint_unsupported, is_user_cancelled, retry_superseded};
use crate::model::times::epoch_seconds;
use crate::model::{CardKey, IssuesAction, IssuesBody, IssuesModel, failure_detail, is_browsable};
use crate::organisms::{
    CardHover, IssueCard, IssueContext, IssueDetail, IssuesHandler, IssuesPanel, JiraInputs,
    issues_panel,
};
use crate::runtime::RuntimeFuture;
use crate::shortcuts::{ISSUES_LIST_CONTEXT, IssueOpenInProvider, IssueStartWork};

type JiraWritten = (&'static str, fn(&mut IssuesModel));

struct IssuesInput {
    id: &'static str,
    placeholder: &'static str,
    focus: FocusHandle,
    read: fn(&IssuesModel) -> &str,
    write: fn(&mut IssuesModel, String),
}

fn local_branch_names(branches: &[BranchRef]) -> Vec<String> {
    branches
        .iter()
        .filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
        .map(|branch| branch.name.clone())
        .collect()
}

impl RepositoryView {
    pub(super) fn issues_action(&mut self, action: IssuesAction, cx: &mut Context<Self>) {
        if action.writes() && self.issues.write_busy() {
            return;
        }
        self.sync_issue_branches();
        match action {
            IssuesAction::Refresh => self.refresh_issues(cx),
            IssuesAction::OpenAccounts => cx.emit(RepositoryEvent::OpenAccountSettings),
            IssuesAction::LoadMore => {
                if let Some((generation, cursor)) = self.issues.begin_more() {
                    self.load_issues(generation, cursor, cx);
                }
                if let Some((generation, cursor)) = self.issues.begin_provider_more() {
                    self.load_provider_issues(generation, cursor, cx);
                }
            }
            IssuesAction::CycleState => self.issues.cycle_state(),
            IssuesAction::CycleSort => self.issues.cycle_sort(),
            IssuesAction::CycleSource => {
                self.issues.cycle_source();
                if let Some((generation, cursor)) = self.issues.begin_provider() {
                    self.load_provider_issues(generation, cursor, cx);
                }
            }
            IssuesAction::CycleScope => {
                self.issues.cycle_scope();
                self.refresh_issues(cx);
            }
            IssuesAction::SelectIssue(index) => {
                self.issue_card.dismiss();
                self.issues.select(index);
            }
            IssuesAction::CloseDetail => self.issues.deselect(),
            IssuesAction::LoadTransitions => self.start_jira(
                copy::JOB_LOADING_JIRA_TRANSITIONS,
                copy::JIRA_TRANSITIONS_FAILED,
                None,
                Some(JiraIssueAction::Transitions),
                cx,
            ),
            IssuesAction::ApplyTransition(index) => self.start_jira(
                copy::JOB_APPLYING_JIRA_TRANSITION,
                copy::JIRA_TRANSITION_FAILED,
                Some((copy::JIRA_TRANSITIONED, IssuesModel::clear_transitions)),
                self.issues.transition_id(index).map(JiraIssueAction::Transition),
                cx,
            ),
            IssuesAction::PostComment => self.start_jira(
                copy::JOB_COMMENTING_JIRA_ISSUE,
                copy::JIRA_COMMENT_FAILED,
                Some((copy::JIRA_COMMENTED, IssuesModel::clear_comment)),
                self.issues.comment_body().map(JiraIssueAction::Comment),
                cx,
            ),
            IssuesAction::LinkPullRequest => self.start_jira(
                copy::JOB_LINKING_JIRA_PR,
                copy::JIRA_LINK_FAILED,
                Some((copy::JIRA_PR_LINKED, IssuesModel::clear_pull_request)),
                self.issues
                    .pull_request_link()
                    .map(|(url, title)| JiraIssueAction::RemotePrLink { url, title }),
                cx,
            ),
            IssuesAction::OpenIssue(index) => {
                if let Some((repository, number)) = self.issues.provider_target(index) {
                    let resolving = self.runtime.provider_issue_url(repository, number);
                    self.spawn_issue_write(
                        copy::JOB_OPENING_PROVIDER_ISSUE,
                        copy::ISSUE_OPEN_FAILED,
                        resolving,
                        |view, url, cx| {
                            if is_browsable(&url) {
                                cx.open_url(&url);
                            } else {
                                view.warn(copy::ISSUE_PROVIDER_URL_REFUSED, None, cx);
                            }
                        },
                        cx,
                    );
                } else if let Some(target) = self.issues.target(index) {
                    let opening = self.runtime.open_issue(
                        self.path.clone(),
                        target.connection_id,
                        target.issue_id,
                    );
                    self.spawn_issue_write(
                        copy::JOB_OPENING_ISSUE,
                        copy::ISSUE_OPEN_FAILED,
                        opening,
                        |_, (), _| {},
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
            IssuesAction::PrepareFlow(index) => {
                if let Some(draft) = self.issues.flow_draft(index, self.path.clone()) {
                    cx.emit(RepositoryEvent::PrepareAgentFlow(draft));
                }
            }
            IssuesAction::Link(index) => match self.issues.link_target(index) {
                Some(Ok((connection_id, prefix))) => {
                    let linking =
                        self.runtime.link_issues(self.path.clone(), connection_id, prefix);
                    self.spawn_issue_write(
                        copy::JOB_LINKING_ISSUES,
                        copy::ISSUES_LINK_FAILED,
                        linking,
                        |view, (), cx| {
                            view.announce(copy::ISSUES_LINKED, cx);
                            view.issues.clear_prefix();
                            view.refresh_issues(cx);
                        },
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

    pub(super) fn refresh_issues(&mut self, cx: &mut Context<Self>) {
        self.issue_pill.refresh();
        self.sync_issue_branches();
        let generation = self.issues.begin_refresh();
        self.load_issues(generation, IssueCursor::new(), cx);
        if let Some((generation, cursor)) = self.issues.begin_provider() {
            self.load_provider_issues(generation, cursor, cx);
        }
    }

    fn sync_issue_branches(&mut self) {
        if let RepositoryState::Ready(data) = &self.state {
            self.issues.set_branches(local_branch_names(&data.branches));
        }
    }

    fn load_provider_issues(
        &mut self,
        generation: u64,
        cursor: Option<String>,
        cx: &mut Context<Self>,
    ) {
        match (cursor, self.issues.provider_repository()) {
            (Some(cursor), Some(repository)) => {
                self.read_provider_page(generation, repository, Some(cursor), cx);
            }
            _ => self.resolve_provider(generation, cx),
        }
    }

    fn resolve_provider(&mut self, generation: u64, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let resolving = retry_superseded(move || runtime.linked_provider(path.clone()));
        self.spawn_tracked(copy::PROVIDER_LINK_JOB, resolving, cx, move |view, outcome, cx| {
            match outcome {
                Ok(Some(repository)) if view.issues.provider_current(generation) => {
                    view.read_provider_page(generation, repository, None, cx);
                }
                Ok(Some(_)) => {}
                Ok(None) => {
                    view.issues.apply_provider(generation, None, false);
                }
                Err(error) => {
                    view.provider_read_failed(generation, copy::PROVIDER_LINK_FAILURE, &error, cx);
                }
            }
            cx.notify();
        });
    }

    fn read_provider_page(
        &mut self,
        generation: u64,
        repository: ProviderRepository,
        cursor: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let appended = cursor.is_some();
        let runtime = self.runtime.clone();
        let source = repository.clone();
        let reading =
            retry_superseded(move || runtime.provider_issue_page(source.clone(), cursor.clone()));
        self.spawn_tracked(
            copy::JOB_LOADING_PROVIDER_ISSUES,
            reading,
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok(page) => {
                        if view.issues.apply_provider(
                            generation,
                            Some((repository, page)),
                            appended,
                        ) {
                            view.continue_provider_issues(cx);
                        }
                    }
                    Err(error) => view.provider_read_failed(
                        generation,
                        copy::ISSUES_PROVIDER_LOAD_FAILED,
                        &error,
                        cx,
                    ),
                }
                cx.notify();
            },
        );
    }

    fn provider_read_failed(
        &mut self,
        generation: u64,
        summary: &'static str,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        if is_endpoint_unsupported(error) {
            self.issues.mark_unavailable();
        }
        if self.issues.apply_provider_failed(generation, is_user_cancelled(error)) {
            self.report_read_error(summary, error, cx);
        }
    }

    fn continue_provider_issues(&mut self, cx: &mut Context<Self>) {
        if self.issues.take_cursor_repeated() {
            self.warn(copy::ISSUES_PROVIDER_CURSOR_REPEATED, None, cx);
        } else if let Some((generation, cursor)) = self.issues.begin_provider_continuation() {
            self.load_provider_issues(generation, cursor, cx);
        }
    }

    fn load_issues(&mut self, generation: u64, cursor: IssueCursor, cx: &mut Context<Self>) {
        let appended = !cursor.is_empty();
        let scope = self.issues.scope();
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let reading =
            retry_superseded(move || runtime.issue_listing(path.clone(), scope, cursor.clone()));
        self.spawn_tracked(copy::JOB_LOADING_ISSUES, reading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(listing) => view.apply_issues(generation, listing, appended, cx),
                Err(error) => {
                    if is_endpoint_unsupported(&error) {
                        view.issues.mark_unavailable();
                    }
                    if view.issues.apply_failed(generation, is_user_cancelled(&error)) {
                        view.report_read_error(copy::ISSUES_LOAD_FAILED, &error, cx);
                    }
                }
            }
            cx.notify();
        });
    }

    fn apply_issues(
        &mut self,
        generation: u64,
        listing: IssueListing,
        appended: bool,
        cx: &mut Context<Self>,
    ) {
        let stale = listing.stale;
        let detail = failure_detail(&listing.failures, &listing.connections);
        if !self.issues.apply(generation, listing, appended) {
            return;
        }
        if stale {
            self.warn(copy::ISSUES_STALE, None, cx);
        }
        if detail.is_some() {
            self.warn(copy::ISSUES_LIST_FAILURE, detail, cx);
        }
    }

    fn spawn_issue_write<T: 'static>(
        &mut self,
        job: &'static str,
        failure: &'static str,
        working: RuntimeFuture<T>,
        on_done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.issues.set_write_busy(true);
        self.spawn_tracked(job, working, cx, move |view, outcome, cx| {
            view.issues.set_write_busy(false);
            match outcome {
                Ok(value) => on_done(view, value, cx),
                Err(error) => view.report_operation_error(failure, &error, cx),
            }
            cx.notify();
        });
    }

    fn start_jira(
        &mut self,
        job: &'static str,
        failure: &'static str,
        written: Option<JiraWritten>,
        action: Option<JiraIssueAction>,
        cx: &mut Context<Self>,
    ) {
        let (Some(target), Some(action)) = (self.issues.selected().cloned(), action) else {
            return;
        };
        let running = self.runtime.jira_action(
            self.path.clone(),
            target.connection_id.clone(),
            target.issue_id.clone(),
            action,
        );
        self.spawn_issue_write(
            job,
            failure,
            running,
            move |view, transitions, cx| match written {
                Some((line, clear)) => {
                    view.announce(line, cx);
                    if view.issues.selected() == Some(&target) {
                        clear(&mut view.issues);
                    }
                    view.refresh_issues(cx);
                }
                None => view.issues.set_transitions(&target, transitions),
            },
            cx,
        );
    }

    fn start_issue_work(&mut self, operation: MutationOperation, cx: &mut Context<Self>) {
        let working = self.runtime.mutate_all(self.path.clone(), vec![operation]);
        self.spawn_issue_write(
            copy::JOB_STARTING_ISSUE_WORK,
            copy::ISSUE_BRANCH_FAILED,
            working,
            |view, _, cx| {
                view.announce(copy::ISSUE_BRANCH_CREATED, cx);
                view.reload(cx);
            },
            cx,
        );
    }

    pub(super) fn issues_panel(
        &self,
        branches: &[BranchRef],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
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
        let names = local_branch_names(branches);
        let visible = self.issues.visible();
        let indexed_view =
            |index: usize| Some((index, self.issues.view(index, &names)?, *visible.get(index)?));
        let card_view =
            self.issue_card.open().and_then(|id| self.issues.index_of(id)).and_then(indexed_view);
        let detail_view = self.issues.selected_index().and_then(indexed_view);
        let jira = self.issue_jira_inputs(window, cx);
        let props = IssuesPanel {
            body: &body,
            previews: &visible,
            now: epoch_seconds(SystemTime::now()),
            state: self.issues.state(),
            sort: self.issues.sort(),
            source: self.issues.source_label(),
            scope: self.issues.scope_label(),
            input,
            list: self.issues_list(cx),
            scroll: &self.issues_scroll,
            more: self.issues.has_more(),
            card: card_view.as_ref().map(|(index, view, issue)| IssueCard {
                index: *index,
                view,
                issue,
                anchor: self.issue_card.anchor(),
            }),
            detail: detail_view.as_ref().map(|(index, view, issue)| IssueDetail {
                index: *index,
                view,
                issue,
                transitions: self.issues.transitions(),
                jira,
            }),
        };
        let entity = cx.entity();
        let context_entity = entity.clone();
        let on_hover: CardHover =
            Rc::new(move |key: &str, entered: bool, pointer: Point<Pixels>, cx: &mut App| {
                entity.update(cx, |view, cx| view.hover_issue_card(key, entered, pointer, cx))
            });
        let on_context: IssueContext = Rc::new(move |index, position, cx| {
            context_entity.update(cx, |view, cx| view.open_issue_menu(index, position, cx))
        });
        issues_panel(props, &self.issues_handler(cx), &on_hover, &on_context)
    }

    fn issues_list(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let target = self.issues_list_focus.clone();
        div()
            .id(ISSUES_LIST_ID)
            .track_focus(&self.issues_list_focus)
            .key_context(ISSUES_LIST_CONTEXT)
            .on_action(cx.listener(|this, _: &IssueStartWork, _, cx| {
                this.cursor_issue_action(IssuesAction::StartWork, cx)
            }))
            .on_action(cx.listener(|this, _: &IssueOpenInProvider, _, cx| {
                this.cursor_issue_action(IssuesAction::OpenIssue, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _: &MouseDownEvent, window, cx| window.focus(&target, cx)),
            )
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, _, cx| this.issues_key(event, cx)),
            )
    }

    fn cursor_issue_action(&mut self, action: fn(usize) -> IssuesAction, cx: &mut Context<Self>) {
        if let Some(index) = self.issues.cursor_index() {
            self.issues_action(action(index), cx);
        }
    }

    fn issues_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        match CardKey::of(&event.keystroke) {
            Some(CardKey::Move(movement)) => {
                self.issue_card.dismiss();
                self.issues.move_cursor(movement);
                if let Some(index) = self.issues.cursor_index() {
                    self.issues_scroll.scroll_to_item(index);
                }
                cx.notify();
            }
            Some(CardKey::Select) => {
                if let Some(index) = self.issues.cursor_index() {
                    self.issues_action(IssuesAction::SelectIssue(index), cx);
                }
            }
            Some(CardKey::Dismiss) => {
                self.issue_card.dismiss();
                self.issues_action(IssuesAction::CloseDetail, cx);
            }
            Some(CardKey::Open) | None => {}
        }
    }

    fn issue_jira_inputs(&self, window: &Window, cx: &mut Context<Self>) -> JiraInputs {
        JiraInputs {
            comment: self.issues_input(
                window,
                cx,
                IssuesInput {
                    id: JIRA_COMMENT_INPUT_ID,
                    placeholder: copy::JIRA_COMMENT_PLACEHOLDER,
                    focus: self.issue_comment_focus.clone(),
                    read: IssuesModel::comment,
                    write: IssuesModel::set_comment,
                },
            ),
            pull_request_url: self.issues_input(
                window,
                cx,
                IssuesInput {
                    id: JIRA_PR_URL_INPUT_ID,
                    placeholder: copy::JIRA_PR_URL_PLACEHOLDER,
                    focus: self.issue_pull_request_url_focus.clone(),
                    read: IssuesModel::pull_request_url,
                    write: IssuesModel::set_pull_request_url,
                },
            ),
            busy: self.issues.write_busy(),
            can_comment: self.issues.comment_body().is_some(),
            can_link: self.issues.pull_request_link().is_some(),
            pull_request_title: self.issues_input(
                window,
                cx,
                IssuesInput {
                    id: JIRA_PR_TITLE_INPUT_ID,
                    placeholder: copy::JIRA_PR_TITLE_PLACEHOLDER,
                    focus: self.issue_pull_request_title_focus.clone(),
                    read: IssuesModel::pull_request_title,
                    write: IssuesModel::set_pull_request_title,
                },
            ),
        }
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
                if let Some(value) = edited_query(read(&this.issues), &event.keystroke, cx) {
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
