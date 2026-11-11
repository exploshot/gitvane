use std::rc::Rc;

use gpui::{
    App, AsyncApp, Context, Div, InteractiveElement, KeyDownEvent, MouseButton, MouseDownEvent,
    WeakEntity,
};
use shared_types::provider::ProviderRepository;

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::element_ids::KEY_ESCAPE;
use crate::jobs::track;
use crate::messages::MessageSeverity;
use crate::model::{RepositoryPullRequestsAction, sync_outcome};
use crate::organisms::{
    RepositoryPullRequestsHandler, RepositoryPullRequestsView, repository_pull_requests_panel,
    repository_pull_requests_toolbar,
};
use crate::pull_requests::now_seconds;

impl RepositoryView {
    pub(super) fn pull_requests_action(
        &mut self,
        action: RepositoryPullRequestsAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            RepositoryPullRequestsAction::Open | RepositoryPullRequestsAction::Refresh => {
                self.close_panels();
                self.repository_pull_requests.open();
                self.load_repository_pull_requests(cx);
            }
            RepositoryPullRequestsAction::Close => self.repository_pull_requests.close(),
            RepositoryPullRequestsAction::Sync => {
                if let Some(repository) = self.repository_pull_requests.begin_sync() {
                    self.sync_repository_pull_requests(repository, cx);
                }
            }
            RepositoryPullRequestsAction::Select(number) => {
                if let Some((repository, number)) = self.repository_pull_requests.select(number) {
                    self.load_ci_insights(repository, number, cx);
                }
            }
            RepositoryPullRequestsAction::RefreshCi => {
                if let Some((repository, number)) = self.repository_pull_requests.refresh_ci() {
                    self.load_ci_insights(repository, number, cx);
                }
            }
        }
        cx.notify();
    }

    fn load_repository_pull_requests(&mut self, cx: &mut Context<Self>) {
        let generation = self.repository_pull_requests.begin_load();
        let loading = self.runtime.repository_pull_requests(self.path.clone());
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
                    if let Err(error) = applied {
                        view.repository_pull_requests.fail_load(generation);
                        view.report_operation_error(copy::REPO_PR_LOAD_FAILED, &error, cx);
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
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_SYNCING_REPO_PRS, syncing, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.repository_pull_requests.finish_sync();
                    match outcome {
                        Ok(summary) => {
                            let outcome = sync_outcome(&summary);
                            if let Some(line) = outcome.notice {
                                view.messages.update(cx, |messages, cx| {
                                    messages.push_severity(
                                        MessageSeverity::Warning,
                                        line,
                                        None,
                                        None,
                                        cx,
                                    )
                                });
                            }
                            if outcome.reload {
                                view.load_repository_pull_requests(cx);
                            }
                        }
                        Err(error) => {
                            view.report_operation_error(copy::REPO_PR_SYNC_FAILED, &error, cx)
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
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
            let outcome = track(
                &jobs,
                &messages,
                copy::JOB_LOADING_CI_INSIGHTS,
                async move { Ok((loading.await?, now_seconds()?)) },
                cx,
            )
            .await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match outcome {
                        Ok((insights, now)) => {
                            view.repository_pull_requests.apply_ci(number, &insights, now)
                        }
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

    pub(super) fn pull_requests_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let enabled = matches!(self.state, RepositoryState::Ready(_));
        repository_pull_requests_toolbar(enabled, &self.pull_requests_handler(cx))
    }

    pub(super) fn pull_requests_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.repository_pull_requests.is_open()
            || !matches!(self.state, RepositoryState::Ready(_))
        {
            return None;
        }
        let model = &self.repository_pull_requests;
        Some(
            repository_pull_requests_panel(
                &RepositoryPullRequestsView {
                    body: model.body(),
                    syncing: model.syncing(),
                    selected: model.selected(),
                    ci: model.ci(),
                },
                &self.pull_requests_handler(cx),
            )
            .track_focus(&self.pull_requests_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.pull_requests_focus, cx)
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_ESCAPE {
                    this.repository_pull_requests.close();
                    cx.notify();
                }
            })),
        )
    }

    fn pull_requests_handler(&self, cx: &mut Context<Self>) -> RepositoryPullRequestsHandler {
        let entity = cx.entity();
        Rc::new(move |action: RepositoryPullRequestsAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.pull_requests_action(action, cx))
        })
    }
}
