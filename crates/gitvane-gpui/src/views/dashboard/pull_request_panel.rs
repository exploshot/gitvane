use std::sync::Arc;

use gitvane_core::dashboard_pull_requests::{DashboardPullRequestFilter, DashboardPullRequests};
use gpui::prelude::*;
use gpui::{AsyncApp, ClickEvent, Context, Entity, IntoElement, Render, WeakEntity, Window, div};
use shared_errors::Error;
use tokio::sync::mpsc::unbounded_channel;

use crate::copy;
use crate::messages::MessageCentre;
use crate::model::{PullRequestCardState, PullRequestRowView};
use crate::organisms::{PullRequestCardHandlers, pull_request_card};
use crate::pull_requests::{PullRequestRuntime, now_seconds};

const BROWSABLE_SCHEMES: [&str; 2] = ["https://", "http://"];

pub struct PullRequestPanel {
    runtime: Arc<PullRequestRuntime>,
    messages: Entity<MessageCentre>,
    pull_requests: Option<DashboardPullRequests>,
    now_seconds: i64,
    filter: DashboardPullRequestFilter,
    state: PullRequestCardState,
    syncing: bool,
}

fn report(
    messages: &Entity<MessageCentre>,
    summary: &'static str,
    error: &Error,
    cx: &mut AsyncApp,
) {
    messages.update(cx, |messages, cx| messages.push(summary, Some(error.to_string()), cx));
}

fn is_browsable(url: &str) -> bool {
    BROWSABLE_SCHEMES.iter().any(|scheme| url.starts_with(scheme))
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
        };
        let restoring = runtime.restore();
        let initial_messages = messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Err(error) = restoring.await {
                report(&initial_messages, copy::PR_RESTORE_FAILED, &error, cx);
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
        let (failures, mut failed) = unbounded_channel();
        runtime.start_polling(failures);
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(error) = failed.recv().await {
                report(&messages, copy::PR_POLL_FAILED, &error, cx);
            }
        })
        .detach();
        panel
    }

    pub fn state(&self) -> &PullRequestCardState {
        &self.state
    }

    pub fn filter(&self) -> DashboardPullRequestFilter {
        self.filter
    }

    pub fn is_syncing(&self) -> bool {
        self.syncing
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

    pub fn set_filter(&mut self, filter: DashboardPullRequestFilter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.rebuild();
        cx.notify();
    }

    fn reload(&mut self, sweep_when_needed: bool, cx: &mut Context<Self>) {
        let loading = self.runtime.load();
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await.and_then(|loaded| Ok((loaded, now_seconds()?)));
            let needs_sweep = match outcome {
                Ok((loaded, now)) => {
                    let needs_sweep = sweep_when_needed && loaded.needs_initial_sweep;
                    if let Some(panel) = this.upgrade() {
                        panel.update(cx, |panel, cx| panel.apply(loaded, now, cx));
                    }
                    needs_sweep
                }
                Err(error) => {
                    report(&messages, copy::PR_LOAD_FAILED, &error, cx);
                    if let Some(panel) = this.upgrade() {
                        panel.update(cx, |panel, cx| panel.mark_unavailable(cx));
                    }
                    false
                }
            };
            if needs_sweep && let Some(panel) = this.upgrade() {
                panel.update(cx, |panel, cx| panel.sweep(cx));
            }
        })
        .detach();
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

    pub fn sweep(&mut self, cx: &mut Context<Self>) {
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
                report(&messages, copy::PR_SYNC_FAILED, error, cx);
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
        let on_filter = |filter: DashboardPullRequestFilter| -> Box<dyn Fn(&ClickEvent, &mut Window, &mut gpui::App)> {
            Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_filter(filter, cx)))
        };
        let on_row =
            |row: &PullRequestRowView| -> Box<dyn Fn(&ClickEvent, &mut Window, &mut gpui::App)> {
                let row = row.clone();
                Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_row(&row, cx)))
            };
        let handlers = PullRequestCardHandlers {
            on_filter: &on_filter,
            on_sync: Box::new(cx.listener(|this, _: &ClickEvent, _, cx| this.sweep(cx))),
            on_row: &on_row,
        };
        div().children(pull_request_card(&self.state, self.syncing, handlers))
    }
}
