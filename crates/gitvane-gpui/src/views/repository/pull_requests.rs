use std::ops::Range;
use std::rc::Rc;
use std::time::SystemTime;

use gitvane_core::pull_request_sync::SyncProgress;
use gitvane_core::repository_pull_requests::{FIRST_PAGE, candidate_not_visible};
use gpui::{
    AnyElement, App, AsyncApp, ClipboardItem, Context, Div, Focusable, InteractiveElement,
    KeyDownEvent, MouseButton, MouseDownEvent, WeakEntity, Window,
};
use shared_errors::Error;
use shared_types::provider::{ProviderPullRequestAction, ProviderRepository};
use shared_types::{PrSyncSummary, RefKind};

use super::operations::{push_failure, push_note};
use super::{RepositoryEvent, RepositoryView};

use crate::atoms::{
    ActionHandler, SearchKey, reveal_row, scrolled_rows, search_key, typing_in_field, viewport_rows,
};
use crate::copy;
use crate::element_ids::{
    KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_TAB, KEY_UP, REPO_PR_FACET_FILTER_ID, REPO_PR_SEARCH_ID,
};
use crate::jobs::retry_superseded;
use crate::messages::{MessageKey, MessageKind, MessageSeverity, failure_detail};
use crate::model::TextTarget;
use crate::model::times::epoch_seconds;
use crate::model::{
    EscapeStep, HighlightStep, LinkedIssueKeys, OutboxIntent, OutboxKey, PrDensity, PrFacet,
    PreviewAction, PreviewSide, PullRequestBarAction, PullRequestBarEffect, PullRequestCommand,
    PullRequestKey, PullRequestRowView, PullRequestStateFilter, RepositoryPullRequestsAction,
    RepositoryPullRequestsBody, RepositorySettingsTab, RepositorySubview, ReviewTarget,
    ReviewVerdict, ReviewerPool, escape_step, local_listing_error, near_end, sync_outcome,
};
use crate::molecules::{QueryBoxActions, QueryBoxProps, pr_query_box};
use crate::organisms::{
    DetailPlacement, OutboxConflicts, PullRequestDetail, RepositoryHeaderInputs,
    RepositoryPullRequestsHandler, RepositoryPullRequestsView, pull_request_detail,
    pull_request_detail_empty, pull_request_detail_pane, repository_pull_request_header,
    repository_pull_requests_panel,
};
use crate::pull_requests::now_seconds;
use crate::pull_requests::{OfflineSet, ProviderRequestMode};
use crate::shortcuts::{PULL_REQUESTS_LIST_CONTEXT, PullRequestApprove};
use crate::theme;
use crate::views::pull_request_text::edit_text_click;
use crate::views::{
    load_when_settled, pull_request_command_work, spawn_ci_insights, spawn_conversation,
    spawn_merge_options, spawn_pull_request_command, spawn_reviewer_search, spawn_sent_drafts,
};
use providers::avatar::AvatarOrigin;
use workspace_runtime::pull_request_checkout::PULL_REQUEST_HEAD_MOVED;
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotOperation;

const STORED_LIST_UNREAD: &str = "the stored pull requests could not be read";
const STORED_VIEWERS_UNREAD: &str = "the provider accounts could not be read";
const STORED_TEAMS_UNREAD: &str = "the stored review teams could not be read";

impl RepositoryView {
    pub(super) fn pull_requests_action(
        &mut self,
        action: RepositoryPullRequestsAction,
        cx: &mut Context<Self>,
    ) {
        if !matches!(
            action,
            RepositoryPullRequestsAction::SetFacetMenu(_)
                | RepositoryPullRequestsAction::ToggleFacet(..)
        ) {
            self.repository_pull_requests.set_facet_menu(None);
        }
        match action {
            RepositoryPullRequestsAction::ContinueSearch => {
                self.repository_pull_requests.rearm_search_on_scroll();
                self.load_more_pull_requests_when_scrolled(cx);
            }
            RepositoryPullRequestsAction::Sync => {
                if self.repository_pull_requests.syncing() {
                    return;
                }
                match self.repository_pull_requests.begin_sync() {
                    Some(repository) => self.sync_repository_pull_requests(
                        repository,
                        Some(copy::JOB_SYNCING_REPO_PRS),
                        ProviderRequestMode::Interactive,
                        cx,
                    ),
                    None => self.load_repository_pull_requests(true, cx),
                }
            }
            RepositoryPullRequestsAction::Select(number) => {
                self.pr_selection_settle = None;
                if let Some((repository, number)) = self.repository_pull_requests.select(number) {
                    self.load_ci_insights(repository, number, cx);
                }
                self.load_outbox(cx);
            }
            RepositoryPullRequestsAction::Show(number) => {
                self.show_repository_pull_request(number, cx)
            }
            RepositoryPullRequestsAction::Preview(side, action) => {
                self.preview_action(side, action, cx)
            }
            RepositoryPullRequestsAction::Comparison(action) => self.comparison_action(action, cx),
            RepositoryPullRequestsAction::RefreshCi => {
                if let Some((repository, number)) = self.repository_pull_requests.refresh_ci() {
                    self.load_ci_insights(repository, number, cx);
                }
            }
            RepositoryPullRequestsAction::EditLocal(field, text) => {
                let form = self.repository_pull_requests.local_form_mut();
                form.set_menu(None);
                form.set_text(field, text);
            }
            RepositoryPullRequestsAction::SetStateFilter(state) => {
                if self.repository_pull_requests.set_state_filter(state) {
                    self.reload_repository_pull_requests(cx);
                } else {
                    self.walk_repository_pull_request_search(cx);
                }
            }
            RepositoryPullRequestsAction::SelectView(query, state) => {
                if self.repository_pull_requests.select_view(query, state) {
                    self.reload_repository_pull_requests(cx);
                } else {
                    self.walk_repository_pull_request_search(cx);
                }
            }
            RepositoryPullRequestsAction::StartViewNaming => {
                if let Err(error) = self.repository_pull_requests.begin_view_naming() {
                    self.report_operation_error(copy::SAVED_INVALID, &error, cx);
                }
            }
            RepositoryPullRequestsAction::EditViewName(text) => {
                self.repository_pull_requests.edit_view_name(text);
            }
            RepositoryPullRequestsAction::CancelViewName => {
                self.repository_pull_requests.cancel_view_naming();
            }
            RepositoryPullRequestsAction::SubmitViewName => self.submit_pull_request_view(cx),
            RepositoryPullRequestsAction::RemoveView(id) => self.remove_pull_request_view(id, cx),
            RepositoryPullRequestsAction::PlanStack => self.open_stack_plan(cx),
            RepositoryPullRequestsAction::ToggleStack(key) => {
                self.repository_pull_requests.toggle_stack(key)
            }
            RepositoryPullRequestsAction::ToggleMark(number) => {
                self.repository_pull_requests.toggle_mark(number)
            }
            RepositoryPullRequestsAction::TakeMarkedOffline => {
                let targets = self.repository_pull_requests.marked_targets();
                self.repository_pull_requests.clear_marks();
                self.take_offline(OfflineSet::ReviewTargets(targets), cx);
            }
            RepositoryPullRequestsAction::TakeRepositoryOffline => {
                match self.repository_pull_requests.repository().cloned() {
                    Some(repository) => self.take_offline(OfflineSet::Repository(repository), cx),
                    None => self.report_operation_error(
                        copy::TAKE_OFFLINE_FAILED,
                        &Error::Validation {
                            reason: copy::PR_TAKE_REPOSITORY_NO_REPOSITORY.to_owned(),
                        },
                        cx,
                    ),
                }
            }
            RepositoryPullRequestsAction::AskReleaseRepositoryOffline => {
                self.repository_pull_requests.set_release_confirming(true);
            }
            RepositoryPullRequestsAction::CancelReleaseRepositoryOffline => {
                self.repository_pull_requests.set_release_confirming(false);
            }
            RepositoryPullRequestsAction::ReleaseRepositoryOffline => {
                self.repository_pull_requests.set_release_confirming(false);
                match self.repository_pull_requests.repository().cloned() {
                    Some(repository) => self.release_repository_offline(repository, cx),
                    None => self.report_operation_error(
                        copy::RELEASE_OFFLINE_FAILED,
                        &Error::Validation {
                            reason: copy::PR_TAKE_REPOSITORY_NO_REPOSITORY.to_owned(),
                        },
                        cx,
                    ),
                }
            }
            RepositoryPullRequestsAction::StartLocal => {
                self.repository_pull_requests.local_form_mut().open();
                self.local_pull_request_modal.open();
            }
            RepositoryPullRequestsAction::EscapeLocal => {
                self.repository_pull_requests.local_form_mut().escape();
            }
            RepositoryPullRequestsAction::CreateLocal => self.create_local_pull_request(cx),
            RepositoryPullRequestsAction::CancelLocal => {
                self.repository_pull_requests.local_form_mut().close();
            }
            RepositoryPullRequestsAction::SetLocalMenu(menu) => {
                self.repository_pull_requests.local_form_mut().set_menu(menu);
            }
            RepositoryPullRequestsAction::PickLocal(field, branch) => {
                self.repository_pull_requests.local_form_mut().pick(field, branch);
            }
            RepositoryPullRequestsAction::Bar(action) => self.pull_request_bar_action(*action, cx),
            RepositoryPullRequestsAction::OpenLocal(id) => self.open_local_review(id, cx),
            RepositoryPullRequestsAction::PickSuggestion(label) => {
                if self.repository_pull_requests.accept_suggestion(&label) {
                    self.pr_suggestions_scroll.scroll_to_item(0);
                    self.walk_repository_pull_request_search(cx);
                    self.focus_search(REPO_PR_SEARCH_ID, cx);
                }
            }
            RepositoryPullRequestsAction::ReplaceToken { span, original, fix } => {
                self.replace_pull_request_token(span, &original, &fix, cx);
            }
            RepositoryPullRequestsAction::SetQuery(query) => {
                self.set_pull_request_query(query, cx);
                self.focus_search(REPO_PR_SEARCH_ID, cx);
            }
            RepositoryPullRequestsAction::CloseSuggestions => {
                self.repository_pull_requests.close_suggestions();
            }
            RepositoryPullRequestsAction::SetFacetMenu(facet) => {
                self.repository_pull_requests.set_facet_menu(facet);
                if facet.is_some_and(PrFacet::filterable) {
                    self.focus_search(REPO_PR_FACET_FILTER_ID, cx);
                }
            }
            RepositoryPullRequestsAction::ToggleFacet(option, value) => {
                match self.repository_pull_requests.toggle_facet(option, &value) {
                    Ok(()) => self.walk_repository_pull_request_search(cx),
                    Err(refusal) => {
                        push_note(&self.messages, copy::facet_edit_refused(refusal), None, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    pub fn pull_requests_body(&self) -> Option<&RepositoryPullRequestsBody> {
        self.repository_pull_requests.body()
    }

    pub fn provider_accounts_changed(&mut self, cx: &mut Context<Self>) {
        if self.open_deferred && self.pull_requests_untouched() && self.settings.tab().is_none() {
            return;
        }
        self.resolve_picture_origin(cx);
        self.repository_pull_requests.cancel_view_naming();
        self.load_repository_pull_requests(self.subview == RepositorySubview::PullRequests, cx);
        if self.settings.tab() == Some(RepositorySettingsTab::Integrations) {
            self.load_integrations(cx);
        }
        cx.notify();
    }

    pub(super) fn resolve_picture_origin(&mut self, cx: &mut Context<Self>) {
        let generation = self.graph.begin_picture_origin();
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let resolving = retry_superseded(move || runtime.linked_provider(path.clone()));
        self.spawn_loading(copy::PROVIDER_LINK_JOB, resolving, cx, move |view, outcome, cx| {
            match outcome {
                Ok(linked) => {
                    let origin = linked
                        .as_ref()
                        .map(|(repository, kind)| {
                            AvatarOrigin::for_connection(*kind, &repository.web_url)
                        })
                        .filter(AvatarOrigin::is_github);
                    let github = origin.is_some();
                    if view.graph.set_picture_origin(generation, origin) {
                        view.settings.set_provider(linked);
                        cx.notify();
                        if github {
                            view.resolve_account_emails(generation, cx);
                        }
                    }
                }
                Err(error) => {
                    if view.graph.set_picture_origin(generation, None) {
                        view.settings.set_provider(None);
                        view.report_operation_error(copy::PROVIDER_LINK_FAILURE, &error, cx);
                    }
                }
            }
        });
    }

    fn resolve_account_emails(&mut self, generation: u64, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let reading = retry_superseded(move || runtime.cached_account_emails(path.clone()));
        self.spawn_loading(copy::ACCOUNT_EMAILS_JOB, reading, cx, move |view, outcome, cx| {
            let mut fresh = false;
            match outcome {
                Ok(Some(cached)) => {
                    if !view.graph.set_email_logins(generation, cached.logins) {
                        return;
                    }
                    cx.notify();
                    fresh = cached.fresh;
                }
                Ok(None) => {}
                Err(error) => {
                    if view.graph.admits_picture(generation) {
                        view.report_account_emails_failure(&error, cx);
                    }
                }
            }
            if !fresh {
                view.refresh_account_emails(generation, cx);
            }
        });
    }

    fn report_account_emails_failure(&mut self, error: &Error, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.account_emails_failure_reported, true) {
            self.report_operation_error(copy::ACCOUNT_EMAILS_FAILURE, error, cx);
        }
    }

    fn refresh_account_emails(&mut self, generation: u64, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let resolving = retry_superseded(move || runtime.linked_account_emails(path.clone()));
        self.spawn_loading(copy::ACCOUNT_EMAILS_JOB, resolving, cx, move |view, outcome, cx| {
            match outcome {
                Ok(Some(outcome)) => {
                    if !view.graph.set_email_logins(generation, outcome.logins) {
                        return;
                    }
                    cx.notify();
                    for failure in &outcome.failures {
                        view.report_account_emails_failure(failure, cx);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    if view.graph.admits_picture(generation) {
                        view.report_account_emails_failure(&error, cx);
                    }
                }
            }
        });
    }

    pub(super) fn load_repository_pull_requests(
        &mut self,
        auto_sync: bool,
        cx: &mut Context<Self>,
    ) {
        let generation = self.repository_pull_requests.begin_load();
        self.spawn_repository_pull_requests_load(generation, auto_sync, cx);
    }

    pub(super) fn show_repository_pull_requests(&mut self, cx: &mut Context<Self>) {
        let (generation, auto_sync) = self.repository_pull_requests.begin_subview_load();
        self.spawn_repository_pull_requests_load(generation, auto_sync, cx);
    }

    pub(super) fn reload_repository_pull_requests(&mut self, cx: &mut Context<Self>) {
        let generation = self.repository_pull_requests.begin_reload();
        self.spawn_repository_pull_requests_load(generation, false, cx);
    }

    fn take_offline(&mut self, set: OfflineSet, cx: &mut Context<Self>) {
        let work = self.runtime.take_offline(set);
        self.spawn_tracked(copy::JOB_TAKING_OFFLINE, work, cx, |view, outcome, cx| match outcome {
            Ok(report) => {
                for error in &report.failed {
                    view.report_operation_error(copy::OFFLINE_PULL_REQUEST_FAILED, error, cx);
                }
                for error in &report.budget_failed {
                    view.report_operation_error(copy::OFFLINE_BUDGET_ENFORCEMENT_FAILED, error, cx);
                }
                for error in &report.mirror_failed {
                    view.report_operation_error(copy::OFFLINE_THREAD_MIRROR_FAILED, error, cx);
                }
                for error in &report.fallback {
                    view.report_operation_error(copy::OFFLINE_SYNC_FELL_BACK, error, cx);
                }
                view.refresh_offline_marks(cx);
            }
            Err(error) => view.report_operation_error(copy::TAKE_OFFLINE_FAILED, &error, cx),
        });
    }

    fn release_repository_offline(
        &mut self,
        repository: ProviderRepository,
        cx: &mut Context<Self>,
    ) {
        let work = self.runtime.release_offline(OfflineSet::Repository(repository));
        self.spawn_tracked(
            copy::JOB_RELEASING_OFFLINE,
            work,
            cx,
            |view, outcome, cx| match outcome {
                Ok(release) => {
                    for error in &release.failed {
                        view.report_operation_error(copy::RELEASE_OFFLINE_FAILED, error, cx);
                    }
                    view.refresh_offline_marks(cx);
                }
                Err(error) => view.report_operation_error(copy::RELEASE_OFFLINE_FAILED, &error, cx),
            },
        );
    }

    pub(crate) fn refresh_offline_marks(&mut self, cx: &mut Context<Self>) {
        let generation = self.repository_pull_requests.generation();
        let Some(repository) = self.repository_pull_requests.repository().cloned() else {
            return;
        };
        let runtime = self.runtime.clone();
        let owner = repository.clone();
        self.spawn_tracked(
            None,
            async move { runtime.offline_marks(repository).await },
            cx,
            move |view, outcome, cx| match outcome {
                Ok(marks) if view.repository_pull_requests.admits(generation) => {
                    view.repository_pull_requests.set_offline(&owner, marks);
                    view.load_outbox(cx);
                }
                Err(error) if view.repository_pull_requests.admits(generation) => {
                    view.report_operation_error(copy::OFFLINE_LOAD_FAILED, &error, cx);
                }
                Ok(_) | Err(_) => {}
            },
        );
    }

    fn show_stored_pull_requests(
        &mut self,
        generation: u64,
        state: PullRequestStateFilter,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let stored = retry_superseded(move || {
            runtime.stored_repository_pull_requests(path.clone(), state.query_state())
        });
        let accounts = self.runtime.provider_accounts();
        let teams = self.runtime.viewer_teams();
        let work = async move { Ok((stored.await?, accounts.await, teams.await, now_seconds()?)) };
        self.spawn_tracked(None, work, cx, move |view, outcome, cx| {
            let applied = outcome.and_then(|(stored, accounts, teams, now)| {
                let Some(loaded) =
                    stored.filter(|_| view.repository_pull_requests.admits(generation))
                else {
                    return Ok(false);
                };
                match accounts {
                    Ok(viewers) => view.repository_pull_requests.set_viewers(&viewers.accounts),
                    Err(error) => tracing::warn!(%error, "{STORED_VIEWERS_UNREAD}"),
                }
                match teams {
                    Ok(stored) => view.repository_pull_requests.set_viewer_teams(stored),
                    Err(error) => tracing::warn!(%error, "{STORED_TEAMS_UNREAD}"),
                }
                view.repository_pull_requests.apply_stored(generation, &loaded, now)
            });
            match applied {
                Ok(true) => {
                    view.refresh_offline_marks(cx);
                    cx.notify();
                }
                Ok(false) => {}
                Err(error) => tracing::warn!(%error, "{STORED_LIST_UNREAD}"),
            }
        });
    }

    fn spawn_repository_pull_requests_load(
        &mut self,
        generation: u64,
        auto_sync: bool,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let state = self.repository_pull_requests.filter().state;
        if self.repository_pull_requests.body().is_none() {
            self.show_stored_pull_requests(generation, state, cx);
        }
        let loading = retry_superseded(move || {
            runtime.repository_pull_requests(path.clone(), state.query_state())
        });
        let accounts = self.runtime.provider_accounts();
        let settings =
            self.shows_path().then(|| self.runtime.repository_settings(self.path.clone()));
        let teams = self.runtime.viewer_teams();
        let work = async move {
            let loaded = loading.await?;
            let settings = match settings {
                Some(reading) => Some(reading.await?),
                None => None,
            };
            Ok((loaded, accounts.await, now_seconds()?, teams.await, settings))
        };
        self.spawn_loading(copy::JOB_LOADING_REPO_PRS, work, cx, move |view, outcome, cx| {
            let applied = outcome.and_then(|(loaded, accounts, now, teams, settings)| {
                if view.repository_pull_requests.admits(generation) {
                    let automatic = settings.and_then(|saved| saved.pull_requests.automatic_sync);
                    view.repository_pull_requests.set_automatic_sync(automatic);
                    match teams {
                        Ok(stored) => view.repository_pull_requests.set_viewer_teams(stored),
                        Err(error) => {
                            view.repository_pull_requests.set_viewer_teams(Vec::new());
                            view.report_operation_error(
                                copy::REPO_PR_TEAMS_UNAVAILABLE,
                                &error,
                                cx,
                            );
                        }
                    }
                }
                match &accounts {
                    Ok(viewers) => {
                        view.repository_pull_requests.set_viewers(&viewers.accounts);
                        for failure in &viewers.unavailable {
                            view.report_operation_error(
                                copy::REPO_PR_VIEWER_UNAVAILABLE,
                                &failure.error,
                                cx,
                            );
                        }
                    }
                    Err(error) => {
                        view.repository_pull_requests.set_viewers(&[]);
                        view.report_operation_error(copy::REPO_PR_VIEWER_UNAVAILABLE, error, cx);
                    }
                }
                view.repository_pull_requests.apply_loaded(generation, &loaded, now)?;
                Ok(local_listing_error(&loaded))
            });
            match applied {
                Err(error) => {
                    if view.repository_pull_requests.fail_load(generation) {
                        if candidate_not_visible(&error)
                            && let Err(refused) =
                                view.repository_pull_requests.deny_access(generation)
                        {
                            view.report_operation_error(copy::REPO_PR_LOAD_FAILED, &refused, cx);
                        }
                        view.preview_host.update(cx, |host, _| host.cancel_request());
                        view.report_operation_error(copy::REPO_PR_LOAD_FAILED, &error, cx);
                    }
                }
                Ok(_) if !view.repository_pull_requests.admits(generation) => {}
                Ok(local_failure) => {
                    view.announce_local_listing(local_failure.as_ref(), cx);
                    view.refresh_merge_options(true, cx);
                    view.refresh_offline_marks(cx);
                    view.announce_pull_request_notices(cx);
                    view.backfill_open_count(cx);
                    view.reload_pull_request_views(cx);
                    view.sync_context_review(cx);
                    view.settle_previews(cx);
                    view.start_requested_preview(cx);
                    view.settle_requested_selection(generation, cx);
                    if auto_sync
                        && view.subview == RepositorySubview::PullRequests
                        && let Some(repository) = view.repository_pull_requests.begin_auto_sync()
                    {
                        view.sync_repository_pull_requests(
                            repository,
                            Some(copy::JOB_SYNCING_REPO_PRS),
                            ProviderRequestMode::Background,
                            cx,
                        );
                    }
                    view.walk_repository_pull_request_search(cx);
                    view.advance_landing(cx);
                }
            }
        });
    }

    pub(super) fn settle_requested_selection(&mut self, generation: u64, cx: &mut Context<Self>) {
        match self.repository_pull_requests.unloaded_request() {
            Some((repository, number)) => {
                self.load_requested_pull_request(generation, repository, number, cx)
            }
            None => {
                let selection = self.repository_pull_requests.take_requested_selection();
                self.open_requested_selection(selection, cx);
            }
        }
    }

    fn load_requested_pull_request(
        &mut self,
        generation: u64,
        repository: ProviderRepository,
        number: u64,
        cx: &mut Context<Self>,
    ) {
        let loading = self.runtime.stored_pull_request(repository, number);
        let work = async move { Ok((loading.await?, now_seconds()?)) };
        self.spawn_tracked(None, work, cx, move |view, outcome, cx| {
            let applied = outcome.and_then(|(pull_request, now)| {
                view.repository_pull_requests.apply_requested(generation, &pull_request, now)
            });
            match applied {
                Ok(selection) => {
                    view.settle_previews(cx);
                    view.open_requested_selection(selection, cx)
                }
                Err(error)
                    if view.repository_pull_requests.admits(generation)
                        && view
                            .repository_pull_requests
                            .unloaded_request()
                            .is_some_and(|(_, wanted)| wanted == number) =>
                {
                    view.repository_pull_requests.clear_selection();
                    view.report_operation_error(copy::REPO_PR_LOAD_FAILED, &error, cx)
                }
                Err(_) => {}
            }
        });
    }

    fn open_requested_selection(
        &mut self,
        selection: Option<(ProviderRepository, u64)>,
        cx: &mut Context<Self>,
    ) {
        if let Some((repository, number)) = selection {
            self.load_ci_insights(repository, number, cx);
            self.load_outbox(cx);
            cx.notify();
        }
    }

    fn announce_local_listing(&self, failure: Option<&Error>, cx: &mut Context<Self>) {
        let key = MessageKey {
            code: Some(copy::REPO_PR_LOCAL_LISTING_CODE.to_owned()),
            ..MessageKey::bare(copy::PR_NOTICE_GROUP, MessageKind::PullRequestNotice)
        };
        self.messages.update(cx, |messages, cx| match failure {
            Some(error) => messages.push_keyed(
                key,
                copy::PR_LOCAL_LOAD_FAILED,
                Some(failure_detail(error)),
                cx,
            ),
            None => messages.dismiss_key(&key, cx),
        });
    }

    fn announce_pull_request_notices(&self, cx: &mut Context<Self>) {
        let stale = match self.repository_pull_requests.body() {
            Some(RepositoryPullRequestsBody::Linked(view)) => view.stale_remote.clone(),
            _ => None,
        };
        let key = MessageKey {
            code: Some(copy::REPO_PR_STALE_REMOTE_CODE.to_owned()),
            ..MessageKey::bare(copy::PR_NOTICE_GROUP, MessageKind::PullRequestNotice)
        };
        self.messages.update(cx, |messages, cx| match stale {
            Some(text) => {
                messages.push_keyed_severity(key, MessageSeverity::Warning, text, None, cx)
            }
            None => messages.dismiss_key(&key, cx),
        });
    }

    fn backfill_open_count(&mut self, cx: &mut Context<Self>) {
        let Some(generation) = self.repository_pull_requests.begin_open_backfill() else {
            return;
        };
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let loading = retry_superseded(move || {
            runtime
                .repository_pull_requests(path.clone(), PullRequestStateFilter::Open.query_state())
        });
        let work = async move { Ok((loading.await?, now_seconds()?)) };
        self.spawn_loading(copy::JOB_LOADING_REPO_PRS, work, cx, move |view, outcome, cx| {
            let applied = outcome.and_then(|(loaded, now)| {
                view.repository_pull_requests.apply_open_backfill(generation, &loaded, now)
            });
            if let Err(error) = applied
                && view.repository_pull_requests.fail_open_backfill(generation)
            {
                view.report_operation_error(copy::REPO_PR_LOAD_FAILED, &error, cx);
            }
            cx.notify();
        });
    }

    fn reload_pull_request_views(&mut self, cx: &mut Context<Self>) {
        let Some((generation, connection_id)) = self.repository_pull_requests.views_request()
        else {
            return;
        };
        let loading = self.runtime.pr_views(connection_id);
        self.spawn_loading(copy::JOB_LOADING_REPO_VIEWS, loading, cx, move |view, outcome, cx| {
            if view.repository_pull_requests.admits(generation) {
                match outcome {
                    Ok(loaded) => {
                        for refusal in view.repository_pull_requests.apply_account_views(loaded) {
                            view.report_operation_error(
                                copy::SAVED_VIEW_UNRENDERABLE,
                                &refusal,
                                cx,
                            );
                        }
                    }
                    Err(error) => view.report_operation_error(copy::SAVED_LOAD_FAILED, &error, cx),
                }
            }
        });
    }

    fn submit_pull_request_view(&mut self, cx: &mut Context<Self>) {
        match self.repository_pull_requests.prepare_view_save() {
            Ok((account, input)) => {
                let saving = self.runtime.save_pr_view(account, input);
                self.spawn_tracked(copy::JOB_SAVING_VIEW, saving, cx, |view, outcome, cx| {
                    match outcome {
                        Ok(()) => {
                            view.repository_pull_requests.cancel_view_naming();
                            view.reload_pull_request_views(cx);
                        }
                        Err(error) => {
                            view.report_operation_error(copy::SAVED_SAVE_FAILED, &error, cx)
                        }
                    }
                });
            }
            Err(error) => self.report_operation_error(copy::SAVED_INVALID, &error, cx),
        }
    }

    fn remove_pull_request_view(&mut self, id: String, cx: &mut Context<Self>) {
        match self.repository_pull_requests.view_account() {
            Ok(account) => {
                let deleting = self.runtime.delete_pr_view(account, id);
                self.spawn_tracked(copy::JOB_DELETING_SAVED, deleting, cx, |view, outcome, cx| {
                    match outcome {
                        Ok(()) => view.reload_pull_request_views(cx),
                        Err(error) => {
                            view.report_operation_error(copy::SAVED_DELETE_FAILED, &error, cx)
                        }
                    }
                });
            }
            Err(error) => self.report_operation_error(copy::SAVED_INVALID, &error, cx),
        }
    }

    pub fn open_preview(&mut self, number: u64, cx: &mut Context<Self>) {
        self.preview_host.update(cx, |host, _| host.request(number));
        if self.pull_requests_untouched() || self.repository_pull_requests.first_load_failed() {
            self.load_repository_pull_requests(false, cx);
        }
        self.start_requested_preview(cx);
    }

    fn start_requested_preview(&mut self, cx: &mut Context<Self>) {
        if self.repository_pull_requests.is_loading() {
            return;
        }
        if let Some(number) = self.preview_host.update(cx, |host, _| host.take_requested()) {
            let shown = self.preview_host.read(cx).shows(number);
            let action = if shown { PreviewAction::Refresh } else { PreviewAction::Open(number) };
            self.preview_action(PreviewSide::Head, action, cx);
        }
    }

    pub fn refresh_pull_requests_on_focus(&mut self, cx: &mut Context<Self>) {
        if self.subview != RepositorySubview::PullRequests {
            return;
        }
        if let Some((generation, auto_sync)) = self.repository_pull_requests.begin_focus_reload() {
            self.spawn_repository_pull_requests_load(generation, auto_sync, cx);
            cx.notify();
        }
    }

    pub(super) fn load_more_pull_requests_when_scrolled(&mut self, cx: &mut Context<Self>) {
        let total = self.repository_pull_requests.matched_count();
        let row_height_px = PrDensity::current().row_height_px();
        let window = scrolled_rows(&self.pull_requests_scroll, total, row_height_px);
        let viewport = viewport_rows(&self.pull_requests_scroll, row_height_px);
        if !near_end(total, window.end, viewport) {
            return;
        }
        if let Some(next) = self.repository_pull_requests.begin_scroll_page() {
            self.spawn_repository_pull_requests_page(next, cx);
        }
    }

    fn replace_pull_request_token(
        &mut self,
        span: Range<usize>,
        original: &str,
        replacement: &str,
        cx: &mut Context<Self>,
    ) {
        match self.repository_pull_requests.replace_token(span, original, replacement) {
            Ok(()) => {
                self.walk_repository_pull_request_search(cx);
                self.focus_search(REPO_PR_SEARCH_ID, cx);
            }
            Err(error) => push_failure(&self.messages, copy::PR_QUERY_EDIT_REFUSED, &error, cx),
        }
    }

    fn set_pull_request_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.repository_pull_requests.set_query(query);
        self.report_pull_request_search_refusal(cx);
        self.walk_repository_pull_request_search(cx);
    }

    fn report_pull_request_search_refusal(&mut self, cx: &mut Context<Self>) {
        let refusal = self.repository_pull_requests.filter().parsed.refusal();
        let text = refusal.as_ref().map(ToString::to_string);
        if text == self.reported_pr_search_refusal {
            return;
        }
        self.reported_pr_search_refusal = text;
        if let Some(error) = refusal {
            self.report_operation_error(copy::REPO_PR_SEARCH_REFUSED, &error, cx);
        }
    }

    pub(super) fn debounce_repository_pull_request_search(&mut self, cx: &mut Context<Self>) {
        self.repo_pr_search_debounce =
            Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(theme::REPO_PR_SEARCH_DEBOUNCE).await;
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| {
                        view.report_pull_request_search_refusal(cx);
                        view.walk_repository_pull_request_search(cx)
                    });
                }
            }));
    }

    pub(super) fn walk_repository_pull_request_search(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.repository_pull_requests.begin_search_walk() {
            self.spawn_repository_pull_requests_page(next, cx);
        }
    }

    fn spawn_repository_pull_requests_page(
        &mut self,
        (generation, repository, page): (u64, ProviderRepository, u32),
        cx: &mut Context<Self>,
    ) {
        let state = self.repository_pull_requests.filter().state.query_state();
        let loading = self.runtime.repository_pull_requests_page(repository, state, page);
        let work = async move { Ok((loading.await?, now_seconds()?)) };
        self.spawn_tracked(copy::JOB_LOADING_MORE_REPO_PRS, work, cx, move |view, outcome, cx| {
            let applied = outcome.and_then(|(loaded, now)| {
                view.repository_pull_requests.apply_page(generation, &loaded, now)
            });
            match applied {
                Ok(()) => {
                    view.settle_previews(cx);
                    view.announce_pull_request_notices(cx);
                    view.walk_repository_pull_request_search(cx)
                }
                Err(error) => {
                    view.repository_pull_requests.fail_page(generation);
                    view.report_operation_error(copy::REPO_PR_LOAD_MORE_FAILED, &error, cx);
                }
            }
        });
    }

    pub(crate) fn shared_issue_binding(&self) -> (Rc<[String]>, Option<Rc<str>>) {
        self.settings.shared_issue_binding()
    }

    pub(crate) fn is_linked_to_target(&self, target: &ReviewTarget) -> bool {
        self.repository_pull_requests.is_linked_to_remote(&target.connection_id, &target.remote_id)
    }

    pub(crate) fn apply_submitted_review(
        &mut self,
        number: u64,
        verdict: ReviewVerdict,
        cx: &mut Context<Self>,
    ) {
        self.repository_pull_requests.apply_review_verdict(number, verdict);
        self.pull_requests_action(RepositoryPullRequestsAction::Sync, cx);
        cx.notify();
    }

    pub(crate) fn reviewer_pool(&self, row: &PullRequestRowView) -> ReviewerPool {
        self.repository_pull_requests.reviewer_pool(row)
    }

    pub(crate) fn watch_repository(&self) -> Option<&ProviderRepository> {
        self.repository_pull_requests.repository()
    }

    pub(crate) fn watch_sync_busy(&self, repository: &ProviderRepository) -> bool {
        !self
            .repository_pull_requests
            .is_linked_to_remote(&repository.connection_id, &repository.remote_id)
            || self.repository_pull_requests.syncing()
    }

    pub(crate) fn sync_pull_requests_quietly(&mut self, cx: &mut Context<Self>) {
        if self.subview != RepositorySubview::PullRequests {
            return;
        }
        self.start_quiet_pull_request_sync(cx);
    }

    pub(crate) fn start_quiet_pull_request_sync(&mut self, cx: &mut Context<Self>) {
        if let Some(repository) = self.repository_pull_requests.begin_periodic_sync() {
            self.sync_repository_pull_requests(
                repository,
                None,
                ProviderRequestMode::Background,
                cx,
            );
        }
    }

    fn sync_repository_pull_requests(
        &mut self,
        repository: ProviderRepository,
        job: Option<&'static str>,
        mode: ProviderRequestMode,
        cx: &mut Context<Self>,
    ) {
        let (sender, progress) = tokio::sync::mpsc::unbounded_channel();
        let replayed = repository.clone();
        let syncing = self.runtime.sync_repository_pull_requests(repository, Some(sender), mode);
        self.follow_sync_progress(progress, cx);
        self.spawn_tracked(job, syncing, cx, move |view, outcome, cx| {
            let resync = view.repository_pull_requests.finish_sync();
            match outcome {
                Ok(summary) => {
                    let outcome = sync_outcome(&summary);
                    view.repository_pull_requests.record_sync(outcome.failed);
                    if job.is_some() {
                        view.replay_outbox_after_sync(replayed, &summary, cx);
                    }
                    if job.is_some() || outcome.failed {
                        view.messages.update(cx, |messages, cx| {
                            messages.push_sync_outcome(outcome.notice, outcome.skipped, cx)
                        });
                    }
                    let shown = job.is_some() && view.subview == RepositorySubview::PullRequests;
                    if outcome.reload && (shown || view.stack.awaits_landing()) {
                        view.load_repository_pull_requests(false, cx);
                    }
                }
                Err(error) => {
                    view.repository_pull_requests.record_sync(true);
                    view.report_operation_error(copy::REPO_PR_SYNC_FAILED, &error, cx);
                    if job.is_some() && view.subview == RepositorySubview::PullRequests {
                        view.load_repository_pull_requests(false, cx);
                    }
                }
            }
            if let Some(repository) = resync {
                view.sync_repository_pull_requests(
                    repository,
                    Some(copy::JOB_SYNCING_REPO_PRS),
                    ProviderRequestMode::Background,
                    cx,
                );
            }
            cx.notify();
        });
    }

    fn replay_outbox_after_sync(
        &mut self,
        repository: ProviderRepository,
        summary: &PrSyncSummary,
        cx: &mut Context<Self>,
    ) {
        let PrSyncSummary::Synced { provider_account_id, .. } = summary else {
            return;
        };
        let replaying =
            self.runtime.replay_repository_outbox(repository, provider_account_id.clone());
        self.spawn_tracked(copy::JOB_REPLAYING_OUTBOX, replaying, cx, |view, outcome, cx| {
            if let Err(error) = outcome.and_then(crate::model::replay_held) {
                view.report_operation_error(copy::OUTBOX_REPLAY_FAILED, &error, cx);
            }
            view.refresh_offline_marks(cx);
        });
    }

    fn refresh_synced_rows(&mut self, cx: &mut Context<Self>) {
        if self.subview != RepositorySubview::PullRequests {
            return;
        }
        let Some((generation, repository)) = self.repository_pull_requests.sync_refresh_target()
        else {
            return;
        };
        let state = self.repository_pull_requests.filter().state;
        let loading =
            self.runtime.repository_pull_requests_page(repository, state.query_state(), FIRST_PAGE);
        let work = async move { Ok((loading.await?, now_seconds()?)) };
        self.spawn_tracked(Option::<&'static str>::None, work, cx, move |view, outcome, cx| {
            let applied = outcome.and_then(|(page, now)| {
                view.repository_pull_requests.apply_sync_refresh(generation, &page, now)
            });
            match applied {
                Ok(()) => {
                    if view.repository_pull_requests.admits(generation) {
                        view.settle_previews(cx);
                        view.refresh_merge_options(false, cx);
                    }
                    view.announce_pull_request_notices(cx);
                }
                Err(error) => {
                    if view.repository_pull_requests.first_sync_refresh_failure(generation) {
                        view.report_operation_error(copy::REPO_PR_LOAD_FAILED, &error, cx);
                    }
                }
            }
            cx.notify();
        });
    }

    fn follow_sync_progress(
        &mut self,
        mut progress: tokio::sync::mpsc::UnboundedReceiver<SyncProgress>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(event) = progress.recv().await {
                let Some(view) = this.upgrade() else { return };
                view.update(cx, |view, cx| match event {
                    SyncProgress::PageDegraded { page_size } => {
                        let line = format!("{}{page_size}", copy::MESSAGE_SYNC_PAGE_SMALLER_RETRY);
                        view.messages.update(cx, |messages, cx| messages.push_warning(line, cx));
                    }
                    SyncProgress::PageIngested => view.refresh_synced_rows(cx),
                });
            }
        })
        .detach();
    }

    pub(super) fn pull_request_naming_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        crate::organisms::repository_pull_request_naming(
            &self.repository_pull_requests,
            &self.pull_request_naming.trap,
            &self.pull_requests_handler(cx),
        )
    }

    pub(super) fn local_pull_request_form_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let form = self.repository_pull_requests.local_form();
        if !form.is_open() {
            return None;
        }
        let data = self.repository_data()?;
        let branches: Vec<_> = data
            .branches
            .iter()
            .filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
            .map(|branch| branch.name.as_str())
            .collect();
        Some(crate::organisms::local_pull_request_modal(
            form,
            &branches,
            &self.local_pull_request_modal.focus,
            &self.local_pull_request_modal.scroll,
            &self.pull_requests_handler(cx),
        ))
    }

    fn create_local_pull_request(&mut self, cx: &mut Context<Self>) {
        let draft = match self.repository_pull_requests.local_form_mut().begin_create() {
            Ok(Some(draft)) => draft,
            Ok(None) => return,
            Err(error) => {
                self.report_operation_error(copy::REPO_PR_LOCAL_CREATE_FAILED, &error, cx);
                return;
            }
        };
        let creating = self.runtime.create_local_pull_request(self.path.clone(), draft);
        self.spawn_tracked(copy::JOB_CREATING_LOCAL_PR, creating, cx, move |view, outcome, cx| {
            view.repository_pull_requests.local_form_mut().finish_create();
            match outcome {
                Ok(()) => {
                    view.repository_pull_requests.local_form_mut().close();
                    view.load_repository_pull_requests(false, cx);
                }
                Err(error) => {
                    view.report_operation_error(copy::REPO_PR_LOCAL_CREATE_FAILED, &error, cx)
                }
            }
            cx.notify();
        });
    }

    pub(super) fn pull_request_search_focused(&self, window: &Window, cx: &App) -> bool {
        self.searches
            .get(REPO_PR_SEARCH_ID)
            .is_some_and(|search| search.state().focus_handle(cx).is_focused(window))
    }

    fn pull_requests_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pull_request_search_focused(window, cx) {
            self.list_keys.reset();
            if self.suggestion_key(event.keystroke.key.as_str(), cx) {
                cx.stop_propagation();
                cx.notify();
                return;
            }
            let query_empty = self.repository_pull_requests.filter().query.is_empty();
            match search_key(event.keystroke.key.as_str(), query_empty) {
                SearchKey::Release => window.focus(&self.pull_requests_focus, cx),
                SearchKey::Clear => {
                    self.repository_pull_requests.set_query(String::new());
                    self.walk_repository_pull_request_search(cx);
                }
                SearchKey::Ignore => {}
            }
            cx.notify();
            return;
        }
        if typing_in_field(window, cx) {
            self.list_keys.reset();
        } else {
            self.list_key(event, cx);
        }
    }

    fn reveal_pull_request_cursor(&self) {
        let model = &self.repository_pull_requests;
        let Some(cursor) = model.selected_row() else {
            return;
        };
        if let Some(index) = model.shown_rows().iter().position(|row| row.key == cursor.key) {
            let row_px = PrDensity::current().row_height_px();
            reveal_row(&self.pull_requests_scroll, index, row_px);
        }
    }

    fn suggestion_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let model = &mut self.repository_pull_requests;
        if !model.suggestions_open() {
            return false;
        }
        match key {
            KEY_DOWN => model.step_suggestion(HighlightStep::Next),
            KEY_UP => model.step_suggestion(HighlightStep::Previous),
            KEY_ENTER | KEY_TAB if model.accept_highlighted_suggestion() => {
                self.pr_suggestions_scroll.scroll_to_item(0);
                self.walk_repository_pull_request_search(cx);
                self.focus_search(REPO_PR_SEARCH_ID, cx);
            }
            _ => return false,
        }
        if let Some(index) = self.repository_pull_requests.highlighted_suggestion() {
            self.pr_suggestions_scroll.scroll_to_item(index);
        }
        true
    }

    fn list_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(key) = self.list_keys.resolve(&event.keystroke) else {
            return;
        };
        match key {
            PullRequestKey::Escape => {
                let has_query = !self.repository_pull_requests.filter().query.is_empty();
                let has_selection = self.repository_pull_requests.selected_row().is_some();
                match escape_step(has_query, has_selection) {
                    EscapeStep::ClearQuery => self.set_pull_request_query(String::new(), cx),
                    EscapeStep::ClearSelection => self.repository_pull_requests.clear_selection(),
                    EscapeStep::Leave => self.show_subview(RepositorySubview::History, cx),
                }
            }
            PullRequestKey::Open => {
                self.open_selected_review(cx);
            }
            PullRequestKey::Move(movement) => {
                if self.repository_pull_requests.select_cursor(movement).is_some() {
                    self.pr_stack = crate::model::ReviewStackNav::Pending;
                    self.reveal_pull_request_cursor();
                    load_when_settled(
                        self,
                        |view| &mut view.pr_selection_settle,
                        Self::load_selected_details,
                        cx,
                    );
                }
                self.load_outbox(cx);
            }
            PullRequestKey::FocusSearch => self.focus_surface_search(cx),
        }
        cx.notify();
    }

    pub(super) fn load_outbox(&mut self, cx: &mut Context<Self>) {
        let model = &self.repository_pull_requests;
        let Some(row) = model
            .selected_row()
            .filter(|row| model.offline().get(&row.number).is_some_and(|mark| mark.has_outbox()))
        else {
            self.outbox.clear();
            return;
        };
        let generation = self.outbox.begin(OutboxKey::of(row));
        let work = self.runtime.outbox_entries(
            row.connection_id.clone(),
            row.repository_remote_id.clone(),
            row.number,
        );
        self.spawn_tracked(None, work, cx, move |view, outcome, cx| {
            if !view.outbox.admits(generation) {
                return;
            }
            match outcome {
                Ok(entries) => view.outbox.set(&entries),
                Err(error) => view.report_operation_error(copy::OUTBOX_LOAD_FAILED, &error, cx),
            }
        });
    }

    fn outbox_intent(&mut self, intent: OutboxIntent, cx: &mut Context<Self>) {
        if let Some(operation) = self.outbox.apply(intent, cx) {
            self.resolve_outbox(operation, cx);
        }
        cx.notify();
    }

    fn resolve_outbox(&mut self, operation: PullRequestSnapshotOperation, cx: &mut Context<Self>) {
        let Some(row) = self.repository_pull_requests.selected_row() else {
            return;
        };
        let key = OutboxKey::of(row);
        if !self.outbox.holds(&key) {
            return;
        }
        let work = self.runtime.resolve_outbox(
            row.connection_id.clone(),
            row.repository_remote_id.clone(),
            operation,
        );
        self.spawn_tracked(copy::JOB_RESOLVING_OUTBOX, work, cx, |view, outcome, cx| {
            if let Err(error) = outcome {
                view.report_operation_error(copy::OUTBOX_RESOLVE_FAILED, &error, cx);
            }
            view.refresh_offline_marks(cx);
        });
    }

    fn refresh_merge_options(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(row) = self.repository_pull_requests.selected_row().cloned() else { return };
        let Some(revision) =
            self.repository_pull_requests.bar_mut().begin_merge_options(&row, force)
        else {
            return;
        };
        spawn_merge_options(
            revision,
            Ok(self.runtime.merge_options(&row)),
            self.messages.clone(),
            |view: &mut Self| view.repository_pull_requests.bar_mut(),
            cx,
        );
    }

    fn reload_conversation(&self, cx: &mut Context<Self>) {
        if let Some(row) = self.repository_pull_requests.selected_row() {
            self.load_conversation(ReviewTarget::from_row(row).repository(), row.number, cx);
        }
    }

    fn load_conversation(
        &self,
        repository: shared_errors::Result<ProviderRepository>,
        number: u64,
        cx: &mut Context<Self>,
    ) {
        spawn_conversation(
            repository.map(|repository| self.runtime.review_conversation(repository, number)),
            self.jobs.clone(),
            self.messages.clone(),
            move |view: &mut Self| view.repository_pull_requests.conversation_slot(number),
            cx,
        );
    }

    fn load_linked_issues(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.repository_pull_requests.selected_row().cloned() else { return };
        *self.repository_pull_requests.linked_issues_mut() =
            LinkedIssueKeys::of(&row, &self.settings.shared_issue_binding().0);
        let loading = self.runtime.pull_request_issues(ReviewTarget::from_row(&row));
        self.spawn_tracked(
            copy::JOB_LOADING_REVIEW_ISSUES,
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(stored) => {
                    view.repository_pull_requests.linked_issues_mut().add_stored(&row.key, stored)
                }
                Err(error) => {
                    view.report_operation_error(copy::REVIEW_ISSUES_LOAD_FAILED, &error, cx)
                }
            },
        );
    }

    fn load_selected_details(&mut self, cx: &mut Context<Self>) {
        let model = &self.repository_pull_requests;
        let selected = model.selected_row().map(|row| row.number);
        if let Some((repository, number)) = model.repository().cloned().zip(selected) {
            self.load_ci_insights(repository, number, cx);
        }
    }

    pub(super) fn load_ci_insights(
        &mut self,
        repository: ProviderRepository,
        number: u64,
        cx: &mut Context<Self>,
    ) {
        if let Some(row) = self.repository_pull_requests.selected_row() {
            let key = row.key.clone();
            self.pr_stack = crate::model::ReviewStackNav::Pending;
            crate::views::conversation::spawn_review_stack(
                Ok(self.runtime.clone()),
                row,
                self.jobs.clone(),
                self.messages.clone(),
                move |view: &mut Self| {
                    (view.repository_pull_requests.selected_row().is_some_and(|row| row.key == key))
                        .then_some(&mut view.pr_stack)
                },
                cx,
            );
        }
        self.refresh_merge_options(false, cx);
        self.load_conversation(Ok(repository.clone()), number, cx);
        self.load_linked_issues(cx);
        let loading = self.runtime.repository_ci_insights(repository, number);
        spawn_ci_insights(
            self.jobs.clone(),
            self.messages.clone(),
            loading,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(body) => view.repository_pull_requests.apply_ci(number, body),
                Err(error) => {
                    view.repository_pull_requests.fail_ci(number);
                    view.report_operation_error(copy::REPO_PR_CI_FAILED, &error, cx);
                }
            },
        );
    }

    pub(super) fn pull_requests_panel(&self, cx: &mut Context<Self>) -> Div {
        let model = &self.repository_pull_requests;
        let now_seconds = epoch_seconds(SystemTime::now());
        let handler = self.pull_requests_handler(cx);
        let links = self.title_links(&cx.entity());
        repository_pull_requests_panel(
            &RepositoryPullRequestsView {
                repository: self.repository_data(),
                body: model.body(),
                syncing: model.syncing() || model.confirming(),
                selected: model.selected_row().map(|row| row.key.as_str()),
                marked: model.marked(),
                stacks: model.stacks(),
                filter: model.filter(),
                shown: model.shown_rows(),
                density: PrDensity::current(),
                scroll: &self.pull_requests_scroll,
                now_seconds,
                offline: model.offline(),
                links: Some(&links),
            },
            repository_pull_request_header(
                RepositoryHeaderInputs {
                    model,
                    search: pr_query_box(
                        self.search_field(REPO_PR_SEARCH_ID),
                        QueryBoxProps {
                            suggestions: model.suggestions(),
                            suggestions_open: model.suggestions_open(),
                            highlighted: model.highlighted_suggestion(),
                            scroll: &self.pr_suggestions_scroll,
                            hint: model.filter().parsed.hint(&model.filter().query),
                        },
                        QueryBoxActions {
                            pick: RepositoryPullRequestsAction::PickSuggestion,
                            dismiss: RepositoryPullRequestsAction::CloseSuggestions,
                            replace: |span, original, fix| {
                                RepositoryPullRequestsAction::ReplaceToken { span, original, fix }
                            },
                        },
                        &handler,
                    ),
                    filter_input: self.search_field(REPO_PR_FACET_FILTER_ID),
                    now_seconds,
                },
                &handler,
            ),
            &handler,
        )
        .track_focus(&self.pull_requests_focus)
        .key_context(PULL_REQUESTS_LIST_CONTEXT)
        .on_action(cx.listener(|this, _: &PullRequestApprove, _, cx| {
            this.pull_request_bar_action(
                PullRequestBarAction::OpenVerdict(ReviewVerdict::Approve),
                cx,
            )
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                window.focus(&this.pull_requests_focus, cx)
            }),
        )
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            this.pull_requests_key(event, window, cx);
            if event.keystroke.key == KEY_ESCAPE {
                cx.stop_propagation();
            }
        }))
    }

    fn open_selected_review(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.repository_pull_requests.selected_review_target() {
            cx.emit(RepositoryEvent::OpenReview(target));
        }
    }

    pub(super) fn pull_request_bar_action(
        &mut self,
        action: PullRequestBarAction,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.repository_pull_requests.selected_row().cloned() else {
            return;
        };
        if action == PullRequestBarAction::OpenChecks {
            if let Some(target) = self.repository_pull_requests.selected_review_target() {
                cx.emit(RepositoryEvent::OpenChecks(target));
            }
            return;
        }
        let local_open = true;
        match self.repository_pull_requests.bar_mut().apply(action, &row, local_open) {
            PullRequestBarEffect::None => {}
            PullRequestBarEffect::OpenReview(_) => self.open_selected_review(cx),
            PullRequestBarEffect::OpenInBrowser(target) => self.open_review_in_browser(target, cx),
            PullRequestBarEffect::StartStack(seed) => self.start_stack(seed, cx),
            PullRequestBarEffect::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
            PullRequestBarEffect::Run(command) => self.run_pull_request_command(command, cx),
            PullRequestBarEffect::SearchReviewers(query) => {
                let pool = self.repository_pull_requests.reviewer_pool(&row);
                let revision = self.repository_pull_requests.bar_mut().begin_reviewer_search(pool);
                let runtime = self.runtime.clone();
                spawn_reviewer_search(
                    revision,
                    move || Ok(runtime.reviewer_candidates(&row, query)),
                    self.messages.clone(),
                    |view: &mut Self| view.repository_pull_requests.bar_mut(),
                    Self::pull_request_bar_action,
                    cx,
                );
            }
            PullRequestBarEffect::CountDrafts(revision, command) => spawn_sent_drafts(
                revision,
                *command,
                &self.runtime,
                self.messages.clone(),
                |view: &mut Self| view.repository_pull_requests.bar_mut(),
                cx,
            ),
            PullRequestBarEffect::Refused(reason) => {
                self.messages.update(cx, |messages, cx| messages.push_warning(reason, cx))
            }
            PullRequestBarEffect::Failed(error) => {
                push_failure(&self.messages, copy::PR_ACTION_FAILED_TO_START, &error, cx)
            }
        }
        cx.notify();
    }

    fn run_pull_request_command(&mut self, command: PullRequestCommand, cx: &mut Context<Self>) {
        let is_checkout = matches!(&command, PullRequestCommand::Checkout(_));
        if let PullRequestCommand::Action(request) = &command
            && matches!(request.action, ProviderPullRequestAction::Dequeue)
            && self.stack.stop_landing_of(request.number)
        {
            self.announce(copy::STACK_LANDING_STOPPED_BY_DEQUEUE, cx);
        }
        let posted_comment = command.posted_comment();
        match pull_request_command_work(&self.runtime, Some(&self.path), command.clone()) {
            Ok(work) => spawn_pull_request_command(
                &command,
                work,
                (self.jobs.clone(), self.messages.clone()),
                |view: &mut Self| view.repository_pull_requests.bar_mut(),
                move |view: &mut Self, error: &Error, cx: &mut Context<Self>| {
                    if is_checkout && head_moved(error) {
                        view.reload_repository_pull_requests(cx);
                    }
                    is_checkout && view.switch_blocked(None, error, cx)
                },
                move |view: &mut Self, delivered, cx| {
                    let bar = view.repository_pull_requests.bar_mut();
                    let posted = bar.finish(delivered, posted_comment.as_ref());
                    view.refresh_merge_options(true, cx);
                    if delivered {
                        view.reload_repository_pull_requests(cx);
                    }
                    if posted {
                        view.reload_conversation(cx);
                    }
                },
                cx,
            ),
            Err(error) => {
                let posted_comment = command.posted_comment();
                self.repository_pull_requests.bar_mut().finish(false, posted_comment.as_ref());
                push_failure(&self.messages, command.failure_summary(), &error, cx);
            }
        }
    }

    pub(super) fn pull_request_detail_surface(&self, cx: &mut Context<Self>) -> Div {
        pull_request_detail_pane(
            self.pull_request_detail.width(),
            self.pull_request_detail_body(DetailPlacement::Pane, cx),
        )
    }

    pub(super) fn pull_request_detail_body(
        &self,
        placement: DetailPlacement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let on_outbox: ActionHandler<OutboxIntent> =
            Rc::new(move |intent, cx| entity.update(cx, |view, cx| view.outbox_intent(intent, cx)));
        let model = &self.repository_pull_requests;
        let (preview, comparison) =
            self.preview_host.read(cx).panels(model.selected_row().map(|row| row.number));
        let links = self.title_links(&cx.entity());
        let on_edit_text = model.selected_row().and_then(|row| {
            let target = TextTarget {
                repository: ReviewTarget::from_row(row).repository().ok()?,
                number: row.number,
            };
            let access = |view: &Self| view.runtime.pull_request_text_access();
            Some(edit_text_click(access, target, cx))
        });
        match model.selected_row() {
            Some(row) => pull_request_detail(
                &PullRequestDetail {
                    placement,
                    stack: &self.pr_stack,
                    row,
                    ci: model.ci(),
                    preview_unavailable: Some(copy::REVIEW_PREVIEW_TARGET_MISSING),
                    preview: preview.as_ref(),
                    comparison: comparison.as_ref(),
                    conversation: model.conversation(),
                    issues: model.linked_issues().keys_of(row),
                    on_issue: Some(&links.on_open),
                    links: Some(&links),
                    on_edit_text: on_edit_text.as_ref(),
                    bar: model.bar().view_for(row, true),
                    confirmation: model.bar().confirmation(row),
                    outbox: Some(OutboxConflicts {
                        views: self.outbox.views(),
                        on_action: &on_outbox,
                    }),
                },
                &self.pull_requests_handler(cx),
            ),
            None => pull_request_detail_empty(),
        }
    }

    fn pull_requests_handler(&self, cx: &mut Context<Self>) -> RepositoryPullRequestsHandler {
        Self::bind(&cx.entity(), Self::pull_requests_action)
    }
}

fn head_moved(error: &Error) -> bool {
    matches!(error, Error::Validation { reason } if reason == PULL_REQUEST_HEAD_MOVED)
}
