use std::rc::Rc;
use std::sync::Arc;

use gitvane_core::dashboard_pull_requests::{DashboardPullRequestFilter, DashboardPullRequests};
use gitvane_core::pr_fact_refresh::{PrFactRefreshEvent, PrFactRefreshOutcome};
use gpui::prelude::*;
use gpui::{AsyncApp, ClickEvent, Context, Entity, IntoElement, Render, WeakEntity, Window, div};
use shared_errors::Result;
use tokio::sync::mpsc::unbounded_channel;

use crate::atoms::ClickHandler;
use crate::ci_insights::CiInsightsRuntime;
use crate::copy;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, MessageKey, MessageKind, deliver_from_task};
use crate::model::{
    CiAction, CiInsightsModel, CiTarget, PullRequestCardState, PullRequestRowView, is_browsable,
};
use crate::organisms::{
    CiInsightsHandler, PullRequestCardHandlers, ci_insights_panel, pull_request_card,
};
use crate::pull_requests::{PullRequestRuntime, now_seconds};

struct CiAttachment {
    runtime: Arc<CiInsightsRuntime>,
    jobs: Entity<BackgroundJobs>,
}

pub struct PullRequestPanel {
    runtime: Arc<PullRequestRuntime>,
    messages: Entity<MessageCentre>,
    pull_requests: Option<DashboardPullRequests>,
    now_seconds: i64,
    filter: DashboardPullRequestFilter,
    state: PullRequestCardState,
    syncing: bool,
    generation: u64,
    sweep_pending: bool,
    ci_insights: CiInsightsModel,
    ci_attachment: Option<CiAttachment>,
}

impl PullRequestPanel {
    pub fn new(
        runtime: Arc<PullRequestRuntime>,
        messages: Entity<MessageCentre>,
        cx: &mut Context<Self>,
    ) -> Self {
        let panel = Self {
            runtime: Arc::clone(&runtime),
            messages: messages.clone(),
            pull_requests: None,
            now_seconds: 0,
            filter: DashboardPullRequestFilter::default(),
            state: PullRequestCardState::Loading,
            syncing: false,
            generation: 0,
            sweep_pending: false,
            ci_insights: CiInsightsModel::default(),
            ci_attachment: None,
        };
        let restoring = runtime.restore();
        let initial_messages = messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Err(error) = restoring.await {
                deliver_from_task(
                    &initial_messages,
                    copy::PR_RESTORE_FAILED,
                    Some(error.to_string()),
                    cx,
                );
            }
            if let Some(panel) = this.upgrade() {
                panel.update(cx, |panel, cx| panel.reload(true, cx));
            }
        })
        .detach();
        let mut changes = runtime.changes();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while changes.changed().await.is_ok() {
                match this.upgrade() {
                    Some(panel) => panel.update(cx, |panel, cx| panel.reload(false, cx)),
                    None => break,
                }
            }
        })
        .detach();
        let refreshes = runtime.refreshes();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let Some(event) = refreshes.lock().await.recv().await else {
                    break;
                };
                match this.upgrade() {
                    Some(panel) => panel.update(cx, |panel, cx| panel.on_fact_refresh(event, cx)),
                    None => break,
                }
            }
        })
        .detach();
        let (failures, mut failed) = unbounded_channel();
        runtime.start_polling(failures);
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(error) = failed.recv().await {
                deliver_from_task(&messages, copy::PR_POLL_FAILED, Some(error.to_string()), cx);
            }
        })
        .detach();
        panel
    }

    pub fn with_ci_insights(
        mut self,
        runtime: Arc<CiInsightsRuntime>,
        jobs: Entity<BackgroundJobs>,
    ) -> Self {
        self.ci_attachment = Some(CiAttachment { runtime, jobs });
        self
    }

    fn open_ci_insights(&mut self, target: CiTarget, cx: &mut Context<Self>) {
        let generation = self.ci_insights.open(target.clone());
        self.load_ci_insights(generation, target, cx);
    }

    fn refresh_ci_insights(&mut self, cx: &mut Context<Self>) {
        if self.ci_insights.is_loading() {
            return;
        }
        if let Some((generation, target)) = self.ci_insights.refresh() {
            self.load_ci_insights(generation, target, cx);
        }
    }

    fn ci_action(&mut self, action: CiAction, cx: &mut Context<Self>) {
        match action {
            CiAction::Refresh => self.refresh_ci_insights(cx),
            CiAction::Close => {
                self.ci_insights.close();
                cx.notify();
            }
        }
    }

    fn load_ci_insights(&mut self, generation: u64, target: CiTarget, cx: &mut Context<Self>) {
        cx.notify();
        let Some(attachment) = &self.ci_attachment else {
            return;
        };
        let reading = attachment.runtime.collect(target);
        let jobs = attachment.jobs.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, copy::JOB_LOADING_CI, reading, cx).await;
            if let Some(panel) = this.upgrade() {
                panel.update(cx, |panel, cx| panel.finish_ci_insights(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn finish_ci_insights(
        &mut self,
        generation: u64,
        outcome: Result<shared_types::repository_insights::CiInsights>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(insights) => {
                self.ci_insights.apply(generation, insights);
            }
            Err(error) => {
                if self.ci_insights.fail(generation) {
                    self.messages.update(cx, |messages, cx| {
                        messages.push(copy::CI_FAILED, Some(error.to_string()), cx)
                    });
                }
            }
        }
        cx.notify();
    }

    fn rebuild(&mut self) {
        if let Some(pull_requests) = &self.pull_requests {
            self.state = PullRequestCardState::from_pull_requests(
                pull_requests,
                self.filter,
                self.now_seconds,
            );
        }
    }

    fn set_filter(&mut self, filter: DashboardPullRequestFilter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.rebuild();
        cx.notify();
    }

    fn on_fact_refresh(&mut self, event: PrFactRefreshEvent, cx: &mut Context<Self>) {
        let account = event.provider_account_id;
        let (kind, code, summary) = match event.outcome {
            PrFactRefreshOutcome::Succeeded => {
                self.messages.update(cx, |messages, cx| messages.dismiss_group(&account, cx));
                self.reload(false, cx);
                return;
            }
            PrFactRefreshOutcome::SyncFailed { error_code } => {
                (MessageKind::SyncFailed, error_code, copy::PR_SYNC_FAILED)
            }
            PrFactRefreshOutcome::TargetListingFailed => {
                (MessageKind::TargetListingFailed, None, copy::PR_TARGET_LISTING_FAILED)
            }
        };
        let detail = match &code {
            Some(code) => format!("{account}: {code}"),
            None => account.clone(),
        };
        let key = MessageKey { group: account, kind, code };
        self.messages
            .update(cx, |messages, cx| messages.push_keyed(key, summary, Some(detail), cx));
    }

    fn reload(&mut self, sweep_when_needed: bool, cx: &mut Context<Self>) {
        self.generation += 1;
        self.sweep_pending |= sweep_when_needed;
        let generation = self.generation;
        let loading = self.runtime.load();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await.and_then(|loaded| Ok((loaded, now_seconds()?)));
            let Some(panel) = this.upgrade() else {
                return;
            };
            let needs_sweep =
                panel.update(cx, |panel, cx| panel.finish_reload(generation, outcome, cx));
            if needs_sweep {
                panel.update(cx, |panel, cx| panel.sweep(cx));
            }
        })
        .detach();
    }

    fn finish_reload(
        &mut self,
        generation: u64,
        outcome: Result<(DashboardPullRequests, i64)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        let sweep_requested = std::mem::take(&mut self.sweep_pending);
        match outcome {
            Ok((loaded, now)) => {
                let needs_sweep = sweep_requested && loaded.needs_initial_sweep;
                self.apply(loaded, now, cx);
                needs_sweep
            }
            Err(error) => {
                self.messages.update(cx, |messages, cx| {
                    messages.push(copy::PR_LOAD_FAILED, Some(error.to_string()), cx)
                });
                self.mark_unavailable(cx);
                false
            }
        }
    }

    fn apply(&mut self, loaded: DashboardPullRequests, now: i64, cx: &mut Context<Self>) {
        self.pull_requests = Some(loaded);
        self.now_seconds = now;
        self.rebuild();
        cx.notify();
    }

    fn mark_unavailable(&mut self, cx: &mut Context<Self>) {
        if self.pull_requests.is_none() {
            self.state = PullRequestCardState::Unavailable;
        }
        cx.notify();
    }

    fn sweep(&mut self, cx: &mut Context<Self>) {
        if self.syncing {
            return;
        }
        self.syncing = true;
        cx.notify();
        let sweeping = self.runtime.sweep();
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = sweeping.await;
            if let Err(error) = &outcome {
                deliver_from_task(&messages, copy::PR_SYNC_FAILED, Some(error.to_string()), cx);
            }
            if let Some(panel) = this.upgrade() {
                panel.update(cx, |panel, cx| {
                    panel.syncing = false;
                    panel.reload(false, cx);
                });
            }
        })
        .detach();
    }

    fn open_row(&mut self, row: &PullRequestRowView, cx: &mut Context<Self>) {
        match &row.web_url {
            Some(url) if is_browsable(url) => cx.open_url(url),
            _ => self.messages.update(cx, |messages, cx| {
                messages.push(copy::PR_OPEN_FAILED, Some(row.title.clone()), cx)
            }),
        }
    }
}

impl Render for PullRequestPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_filter = |filter: DashboardPullRequestFilter| -> ClickHandler {
            Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_filter(filter, cx)))
        };
        let on_row = |row: &PullRequestRowView| -> ClickHandler {
            let row = row.clone();
            Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_row(&row, cx)))
        };
        let on_trends = |row: &PullRequestRowView| -> ClickHandler {
            let target = row.ci_target.clone();
            Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.open_ci_insights(target.clone(), cx)
            }))
        };
        let ci_handler: CiInsightsHandler = {
            let panel = cx.entity().downgrade();
            Rc::new(move |action, cx| {
                if let Some(panel) = panel.upgrade() {
                    panel.update(cx, |panel, cx| panel.ci_action(action, cx));
                }
            })
        };
        let handlers = PullRequestCardHandlers {
            on_filter: &on_filter,
            on_sync: Box::new(cx.listener(|this, _: &ClickEvent, _, cx| this.sweep(cx))),
            on_row: &on_row,
            on_trends: self.ci_attachment.as_ref().map(|_| &on_trends as _),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(pull_request_card(&self.state, self.syncing, handlers))
            .children(self.ci_insights.view().map(|view| ci_insights_panel(&view, &ci_handler)))
    }
}
