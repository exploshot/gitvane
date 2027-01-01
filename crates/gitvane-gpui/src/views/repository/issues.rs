use crate::messages::{MessageSeverity, ToastAction, push_severity};
use crate::views::bind;
use std::rc::Rc;
use std::time::SystemTime;
use texts::Caption;

use gitvane_core::issue_intake::{IssueCursor, IssueListing};
use gitvane_core::issue_trackers::JiraIssueAction;
use gitvane_core::stored_reads::sign_in_needed;
use gpui::prelude::*;
use gpui::{
    AnyElement, AsyncApp, ClickEvent, Context, Div, KeyDownEvent, MouseButton, MouseDownEvent,
    Pixels, Point, Stateful, WeakEntity, Window, div,
};
use shared_errors::Error;
use shared_types::provider::{
    ProviderIssue, ProviderIssueCommentOutcome, ProviderIssueCommentRequest,
    ProviderReferenceOutcome, ProviderRepository,
};
use shared_types::{BranchRef, RefKind, TrackerIssueOutcome, TrackerIssuePreview};
use tokio::sync::mpsc;
use workspace_runtime::mutations::MutationOperation;

use super::issue_pill::refusal_line;
use super::{
    RepositoryEvent, RepositoryState, RepositorySubview, RepositoryView, confirmation_overlay,
};
use crate::atoms::{
    ClickHandler, TextInput, reveal_row, scrolled_rows, scrolled_top, text_input, viewport_rows,
};
use crate::copy;
use crate::element_ids::{
    ISSUE_COMMENT_INPUT_ID, ISSUES_INPUT_ID, ISSUES_LIST_ID, JIRA_PR_TITLE_INPUT_ID,
    JIRA_PR_URL_INPUT_ID, KEY_J, KEY_K, KEY_SPACE,
};
use crate::jobs::{is_endpoint_unsupported, is_user_cancelled, retry_superseded};
use crate::model::times::epoch_seconds;
use crate::model::{
    CardKey, CardMove, IssueTarget, IssuesAction, IssuesBody, IssuesModel, ManagementConfirmation,
    ProviderReference, failure_detail, full_description, near_end, run_started_label,
};
use crate::molecules::agent_run_row;
use crate::organisms::{
    CardHover, IssueCard, IssueContext, IssueDetail, IssuesPanel, JiraInputs, issue_branch_panel,
    issue_comment_box, issue_sources, issues_panel,
};
use crate::runtime::RuntimeFuture;
use crate::shortcuts::{
    ISSUES_LIST_CONTEXT, IssueGiveToAgent, IssueOpenInProvider, IssueStartWork,
};
use crate::theme::{self, local_branch_ref};
use crate::views::{load_when_settled, open_external};

const UNDATED_ISSUE_STAMP: i64 = i64::MIN;

enum ReferenceOrigin {
    Open,
    Linked(IssueTarget, Point<Pixels>),
    Back(Point<Pixels>),
}

type JiraWritten = (&'static str, Box<dyn FnOnce(&mut IssuesModel, &IssueTarget)>);

pub(super) fn shift_issue_scroll(handle: &gpui::ScrollHandle, before: usize, after: usize) {
    if before != after {
        let offset = handle.offset();
        let y =
            f32::from(offset.y) + (before as f32 - after as f32) * theme::sized(theme::ROW_H_PX);
        handle.set_offset(gpui::point(offset.x, gpui::px(y.min(0.0))));
    }
}

fn referenced_issue(reference: ProviderReference) -> Option<ProviderIssue> {
    match reference {
        ProviderReference::Preview(outcome) => match *outcome {
            ProviderReferenceOutcome::Issue { issue } => Some(*issue),
            ProviderReferenceOutcome::PullRequest { .. } => None,
        },
        ProviderReference::Link(_) => None,
    }
}

fn local_branch_names(branches: &[BranchRef]) -> Vec<String> {
    branches
        .iter()
        .filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
        .map(|branch| branch.name.clone())
        .collect()
}

impl RepositoryView {
    pub fn issues_action(&mut self, action: IssuesAction, cx: &mut Context<Self>) {
        if action.writes() && self.issues.write_busy {
            let closing_menu = matches!(action, IssuesAction::OpenStatusMenu(index)
                if self.issues.status_menu_open() && self.issues.selected_index() == Some(index));
            if closing_menu {
                self.issues.set_status_menu(false);
            } else {
                self.warn(copy::ISSUE_ACTION_BUSY, None, cx);
            }
            return;
        }
        self.sync_issue_branches();
        match action {
            IssuesAction::Refresh => self.refresh_issues(cx),
            IssuesAction::OpenAccounts => self.connect_from_issues(cx),
            IssuesAction::ConnectTracker => self.open_tracker_connect(cx),
            IssuesAction::SetState(state) => {
                self.issues.set_state(state);
                if let Some((generation, cursor)) = self.issues.begin_provider() {
                    self.load_provider_issues(generation, cursor, cx);
                }
            }
            IssuesAction::SetSort(sort) => self.issues.set_sort(sort),
            IssuesAction::SavedQueries => self.open_jira(cx),
            IssuesAction::ToggleReviewed => {
                let hide = !self.issues.hide_reviewed();
                self.issues.set_hide_reviewed(hide)
            }
            IssuesAction::Review(done) => self.review_issue(done, cx),
            IssuesAction::SetSource(source) if self.triage.open => {
                self.triage.close();
                self.issues.set_source(source);
                self.refresh_issues(cx);
            }
            IssuesAction::SetSource(source) if source != self.issues.source() => {
                self.issues.set_source(source);
                if let Some((generation, cursor)) = self.issues.begin_provider() {
                    self.load_provider_issues(generation, cursor, cx);
                }
            }
            IssuesAction::SetScope(filter) if filter != self.issues.filter() => {
                self.issues.set_scope(filter);
                self.refresh_issues(cx);
            }
            IssuesAction::SetSource(_) | IssuesAction::SetScope(_) => {}
            IssuesAction::OpenIssue(index) | IssuesAction::SelectIssue(index) => {
                self.select_issue_core(
                    index,
                    false,
                    matches!(action, IssuesAction::OpenIssue(_)),
                    cx,
                );
            }
            IssuesAction::NavigateLinked(index) => self.select_issue_core(index, true, true, cx),
            IssuesAction::GoBack => self.go_back_in_detail(cx),
            IssuesAction::OpenParent => self.open_parent_issue(cx),
            IssuesAction::CloseDetail => {
                self.issues.clear_request();
                if self.issues.deselect() {
                    self.refresh_issues(cx);
                }
            }
            IssuesAction::ToggleCommentOrder if self.triage.open => {
                self.triage.inbox.toggle_comment_order()
            }
            IssuesAction::ToggleCommentOrder => self.issues.toggle_comment_order(),
            IssuesAction::ToggleComment(index) if self.triage.open => {
                self.triage.inbox.toggle_comment(index)
            }
            IssuesAction::ToggleComment(index) => self.issues.toggle_comment(index),
            IssuesAction::ToggleSubtasksAll if self.triage.open => {
                self.triage.inbox.toggle_subtasks_all()
            }
            IssuesAction::ToggleSubtasksAll => self.issues.toggle_subtasks_all(),
            IssuesAction::ToggleLinkedResolved(group) if self.triage.open => {
                self.triage.inbox.toggle_linked_resolved(group)
            }
            IssuesAction::ToggleLinkedResolved(group) => self.issues.toggle_linked_resolved(group),
            IssuesAction::LoadTransitions => self.load_transitions(cx),
            IssuesAction::ChooseTransition(index) => self.issues.choose_transition(index),
            IssuesAction::ApplyTransition => self.apply_transition(cx),
            IssuesAction::OpenStatusMenu(index) => {
                if self.issues.status_menu_open() && self.issues.selected_index() == Some(index) {
                    self.issues.set_status_menu(false);
                } else {
                    self.issues_action(IssuesAction::SelectIssue(index), cx);
                    self.issues.set_status_menu(true);
                    self.issues_action(IssuesAction::LoadTransitions, cx);
                }
            }
            IssuesAction::PickStatus(index) => {
                self.issues.set_status_menu(false);
                if index < self.issues.transitions().len() {
                    self.issues.choose_transition(index);
                    self.issues_action(IssuesAction::ApplyTransition, cx);
                } else {
                    self.warn(copy::ISSUE_STATUS_STALE, None, cx);
                }
            }
            IssuesAction::CloseStatusMenu => self.issues.set_status_menu(false),
            IssuesAction::ToggleTags(index) => self.issues.toggle_tags(index),
            IssuesAction::CloseTags => {
                self.issues.close_tags();
            }
            IssuesAction::PostComment => self.post_issue_comment(cx),
            IssuesAction::LinkPullRequest => self.start_jira(
                copy::JOB_LINKING_JIRA_PR.as_str(),
                copy::JIRA_LINK_FAILED,
                Some((copy::JIRA_PR_LINKED.as_str(), Box::new(IssuesModel::settle_pull_request))),
                self.issues
                    .pull_request_link()
                    .map(|(url, title)| JiraIssueAction::RemotePrLink { url, title }),
                cx,
            ),
            IssuesAction::OpenInBrowser(index) => {
                if let Some((repository, number)) = self.issues.provider_target(index) {
                    let resolving = self.runtime.provider_issue_url(repository, number);
                    self.spawn_issue_write(
                        copy::JOB_OPENING_PROVIDER_ISSUE.as_str(),
                        copy::ISSUE_OPEN_FAILED,
                        resolving,
                        |view, url, cx| {
                            open_external(
                                Ok(Some(url)),
                                copy::ISSUE_OPEN_FAILED.as_str(),
                                &view.messages,
                                None,
                                cx,
                            )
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
                        copy::JOB_OPENING_ISSUE.as_str(),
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
            IssuesAction::GiveToAgent(index) => {
                let issue = self.issues.visible().get(index).map(|issue| (*issue).clone());
                if let Some(issue) = issue {
                    self.give_to_agent(&issue, cx);
                }
            }
            IssuesAction::ChooseProjects(index) => {
                if let Some(connection_id) = self.issues.connection_id(index).map(str::to_owned) {
                    self.choose_projects(connection_id, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn load_more_issues_when_scrolled(&mut self, cx: &mut Context<Self>) {
        if self.triage.open {
            return;
        }
        let total = self.issues.visible_count();
        let window = scrolled_rows(&self.issues_scroll, total, theme::sized(theme::ROW_H_PX));
        let viewport = viewport_rows(&self.issues_scroll, theme::sized(theme::ROW_H_PX));
        if !near_end(total, window.end, viewport) || !self.issues.can_load_more() {
            return;
        }
        self.load_next_issue_pages(cx);
    }

    fn load_next_issue_pages(&mut self, cx: &mut Context<Self>) {
        let tracker = self.issues.begin_more();
        let provider = self.issues.next_provider_page();
        if let Some((generation, cursor)) = tracker {
            self.load_issues(generation, cursor, cx);
        }
        if let Some((generation, cursor)) = provider {
            self.load_provider_issues(generation, cursor, cx);
        }
    }

    pub(super) fn observe_issue_activation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.issues_activation.is_some() {
            return;
        }
        self.issues_activation = Some(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active()
                && this.subview == RepositorySubview::Issues
                && !this.triage.open
            {
                this.refresh_issues(cx);
                cx.notify();
            }
        }));
    }

    pub(super) fn refresh_issues(&mut self, cx: &mut Context<Self>) {
        self.issue_pill.refresh();
        self.sync_issue_branches();
        let marks = self.issues.begin_marks();
        self.spawn_tracked(
            None,
            self.runtime.issue_marks(self.path.clone()),
            cx,
            move |view, outcome, cx| {
                match outcome {
                    Ok(values) => view.issues.apply_marks(marks, values),
                    Err(error) => {
                        view.report_read_error(copy::ISSUES_CACHE_READ_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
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
            _ => {
                let read = self.runtime.cached_provider_issue_page(
                    self.path.clone(),
                    None,
                    self.issues.provider_state(),
                );
                self.spawn_tracked(None, read, cx, move |view, outcome, cx| {
                    if !view.issues.provider_current(generation) {
                        return;
                    }
                    match outcome {
                        Ok(Some((repository, page, kind, fetched))) => {
                            view.issues.seed_provider(generation, repository, page, kind);
                            view.issues.seed_provider_age(fetched);
                        }
                        Ok(None) => {}
                        Err(error) => {
                            view.report_read_error(copy::ISSUES_CACHE_READ_FAILED, &error, cx)
                        }
                    }
                    view.resolve_provider(generation, cx);
                    cx.notify();
                });
            }
        }
    }

    fn resolve_provider(&mut self, generation: u64, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let resolving = retry_superseded(move || runtime.linked_provider(path.clone()));
        self.spawn_loading(copy::PROVIDER_LINK_JOB, resolving, cx, move |view, outcome, cx| {
            match outcome {
                Ok(Some((repository, kind))) if view.issues.provider_current(generation) => {
                    view.issues.set_provider_origin(kind);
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
        let state = self.issues.provider_state();
        let faults = self.cache_faults(cx);
        let reading = retry_superseded(move || {
            runtime.provider_issue_page(source.clone(), cursor.clone(), state, faults.clone())
        });
        self.spawn_loading(
            copy::JOB_LOADING_PROVIDER_ISSUES,
            reading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(page) => {
                    let anchor = view.issue_anchor();
                    if view.issues.apply_provider(generation, Some((repository, page)), appended) {
                        view.warn(copy::ISSUES_PROVIDER_CURSOR_REPEATED, None, cx);
                    }
                    view.restore_issue_anchor(anchor);
                    if let Some(index) = view.issues.outdated_provider_detail() {
                        view.load_provider_issue_detail(index, cx);
                    }
                }
                Err(error) => view.provider_read_failed(
                    generation,
                    copy::ISSUES_PROVIDER_LOAD_FAILED,
                    &error,
                    cx,
                ),
            },
        );
    }

    fn provider_read_failed(
        &mut self,
        generation: u64,
        summary: impl Into<Caption>,
        error: &Error,
        cx: &mut Context<Self>,
    ) {
        let summary: Caption = summary.into();
        if is_endpoint_unsupported(error) {
            self.issues.mark_unavailable();
        }
        if sign_in_needed(error) {
            self.issues.require_sign_in(generation);
        }
        if self.issues.apply_provider_failed(generation, is_user_cancelled(error)) {
            self.report_read_error(summary, error, cx);
        }
    }

    fn load_issues(&mut self, generation: u64, cursor: IssueCursor, cx: &mut Context<Self>) {
        if !cursor.is_empty() {
            self.fetch_issue_page(generation, cursor, cx);
            return;
        }
        let read = self.runtime.cached_issue_listing(
            self.path.clone(),
            self.issues.scope(),
            cursor.clone(),
        );
        self.spawn_tracked(None, read, cx, move |view, outcome, cx| {
            if !view.issues.tracker_current(generation) {
                return;
            }
            match outcome {
                Ok(Some(listing)) => {
                    view.issues.seed_tracker(generation, listing);
                }
                Ok(None) => {}
                Err(error) => view.report_read_error(copy::ISSUES_CACHE_READ_FAILED, &error, cx),
            }
            view.fetch_issue_page(generation, cursor, cx);
            cx.notify();
        });
    }

    fn fetch_issue_page(&mut self, generation: u64, cursor: IssueCursor, cx: &mut Context<Self>) {
        let appended = !cursor.is_empty();
        let scope = self.issues.scope();
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let depth = if appended { IssueCursor::new() } else { self.issues.refresh_depth() };
        let reading = retry_superseded(move || {
            runtime.issue_window(path.clone(), scope, cursor.clone(), depth.clone())
        });
        self.spawn_loading(copy::JOB_LOADING_ISSUES, reading, cx, move |view, outcome, cx| {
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
        });
    }

    fn issue_anchor(&self) -> Option<(usize, IssueTarget)> {
        let top = scrolled_top(&self.issues_scroll, theme::sized(theme::ROW_H_PX));
        if top == 0 || self.triage.open {
            return None;
        }
        Some((top, self.issues.target(top)?))
    }

    fn restore_issue_anchor(&self, anchor: Option<(usize, IssueTarget)>) {
        if let Some((before, target)) = anchor
            && let Some(after) = self.issues.position_of(&target)
        {
            shift_issue_scroll(&self.issues_scroll, before, after);
        }
    }

    fn apply_issues(
        &mut self,
        generation: u64,
        mut listing: IssueListing,
        appended: bool,
        cx: &mut Context<Self>,
    ) {
        let stale = listing.stale;
        let failures = std::mem::take(&mut listing.failures);
        let connections = listing.connections.clone();
        let anchor = self.issue_anchor();
        if !self.issues.apply(generation, listing, appended) {
            return;
        }
        self.restore_issue_anchor(anchor);
        let (report_stale, fresh) = self.issues.unreported(stale, failures);
        if report_stale {
            self.warn(copy::ISSUES_STALE, None, cx);
        }
        if let Some(detail) = failure_detail(&fresh, &connections) {
            self.warn(copy::ISSUES_LIST_FAILURE, Some(detail), cx);
        }
    }

    pub(super) fn open_issue_in_list(
        &mut self,
        key: &str,
        connection: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let on_page = self.issues.selected().is_some() && self.issues.detail_expanded();
        if self.subview == RepositorySubview::Issues && (self.triage.open || on_page) {
            return self.open_linked_issue(key, connection, cx);
        }
        let from_saved_query =
            self.issues.selected().is_none() && self.issues.saved_query_suspended();
        self.issues.deselect();
        if from_saved_query {
            self.issues.suspend_saved_query();
        }
        self.issues.request(key);
        match self.issues.reference_index(key, connection) {
            Some(index) => {
                self.dismiss_issue_cards();
                self.show_subview(RepositorySubview::Issues, cx);
                if self.triage.open {
                    self.triage.close();
                }
                self.issues_action(IssuesAction::OpenIssue(index), cx)
            }
            None => self.read_issue_reference(
                key.to_owned(),
                connection.map(str::to_owned),
                ReferenceOrigin::Open,
                cx,
            ),
        }
    }

    fn select_issue_core(
        &mut self,
        index: usize,
        keep_trail: bool,
        force_expand: bool,
        cx: &mut Context<Self>,
    ) {
        self.issue_selection_settle = None;
        self.issue_card.dismiss();
        self.issues.clear_request();
        if let Some(target) = self.issues.target(index)
            && self
                .issues
                .tracker_connection(&target.connection_id)
                .is_some_and(|connection| connection.source == shared_types::TrackerSource::Jira)
        {
            self.load_issue_links(target.connection_id, false, cx);
        }
        let selected =
            if keep_trail { self.issues.navigate_to(index) } else { self.issues.select(index) };
        if let Some((generation, target)) = selected {
            self.load_issue_description(generation, target, cx);
        }
        if force_expand && let Some((generation, target)) = self.issues.expand_detail() {
            self.load_issue_description(generation, target, cx);
        }
        self.load_provider_issue_detail(index, cx);
    }

    pub(super) fn open_linked_issue(
        &mut self,
        key: &str,
        connection: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let origin = self.issues.selected().cloned();
        let offset = self.issue_detail_scroll.offset();
        self.dismiss_issue_cards();
        if self.triage.open {
            self.triage.open = false;
            self.issues.suspend_saved_query();
        }
        self.issues.request(key);
        match self.issues.reference_index(key, connection) {
            Some(index) => {
                if let Some(origin) = origin {
                    self.issues.push_trail_entry(origin, offset);
                }
                self.issues_action(IssuesAction::NavigateLinked(index), cx);
            }
            None => {
                let reference_origin = match origin {
                    Some(origin) => ReferenceOrigin::Linked(origin, offset),
                    None => ReferenceOrigin::Open,
                };
                self.read_issue_reference(
                    key.to_owned(),
                    connection.map(str::to_owned),
                    reference_origin,
                    cx,
                );
            }
        }
    }

    pub(super) fn open_linked_reference(
        &mut self,
        key: &str,
        connection: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        match self.markdown_link_target(key) {
            Some(crate::model::CardTarget::PullRequest(number)) => {
                self.dismiss_issue_cards();
                if self.triage.open {
                    self.triage.open = false;
                    self.issues.suspend_saved_query();
                }
                self.select_repository_pull_request(number, cx);
                self.show_subview(RepositorySubview::PullRequests, cx);
            }
            Some(crate::model::CardTarget::Reference(reference)) => {
                self.open_linked_issue(&reference, connection, cx)
            }
            _ if crate::model::is_browsable(key) => {
                let url = key.to_owned();
                self.open_browser_job(
                    copy::PROVIDER_REFERENCE_JOB.as_str(),
                    copy::PROVIDER_REFERENCE_FAILURE.as_str(),
                    async move { Ok(url) },
                    cx,
                )
            }
            _ => self.open_linked_issue(key, connection, cx),
        }
    }

    pub(super) fn go_back_in_detail(&mut self, cx: &mut Context<Self>) {
        let Some((target, offset)) = self.issues.pop_trail() else {
            if self.issues.resume_saved_query() {
                self.triage.open = true;
                if self.issues.deselect() {
                    self.refresh_issues(cx);
                }
                cx.notify();
            }
            return;
        };
        self.issues.request(&target.issue_id);
        match self.issues.reference_index(&target.issue_id, Some(&target.connection_id)) {
            Some(index) => {
                self.issues_action(IssuesAction::NavigateLinked(index), cx);
                self.issues.queue_scroll_restore(offset);
            }
            None => self.read_issue_reference(
                target.issue_id,
                Some(target.connection_id),
                ReferenceOrigin::Back(offset),
                cx,
            ),
        }
    }

    fn open_parent_issue(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.issues.selected_index() else { return };
        let Some(preview) = self.issues.visible().get(index).copied() else { return };
        let issue = self.issues.detail_issue(preview);
        let Some(parent) = crate::model::parent_key(issue) else { return };
        let connection = issue.connection_id.clone();
        self.open_linked_issue(&parent, Some(&connection), cx);
    }

    fn resolve_reference(
        &mut self,
        key: &str,
        connection: Option<&str>,
        origin: ReferenceOrigin,
        cx: &mut Context<Self>,
    ) {
        match origin {
            ReferenceOrigin::Open => self.open_issue_in_list(key, connection, cx),
            ReferenceOrigin::Linked(target, offset) => {
                match self.issues.reference_index(key, connection) {
                    Some(index) => {
                        self.issues.push_trail_entry(target, offset);
                        self.issues_action(IssuesAction::NavigateLinked(index), cx);
                    }
                    None => self.warn(copy::ISSUE_PILL_NOT_FOUND, None, cx),
                }
            }
            ReferenceOrigin::Back(offset) => match self.issues.reference_index(key, connection) {
                Some(index) => {
                    self.issues_action(IssuesAction::NavigateLinked(index), cx);
                    self.issues.queue_scroll_restore(offset);
                }
                None => self.warn(copy::ISSUE_PILL_NOT_FOUND, None, cx),
            },
        }
    }

    pub fn open_tracker_reference(
        &mut self,
        issue: shared_types::TrackerIssuePreview,
        cx: &mut Context<Self>,
    ) {
        let key = issue.issue_id.clone();
        let connection = issue.connection_id.clone();
        if self.issues.include_reference(issue) {
            self.open_issue_in_list(&key, Some(&connection), cx);
        } else {
            self.warn(copy::ISSUE_PILL_NOT_FOUND, None, cx);
        }
    }

    fn read_issue_reference(
        &mut self,
        key: String,
        connection: Option<String>,
        origin: ReferenceOrigin,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let reference =
            gitvane_core::issue_references::parse_issue_references(&key).into_iter().next();
        let number = reference.as_ref().and_then(|reference| reference.provider_number());
        let lookup_key = key.clone();
        let reading = async move {
            match number {
                Some(number) => {
                    let (repository, _) = runtime
                        .linked_provider(path.clone())
                        .await?
                        .ok_or(Error::RepositoryProviderNotLinked)?;
                    let reference = runtime.provider_reference(path, number, false, None).await?;
                    let issue = referenced_issue(reference)
                        .ok_or(Error::ProviderIssueIsPullRequest { number })?;
                    Ok((Some((repository, issue)), None))
                }
                None => Ok((None, Some(runtime.issue_sources(path, lookup_key).await?))),
            }
        };
        self.spawn_tracked(
            copy::JOB_LOADING_PROVIDER_ISSUE_DETAIL.as_str(),
            reading,
            cx,
            move |view, outcome, cx| {
                if !view.issues.requested(&key) {
                    return;
                }
                view.issues.clear_request();
                match outcome {
                    Ok((Some((repository, issue)), _)) => {
                        view.issues.include_provider_reference(repository, &issue);
                        let key = format!("#{}", issue.number);
                        view.resolve_reference(&key, None, origin, cx);
                    }
                    Ok((_, Some(outcomes))) => {
                        let found = outcomes.into_iter().find_map(|outcome| match outcome {
                            TrackerIssueOutcome::Found { issue }
                                if connection
                                    .as_ref()
                                    .is_none_or(|id| *id == issue.connection_id) =>
                            {
                                Some(*issue)
                            }
                            _ => None,
                        });
                        match found {
                            Some(issue) => {
                                let key = issue.issue_id.clone();
                                let connection_id = issue.connection_id.clone();
                                if view.issues.include_reference(issue) {
                                    view.resolve_reference(&key, Some(&connection_id), origin, cx);
                                } else {
                                    view.warn(copy::ISSUE_PILL_NOT_FOUND, None, cx);
                                }
                            }
                            None => view.warn(copy::ISSUE_PILL_NOT_FOUND, None, cx),
                        }
                    }
                    Ok(_) => view.warn(copy::ISSUE_PILL_NOT_FOUND, None, cx),
                    Err(error) => {
                        view.report_read_error(copy::ISSUES_PROVIDER_DETAIL_FAILED, &error, cx)
                    }
                }
                if view.issues.abandon_reference() {
                    view.refresh_issues(cx);
                }
            },
        );
    }

    fn load_provider_issue_detail(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((generation, repository, number)) = self.issues.begin_provider_detail(index)
        else {
            return;
        };
        let stored = self.runtime.stored_provider_issue(repository.clone(), number);
        self.spawn_tracked(None, stored, cx, move |view, outcome, cx| {
            match outcome {
                Ok(Some(copy)) => {
                    view.issues.apply_stored_detail(generation, &copy.value, copy.fetched_at_millis)
                }
                Ok(None) => {}
                Err(error) => view.report_read_error(copy::ISSUES_CACHE_READ_FAILED, &error, cx),
            }
            view.refresh_provider_issue_detail(generation, repository, number, cx);
            cx.notify();
        });
    }

    fn refresh_provider_issue_detail(
        &mut self,
        generation: u64,
        repository: ProviderRepository,
        number: u64,
        cx: &mut Context<Self>,
    ) {
        let (pages, mut arrivals) = mpsc::unbounded_channel();
        let faults = self.cache_faults(cx);
        let reading = self.runtime.provider_issue_detail(repository, number, pages, faults);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(issue) = arrivals.recv().await {
                let Some(view) = this.upgrade() else { break };
                view.update(cx, |view, cx| {
                    view.issues.apply_provider_comment_page(generation, &issue);
                    cx.notify();
                });
            }
        })
        .detach();
        self.spawn_tracked(
            copy::JOB_LOADING_PROVIDER_ISSUE_DETAIL.as_str(),
            reading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(issue) => {
                    view.issues.apply_provider_detail(generation, &issue);
                    cx.notify();
                }
                Err(error) if is_user_cancelled(&error) => {}
                Err(error) => {
                    if sign_in_needed(&error) {
                        view.issues.require_detail_sign_in(generation);
                        cx.notify();
                    }
                    view.report_read_error(copy::ISSUES_PROVIDER_DETAIL_FAILED, &error, cx)
                }
            },
        );
    }

    fn load_issue_description(
        &mut self,
        generation: u64,
        target: IssueTarget,
        cx: &mut Context<Self>,
    ) {
        let key = target.issue_id.clone();
        self.read_issue_description(target, cx, move |view, issue, cx| {
            view.ticket_described(key, issue.as_deref(), cx);
            view.issues.settle_description(generation, issue)
        });
    }

    fn ticket_described(
        &self,
        key: String,
        issue: Option<&TrackerIssuePreview>,
        cx: &mut Context<Self>,
    ) {
        let (repository, description) = (self.path.clone(), issue.map(full_description));
        cx.emit(RepositoryEvent::TicketDescribed { repository, key, description });
    }

    fn describe_for_ticket(&mut self, target: IssueTarget, cx: &mut Context<Self>) {
        let key = target.issue_id.clone();
        self.read_issue_description(target, cx, move |view, issue, cx| {
            view.ticket_described(key, issue.as_deref(), cx);
            true
        });
    }

    pub(crate) fn describe_ticket_again(&mut self, key: String, cx: &mut Context<Self>) {
        match self.issues.index_of(&key).and_then(|index| self.issues.target(index)) {
            Some(target) => self.describe_for_ticket(target, cx),
            None => self.ticket_described(key, None, cx),
        }
    }

    pub(super) fn give_to_agent(&mut self, issue: &TrackerIssuePreview, cx: &mut Context<Self>) {
        let (ticket, pending) = self.issues.ticket_of(issue, self.path.clone());
        cx.emit(RepositoryEvent::GiveToAgent(ticket));
        if let Some(target) = pending.filter(|target| !self.issues.awaits_description(target)) {
            self.describe_for_ticket(target, cx);
        }
    }

    fn read_issue_description(
        &mut self,
        target: IssueTarget,
        cx: &mut Context<Self>,
        settle: impl FnOnce(&mut Self, Option<Box<TrackerIssuePreview>>, &mut Context<Self>) -> bool
        + 'static,
    ) {
        let working =
            self.runtime.issue_preview(self.path.clone(), target.issue_id, target.connection_id);
        self.spawn_tracked(
            copy::ISSUE_DESCRIPTION_JOB.as_str(),
            working,
            cx,
            move |view, outcome, cx| {
                let (text, refusal) = match &outcome {
                    Ok(TrackerIssueOutcome::Found { issue }) => (Some(issue.clone()), None),
                    Ok(refused) => (None, Some(refusal_line(refused))),
                    Err(_) => (None, None),
                };
                if settle(view, text, cx) {
                    match (outcome, refusal) {
                        (Err(error), _) if !is_user_cancelled(&error) => {
                            view.report_read_error(copy::ISSUE_DESCRIPTION_FAILED, &error, cx)
                        }
                        (_, Some(line)) => view.warn(line, None, cx),
                        _ => {}
                    }
                }
            },
        );
    }

    pub(super) fn apply_ready_issue_scroll_restore(&mut self) {
        let Some(offset) = self.issues.peek_scroll_restore() else { return };
        if self.issue_detail_scroll.max_offset().y >= -offset.y {
            self.issue_detail_scroll.set_offset(offset);
            self.issues.take_scroll_restore();
        } else if self.issue_detail_scroll.offset() != Point::default() {
            self.issues.take_scroll_restore();
        }
    }

    fn spawn_issue_write<T: 'static>(
        &mut self,
        job: &'static str,
        failure: impl Into<Caption>,
        working: RuntimeFuture<T>,
        on_done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let failure: Caption = failure.into();
        self.issues.write_busy = true;
        self.spawn_tracked(job, working, cx, move |view, outcome, cx| {
            view.issues.write_busy = false;
            match outcome {
                Ok(value) => on_done(view, value, cx),
                Err(error) => {
                    view.issues.set_status_menu(false);
                    view.report_operation_error(failure, &error, cx)
                }
            }
        });
    }

    fn load_transitions(&mut self, cx: &mut Context<Self>) {
        let provider =
            self.issues.selected_index().and_then(|index| self.issues.provider_transitions(index));
        match (provider, self.issues.selected().cloned()) {
            (Some(transitions), Some(target)) => self.issues.set_transitions(&target, transitions),
            _ => self.start_jira(
                copy::JOB_LOADING_ISSUE_TRANSITIONS.as_str(),
                copy::ISSUE_TRANSITIONS_FAILED,
                None,
                Some(JiraIssueAction::Transitions),
                cx,
            ),
        }
    }

    fn apply_transition(&mut self, cx: &mut Context<Self>) {
        let provider =
            self.issues.selected_index().and_then(|index| self.issues.provider_target(index));
        let (Some((repository, number)), Some(target), Some(transition_id)) =
            (provider, self.issues.selected().cloned(), self.issues.chosen_transition_id())
        else {
            self.start_jira(
                copy::JOB_APPLYING_ISSUE_TRANSITION.as_str(),
                copy::ISSUE_TRANSITION_FAILED,
                Some((
                    copy::ISSUE_TRANSITIONED.as_str(),
                    Box::new(IssuesModel::settle_transitions),
                )),
                self.issues.chosen_transition_id().map(JiraIssueAction::Transition),
                cx,
            );
            return;
        };
        let working = self.runtime.transition_provider_issue(repository, number, transition_id);
        self.spawn_issue_write(
            copy::JOB_APPLYING_ISSUE_TRANSITION.as_str(),
            copy::ISSUE_TRANSITION_FAILED,
            working,
            move |view, _, cx| {
                view.announce(copy::ISSUE_TRANSITIONED, cx);
                view.issues.settle_transitions(&target);
                view.refresh_issues(cx);
            },
            cx,
        );
    }

    fn post_issue_comment(&mut self, cx: &mut Context<Self>) {
        let (Some(target), Some(body)) =
            (self.issues.selected().cloned(), self.issues.comment_body())
        else {
            return;
        };
        let provider =
            self.issues.selected_index().and_then(|index| self.issues.provider_target(index));
        let posted = body.clone();
        let Some((repository, number)) = provider else {
            self.start_jira(
                copy::JOB_COMMENTING_JIRA_ISSUE.as_str(),
                copy::JIRA_COMMENT_FAILED,
                Some((
                    copy::JIRA_COMMENTED.as_str(),
                    Box::new(move |issues: &mut IssuesModel, target: &IssueTarget| {
                        issues.settle_comment(target, &posted)
                    }),
                )),
                Some(JiraIssueAction::Comment(body)),
                cx,
            );
            return;
        };
        let posting = self.runtime.post_issue_comment(ProviderIssueCommentRequest {
            repository: repository.clone(),
            number,
            body,
        });
        self.spawn_issue_write(
            copy::JOB_POSTING_ISSUE_COMMENT.as_str(),
            copy::ISSUE_COMMENT_FAILED,
            posting,
            move |view, outcome, cx| match outcome {
                ProviderIssueCommentOutcome::Posted { comment } => {
                    view.announce(copy::ISSUE_COMMENTED, cx);
                    view.issues.append_provider_comment(&repository, number, comment);
                    view.issues.settle_comment(&target, &posted);
                    if let Some(index) = view.issues.selected_index() {
                        view.load_provider_issue_detail(index, cx);
                    }
                }
                ProviderIssueCommentOutcome::Uncertain { detail } => {
                    view.warn(copy::ISSUE_COMMENT_UNCERTAIN, Some(detail), cx)
                }
            },
            cx,
        );
    }

    fn issue_comment_field(&self, cx: &Context<Self>) -> TextInput {
        let entity = cx.entity();
        text_input(
            ISSUE_COMMENT_INPUT_ID,
            self.issues.comment(),
            copy::ISSUE_COMMENT_PLACEHOLDER,
            move |text, _, cx| {
                entity.update(cx, |view, cx| {
                    view.issues.set_comment(text);
                    cx.notify();
                })
            },
        )
        .multiline(theme::ISSUE_COMMENT_MIN_HEIGHT_PX)
        .tab_navigates()
        .selector(ISSUE_COMMENT_INPUT_ID)
    }

    fn start_jira(
        &mut self,
        job: &'static str,
        failure: impl Into<Caption>,
        written: Option<JiraWritten>,
        action: Option<JiraIssueAction>,
        cx: &mut Context<Self>,
    ) {
        let failure: Caption = failure.into();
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
                    clear(&mut view.issues, &target);
                    view.refresh_issues(cx);
                }
                None => view.issues.set_transitions(&target, transitions),
            },
            cx,
        );
    }

    pub(super) fn start_issue_work(
        &mut self,
        operation: MutationOperation,
        cx: &mut Context<Self>,
    ) {
        self.issue_branch = Some((operation, cx.focus_handle()));
        cx.notify();
    }

    pub(super) fn issue_branch_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (operation, focus) = self.issue_branch.as_ref()?;
        let MutationOperation::CreateBranch { request } = operation else { return None };
        let data = self.repository_data()?;
        let trunk = data.trunk();
        let current = data.current_branch();
        let text = ManagementConfirmation {
            title: copy::ISSUE_BRANCH_TITLE.as_str(),
            warning: copy::ISSUE_BRANCH_WARNING.as_str(),
            confirm: match trunk {
                Some(_) => copy::ISSUE_BRANCH_FROM_DEFAULT.as_str(),
                None => copy::ISSUE_BRANCH_FROM_CURRENT.as_str(),
            },
            subject: copy::issue_branch_base(&request.branch_name, trunk, current),
        };
        let from_current = (trunk.is_some() && trunk != current).then(|| {
            let listener = cx.listener(|view, _, _, cx| view.create_issue_branch(false, cx));
            Box::new(listener) as ClickHandler
        });
        let panel = issue_branch_panel(
            &text,
            from_current,
            Box::new(cx.listener(|view, _, _, cx| view.create_issue_branch(true, cx))),
            Box::new(cx.listener(|view, _, _, cx| view.close_issue_branch(cx))),
        );
        Some(confirmation_overlay(panel, focus, cx, |view, _, cx| view.close_issue_branch(cx)))
    }

    fn close_issue_branch(&mut self, cx: &mut Context<Self>) {
        self.issue_branch = None;
        cx.notify();
    }

    fn create_issue_branch(&mut self, from_trunk: bool, cx: &mut Context<Self>) {
        let Some((mut operation, _)) = self.issue_branch.take() else { return };
        let trunk = self.repository_data().and_then(|data| data.trunk());
        if let (true, Some(trunk), MutationOperation::CreateBranch { request }) =
            (from_trunk, trunk, &mut operation)
        {
            request.start_point = trunk.to_owned();
        }
        let created = match &operation {
            MutationOperation::CreateBranch { request } => Some(request.branch_name.clone()),
            _ => None,
        };
        let working = self.runtime.mutate_all(self.path.clone(), vec![operation]);
        self.spawn_issue_write(
            copy::JOB_STARTING_ISSUE_WORK.as_str(),
            copy::ISSUE_BRANCH_FAILED,
            working,
            move |view, _, cx| {
                view.offer_branch_switch(created, cx);
                view.reload(cx);
            },
            cx,
        );
    }

    fn offer_branch_switch(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let origin = self.path.clone();
        let line = match &branch {
            Some(branch) => {
                let repository = copy::hide_home(&origin.display().to_string());
                copy::issue_branch_created(branch, &repository)
            }
            None => copy::ISSUE_BRANCH_CREATED.to_owned(),
        };
        let switch = branch.map(|branch| {
            ToastAction::new(copy::ISSUE_BRANCH_SWITCH, move |_, cx| {
                if let Some(view) = view.upgrade() {
                    let full_name = local_branch_ref(&branch);
                    view.update(cx, |view, cx| {
                        if view.path == origin {
                            view.switch_to_ref(&full_name, true, cx)
                        } else {
                            view.warn(copy::REFUSAL_TARGET_CHANGED, None, cx)
                        }
                    });
                }
            })
        });
        push_severity(&self.messages, MessageSeverity::Info, line, None, switch, cx);
    }

    pub(super) fn issues_panel(
        &self,
        branches: &[BranchRef],
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let results = if self.triage.open {
            self.saved_query_results(cx)
        } else {
            self.repository_issue_results(branches, width, cx)
        };
        issue_sources(
            self.issues.source(),
            self.triage.open,
            &bind(&cx.entity(), Self::issues_action),
            results,
        )
    }

    fn repository_issue_results(
        &self,
        branches: &[BranchRef],
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let (body, visible) = self.issues.presentation();
        let input = self.search_field(ISSUES_INPUT_ID);
        let names = local_branch_names(branches);
        let indexed_view = |index: usize| {
            let issue = *visible.get(index)?;
            Some((index, self.issues.view_for(issue, &names), issue))
        };
        let rows = match &body {
            IssuesBody::Rows(rows) => rows.as_slice(),
            _ => &[],
        };
        let card_view = self
            .issue_card
            .open()
            .and_then(|id| rows.iter().position(|row| row.hover_key == id))
            .and_then(indexed_view);
        let detail_view = self
            .issues
            .selected()
            .and_then(|target| {
                visible.iter().position(|issue| {
                    issue.connection_id == target.connection_id && issue.issue_id == target.issue_id
                })
            })
            .and_then(indexed_view);
        let jira = self.issue_jira_inputs();
        let now = epoch_seconds(SystemTime::now());
        let props = IssuesPanel {
            provider_connect: !matches!(self.unlinked_remote_provider(), Ok(None)),
            body: &body,
            previews: &visible,
            now,
            states: self.issues.offered_states(),
            state: self.issues.state(),
            sort: self.issues.sort(),
            notice: self.issues.stored_notice(now),
            hide_reviewed: self.issues.hide_reviewed(),
            status_menu: self.issues.status_menu_open(),
            tags_card: self.issues.tags_card(),
            review: rows.iter().find(|row| row.cursor).map(|row| row.reviewed == Some(true)),
            scope: self.issues.filter(),
            input,
            list: self.issues_list(cx),
            scroll: &self.issues_scroll,
            show_source: self.issues.multiple_sources(),
            card: card_view.as_ref().map(|(index, view, issue)| IssueCard {
                index: *index,
                view,
                issue,
                anchor: self.issue_card.anchor(),
            }),
            detail: detail_view.as_ref().map(|(index, view, issue)| {
                let expanded = self.issues.detail_expanded();
                let stacked = !expanded || width < theme::DETAIL_STACKED_BELOW_PX;
                let detail_issue = self.issues.detail_issue(issue);
                let composer =
                    (view.jira || self.issues.provider_target(*index).is_some()).then(|| {
                        issue_comment_box(
                            self.issue_comment_field(cx),
                            !self.issues.write_busy && self.issues.comment_body().is_some(),
                            &bind(&cx.entity(), Self::issues_action),
                        )
                    });
                let sections = self.triage_detail(detail_issue, composer, stacked, cx);
                let rich = crate::molecules::detail_columns(sections, stacked);
                IssueDetail {
                    index: *index,
                    view,
                    issue,
                    transitions: self.issues.transitions(),
                    chosen_transition: self.issues.transition_choice(),
                    expanded,
                    rich,
                    runs: self.issue_runs(&issue.issue_id, cx),
                    detail_scroll: &self.issue_detail_scroll,
                    back_to: self
                        .issues
                        .trail_head()
                        .map(|target| {
                            gpui::SharedString::from(copy::issue_back_to(&target.issue_id))
                        })
                        .or_else(|| {
                            self.issues
                                .saved_query_suspended()
                                .then(|| gpui::SharedString::from(copy::ISSUE_BACK_TO_SAVED_QUERY))
                        }),
                    parent: crate::model::parent_key(detail_issue),
                    jira,
                }
            }),
        };
        let entity = cx.entity();
        let on_hover: CardHover = Self::hover_action(&entity, Self::hover_issue_card);
        let on_context: IssueContext = Rc::new(move |index, position, cx| {
            entity.update(cx, |view, cx| view.open_issue_menu(index, position, cx))
        });
        issues_panel(props, &bind(&cx.entity(), Self::issues_action), &on_hover, &on_context)
    }

    fn issue_runs(&self, key: &str, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let Some(agents) = &self.agents else { return Vec::new() };
        let now = epoch_seconds(SystemTime::now());
        let runs = agents.read(cx).ticket_runs(key);
        runs.map(|(run, detail)| {
            let run_id = run.run_id;
            let open = cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.emit(RepositoryEvent::OpenAgentRun(run_id))
            });
            let age = run_started_label(run.updated_at_ms, now);
            agent_run_row(run, age, false, None, detail, open, None)
        })
        .collect()
    }

    fn review_issue(&mut self, done: bool, cx: &mut Context<Self>) {
        let Some(index) = self.issues.cursor_index() else { return };
        let Some(target) = self.issues.target(index) else { return };
        let stamp = if done {
            let Some(updated) =
                self.issues.visible().get(index).map(|issue| issue.updated_at_millis)
            else {
                return;
            };
            Some(match updated {
                Some(time) => time,
                None => UNDATED_ISSUE_STAMP,
            })
        } else {
            None
        };
        let save = self.runtime.mark_issue(
            self.path.clone(),
            target.connection_id.clone(),
            target.issue_id.clone(),
            stamp,
        );
        self.spawn_tracked(None, save, cx, move |view, result, cx| {
            match result {
                Err(error) => view.report_operation_error(copy::ISSUES_MARK_FAILED, &error, cx),
                Ok(()) => {
                    let advance = done
                        && view.issues.cursor_index().and_then(|i| view.issues.target(i)).as_ref()
                            == Some(&target);
                    let next =
                        view.issues.position_of(&target).and_then(|i| view.issues.target(i + 1));
                    view.issues.apply_mark(target, stamp);
                    if advance
                        && view.issues.can_follow_cursor()
                        && let Some(i) = next.and_then(|key| view.issues.position_of(&key))
                    {
                        reveal_row(&view.issues_scroll, i, theme::sized(theme::ROW_H_PX));
                        view.issues_action(IssuesAction::SelectIssue(i), cx);
                    }
                }
            }
            cx.notify();
        });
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
            .on_action(cx.listener(|this, _: &IssueGiveToAgent, _, cx| {
                this.cursor_issue_action(IssuesAction::GiveToAgent, cx)
            }))
            .on_action(cx.listener(|this, _: &IssueOpenInProvider, _, cx| {
                this.cursor_issue_action(IssuesAction::OpenIssue, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _: &MouseDownEvent, window, cx| window.focus(&target, cx)),
            )
            .on_scroll(cx.listener(|this, _, _, cx| {
                if this.issues.close_tags() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.modifiers == Default::default() {
                    let action = match event.keystroke.key.as_str() {
                        "t" => Some(IssuesAction::SavedQueries),
                        "r" => Some(IssuesAction::Refresh),
                        "h" => Some(IssuesAction::ToggleReviewed),
                        KEY_SPACE => Some(IssuesAction::Review(true)),
                        "u" => Some(IssuesAction::Review(false)),
                        _ => None,
                    };
                    if let Some(action) = action {
                        cx.stop_propagation();
                        this.issues_action(action, cx);
                        return;
                    }
                }
                this.issues_key(event, cx);
            }))
    }

    fn cursor_issue_action(&mut self, action: fn(usize) -> IssuesAction, cx: &mut Context<Self>) {
        if let Some(index) = self.issues.cursor_index() {
            self.issues_action(action(index), cx);
        }
    }

    fn follow_issue_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.issues.cursor_index()
            && self.issues.selected().is_some()
            && self.issues.can_follow_cursor()
            && self.issues.selected_index() != Some(index)
        {
            self.issues_action(IssuesAction::SelectIssue(index), cx);
        }
    }

    fn issues_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key =
            match (event.keystroke.modifiers == Default::default(), event.keystroke.key.as_str()) {
                (true, KEY_J) => Some(CardKey::Move(CardMove::Next)),
                (true, KEY_K) => Some(CardKey::Move(CardMove::Previous)),
                _ => CardKey::of(&event.keystroke),
            };
        match key {
            Some(CardKey::Move(movement)) => {
                self.issue_card.dismiss();
                self.issues.move_cursor(movement);
                if let Some(index) = self.issues.cursor_index() {
                    reveal_row(&self.issues_scroll, index, theme::sized(theme::ROW_H_PX));
                    load_when_settled(
                        self,
                        |view| &mut view.issue_selection_settle,
                        Self::follow_issue_cursor,
                        cx,
                    );
                }
                cx.notify();
            }
            Some(CardKey::Select) => {
                if let Some(index) = self.issues.cursor_index() {
                    reveal_row(&self.issues_scroll, index, theme::sized(theme::ROW_H_PX));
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

    fn issue_jira_inputs(&self) -> JiraInputs {
        JiraInputs {
            pull_request_url: self.search_field(JIRA_PR_URL_INPUT_ID),
            busy: self.issues.write_busy,
            can_link: self.issues.pull_request_link().is_some(),
            pull_request_title: self.search_field(JIRA_PR_TITLE_INPUT_ID),
        }
    }
}
