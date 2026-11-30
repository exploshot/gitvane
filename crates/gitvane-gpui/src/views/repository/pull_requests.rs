use std::rc::Rc;
use std::time::SystemTime;

use gpui::{
    App, AsyncApp, ClipboardItem, Context, Div, Focusable, InteractiveElement, KeyDownEvent,
    MouseButton, MouseDownEvent, WeakEntity, Window,
};
use shared_types::provider::ProviderRepository;
use shared_types::{BranchRef, CiInsights, RefKind};

use super::{RepositoryEvent, RepositoryView};
use crate::atoms::{SearchKey, search_key, typing_in_field};
use crate::copy;
use crate::element_ids::{KEY_ESCAPE, REPO_PR_SEARCH_ID};
use crate::jobs::{JobOutcome, retry_superseded, track, track_classified};
use crate::messages::MessageSeverity;
use crate::model::times::epoch_seconds;
use crate::model::{
    CardMove, EscapeStep, PreviewAction, PullRequestBarAction, PullRequestBarEffect,
    PullRequestCommand, PullRequestKey, RepositoryPullRequestsAction, RepositoryPullRequestsBody,
    RepositorySettingsTab, RepositorySubview, ci_unavailable_line, escape_step, sync_outcome,
};
use crate::organisms::{
    PullRequestDetail, RepositoryPullRequestsHandler, RepositoryPullRequestsView,
    pull_request_detail, pull_request_detail_empty, pull_request_detail_pane,
    repository_pull_requests_panel,
};
use crate::pull_requests::now_seconds;
use crate::views::{pull_request_command_work, spawn_pull_request_command};

fn ci_job_outcome(insights: &CiInsights) -> JobOutcome {
    match insights {
        CiInsights::Ready(_) => JobOutcome::Finished,
        CiInsights::Unavailable { reason } => JobOutcome::Unavailable(ci_unavailable_line(*reason)),
    }
}

impl RepositoryView {
    pub(super) fn pull_requests_action(
        &mut self,
        action: RepositoryPullRequestsAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            RepositoryPullRequestsAction::Refresh => self.load_repository_pull_requests(true, cx),
            RepositoryPullRequestsAction::Sync => {
                if let Some(repository) = self.repository_pull_requests.begin_sync() {
                    self.sync_repository_pull_requests(repository, cx);
                }
            }
            RepositoryPullRequestsAction::LoadMore => self.load_more_repository_pull_requests(cx),
            RepositoryPullRequestsAction::Select(number) => {
                if let Some((repository, number)) = self.repository_pull_requests.select(number) {
                    self.load_ci_insights(repository, number, cx);
                }
            }
            RepositoryPullRequestsAction::Preview(action) => self.preview_action(action, cx),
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
                }
            }
            RepositoryPullRequestsAction::CycleSort => self.repository_pull_requests.cycle_sort(),
            RepositoryPullRequestsAction::CreateLocal => self.create_local_pull_request(cx),
            RepositoryPullRequestsAction::CancelLocal => {
                self.repository_pull_requests.local_form_mut().clear();
            }
            RepositoryPullRequestsAction::SetLocalMenu(menu) => {
                self.repository_pull_requests.local_form_mut().set_menu(menu);
            }
            RepositoryPullRequestsAction::PickLocal(field, branch) => {
                self.repository_pull_requests.local_form_mut().pick(field, branch);
            }
            RepositoryPullRequestsAction::Bar(action) => self.pull_request_bar_action(action, cx),
            RepositoryPullRequestsAction::OpenLocal(id) => self.open_local_review(id, cx),
        }
        cx.notify();
    }

    pub fn pull_requests_body(&self) -> Option<&RepositoryPullRequestsBody> {
        self.repository_pull_requests.body()
    }

    pub fn provider_accounts_changed(&mut self, cx: &mut Context<Self>) {
        if self.subview == RepositorySubview::PullRequests {
            self.load_repository_pull_requests(true, cx);
        } else {
            self.repository_pull_requests.clear();
        }
        if self.settings.tab() == Some(RepositorySettingsTab::Integrations) {
            self.load_integrations(cx);
        }
        cx.notify();
    }

    pub(super) fn load_repository_pull_requests(
        &mut self,
        auto_sync: bool,
        cx: &mut Context<Self>,
    ) {
        let generation = self.repository_pull_requests.begin_load();
        self.spawn_repository_pull_requests_load(generation, auto_sync, cx);
    }

    pub(super) fn reload_repository_pull_requests(&mut self, cx: &mut Context<Self>) {
        let generation = self.repository_pull_requests.begin_reload();
        self.spawn_repository_pull_requests_load(generation, false, cx);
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
        let loading = retry_superseded(move || {
            runtime.repository_pull_requests(path.clone(), state.query_state())
        });
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(
                &jobs,
                &messages,
                copy::JOB_LOADING_REPO_PRS,
                async move { Ok((loading.await?, now_seconds()?)) },
                cx,
            )
            .await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    let applied = outcome.and_then(|(loaded, now)| {
                        view.repository_pull_requests.apply_loaded(generation, &loaded, now)
                    });
                    match applied {
                        Err(error) => {
                            view.repository_pull_requests.preview_mut().take_requested();
                            if view.repository_pull_requests.fail_load(generation) {
                                view.report_operation_error(copy::REPO_PR_LOAD_FAILED, &error, cx);
                            }
                        }
                        Ok(()) => {
                            view.sync_context_review(cx);
                            view.start_requested_preview(cx);
                            if auto_sync
                                && view.subview == RepositorySubview::PullRequests
                                && let Some(repository) =
                                    view.repository_pull_requests.begin_auto_sync()
                            {
                                view.sync_repository_pull_requests(repository, cx);
                            }
                            view.walk_repository_pull_request_search(cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn open_preview(&mut self, number: u64, cx: &mut Context<Self>) {
        let loaded = self.subview == RepositorySubview::PullRequests;
        self.repository_pull_requests.preview_mut().request(number);
        self.show_subview(RepositorySubview::PullRequests, cx);
        if loaded {
            self.start_requested_preview(cx);
        }
    }

    fn start_requested_preview(&mut self, cx: &mut Context<Self>) {
        let model = self.repository_pull_requests.preview_mut();
        let Some(number) = model.take_requested() else {
            return;
        };
        if model.has_target(number) {
            self.preview_action(PreviewAction::Open(number), cx);
        } else {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::REVIEW_PREVIEW_TARGET_MISSING, None, cx)
            });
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

    fn load_more_repository_pull_requests(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.repository_pull_requests.begin_load_more() {
            self.spawn_repository_pull_requests_page(next, cx);
        }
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
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(
                &jobs,
                &messages,
                copy::JOB_LOADING_MORE_REPO_PRS,
                async move { Ok((loading.await?, now_seconds()?)) },
                cx,
            )
            .await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    let applied = outcome.and_then(|(loaded, now)| {
                        view.repository_pull_requests.apply_page(generation, &loaded, now)
                    });
                    match applied {
                        Ok(()) => view.walk_repository_pull_request_search(cx),
                        Err(error) => {
                            view.repository_pull_requests.fail_page(generation);
                            view.report_operation_error(copy::REPO_PR_LOAD_MORE_FAILED, &error, cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn sync_repository_pull_requests(
        &mut self,
        repository: ProviderRepository,
        cx: &mut Context<Self>,
    ) {
        let syncing = self.runtime.sync_repository_pull_requests(repository);
        self.spawn_tracked(copy::JOB_SYNCING_REPO_PRS, syncing, cx, move |view, outcome, cx| {
            let resync = view.repository_pull_requests.finish_sync();
            match outcome {
                Ok(summary) => {
                    let outcome = sync_outcome(&summary);
                    view.repository_pull_requests.record_sync(outcome.failed);
                    if let Some(line) = outcome.notice {
                        view.messages.update(cx, |messages, cx| {
                            messages.push_severity(MessageSeverity::Warning, line, None, None, cx)
                        });
                    }
                    view.messages.update(cx, |messages, cx| {
                        messages.push_skipped_pull_requests(outcome.skipped, cx)
                    });
                    if outcome.reload && view.subview == RepositorySubview::PullRequests {
                        view.load_repository_pull_requests(false, cx);
                    }
                }
                Err(error) => {
                    view.repository_pull_requests.record_sync(true);
                    view.report_operation_error(copy::REPO_PR_SYNC_FAILED, &error, cx)
                }
            }
            if let Some(repository) = resync {
                view.sync_repository_pull_requests(repository, cx);
            }
            cx.notify();
        });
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
                    view.repository_pull_requests.local_form_mut().clear();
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
        if !typing_in_field(window, cx) {
            self.list_key(event, cx);
        }
    }

    fn list_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(key) = PullRequestKey::of(&event.keystroke) else {
            return;
        };
        match key {
            PullRequestKey::Escape
                if self.repository_pull_requests.local_form().menu().is_some() =>
            {
                self.repository_pull_requests.local_form_mut().set_menu(None);
            }
            PullRequestKey::Escape => {
                let has_query = !self.repository_pull_requests.filter().query.is_empty();
                let has_selection = self.repository_pull_requests.selected_row().is_some();
                match escape_step(has_query, has_selection) {
                    EscapeStep::ClearQuery => {
                        self.repository_pull_requests.set_query(String::new());
                        self.walk_repository_pull_request_search(cx);
                    }
                    EscapeStep::ClearSelection => self.repository_pull_requests.clear_selection(),
                    EscapeStep::Leave => self.show_history(cx),
                }
            }
            PullRequestKey::Open => {
                if let Some(target) = self.repository_pull_requests.selected_review_target() {
                    cx.emit(RepositoryEvent::OpenReview(target));
                }
            }
            PullRequestKey::Move(movement) => {
                let forward = movement == CardMove::Next;
                if let Some((repository, number)) =
                    self.repository_pull_requests.select_adjacent(forward)
                {
                    self.load_ci_insights(repository, number, cx);
                }
            }
            PullRequestKey::FocusSearch => self.focus_search(REPO_PR_SEARCH_ID, cx),
        }
        cx.notify();
    }

    fn load_ci_insights(
        &mut self,
        repository: ProviderRepository,
        number: u64,
        cx: &mut Context<Self>,
    ) {
        let loading = self.runtime.repository_ci_insights(repository, number);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track_classified(
                &jobs,
                &messages,
                copy::JOB_LOADING_CI_INSIGHTS,
                loading,
                ci_job_outcome,
                cx,
            )
            .await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok(insights) => view.repository_pull_requests.apply_ci(number, &insights),
                        Err(error) => {
                            view.repository_pull_requests.fail_ci(number);
                            view.report_operation_error(copy::REPO_PR_CI_FAILED, &error, cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn pull_requests_panel(
        &self,
        branches: &[BranchRef],
        cx: &mut Context<Self>,
    ) -> Div {
        let model = &self.repository_pull_requests;
        let now_seconds = epoch_seconds(SystemTime::now());
        repository_pull_requests_panel(
            &RepositoryPullRequestsView {
                body: model.body(),
                syncing: model.syncing(),
                selected: model.selected_row().map(|row| row.key.as_str()),
                local_form: model.local_form(),
                filter: model.filter(),
                scroll: &self.pull_requests_scroll,
                now_seconds,
                branches: branches
                    .iter()
                    .filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
                    .map(|branch| branch.name.as_str())
                    .collect(),
            },
            self.search_field(REPO_PR_SEARCH_ID),
            &self.pull_requests_handler(cx),
        )
        .track_focus(&self.pull_requests_focus)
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

    fn pull_request_bar_action(&mut self, action: PullRequestBarAction, cx: &mut Context<Self>) {
        let Some(row) = self.repository_pull_requests.selected_row().cloned() else {
            return;
        };
        let local_open = true;
        match self.repository_pull_requests.bar_mut().apply(action, &row, local_open) {
            PullRequestBarEffect::None => {}
            PullRequestBarEffect::OpenReview(target) => {
                cx.emit(RepositoryEvent::OpenReview(target))
            }
            PullRequestBarEffect::OpenInBrowser(target) => self.open_review_in_browser(target, cx),
            PullRequestBarEffect::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
            PullRequestBarEffect::Run(command) => self.run_pull_request_command(command, cx),
            PullRequestBarEffect::Refused(reason) => self.messages.update(cx, |messages, cx| {
                messages.push_severity(MessageSeverity::Warning, reason, None, None, cx)
            }),
            PullRequestBarEffect::Failed(error) => self.messages.update(cx, |messages, cx| {
                messages.push_error(copy::PR_ACTION_FAILED_TO_START, &error, cx)
            }),
        }
        cx.notify();
    }

    fn run_pull_request_command(&mut self, command: PullRequestCommand, cx: &mut Context<Self>) {
        match pull_request_command_work(&self.runtime, Some(&self.path), command.clone()) {
            Ok(work) => spawn_pull_request_command(
                &command,
                work,
                self.jobs.clone(),
                self.messages.clone(),
                |view: &mut Self, succeeded, cx| {
                    view.repository_pull_requests.bar_mut().finish();
                    if succeeded {
                        view.load_repository_pull_requests(true, cx);
                    }
                },
                cx,
            ),
            Err(error) => {
                self.repository_pull_requests.bar_mut().finish();
                self.messages.update(cx, |messages, cx| {
                    messages.push_error(command.failure_summary(), &error, cx)
                });
            }
        }
    }

    pub(super) fn pull_request_detail_surface(&self, cx: &mut Context<Self>) -> Div {
        let model = &self.repository_pull_requests;
        let preview = model.preview_panel();
        let body = match model.selected_row() {
            Some(row) => pull_request_detail(
                &PullRequestDetail {
                    row,
                    ci: model.ci(),
                    preview: preview.as_ref(),
                    bar: model.bar().view(true),
                    confirmation: model.bar().confirmation(row),
                },
                &self.pull_requests_handler(cx),
            ),
            None => pull_request_detail_empty(),
        };
        pull_request_detail_pane(self.pull_request_detail.width(), body)
    }

    fn pull_requests_handler(&self, cx: &mut Context<Self>) -> RepositoryPullRequestsHandler {
        let entity = cx.entity();
        Rc::new(move |action: RepositoryPullRequestsAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.pull_requests_action(action, cx))
        })
    }
}
