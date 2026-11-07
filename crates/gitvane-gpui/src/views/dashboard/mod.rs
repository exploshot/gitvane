mod attention;
mod header;
mod recents;

use std::collections::HashSet;
use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{
    AsyncApp, Context, Entity, PathPromptOptions, Render, SharedString, WeakEntity, Window, div, px,
};
use shared_errors::Result;
use shared_types::recent_repositories::RecentRepositoryEntry;
use workspace_runtime::dashboard::RowFailureSource;
use workspace_runtime::dashboard_actions::{AttentionActionKind, RecentAction};
use workspace_runtime::dashboard_reopen::ReopenOutcome;

use crate::copy;
use crate::element_ids::DASHBOARD_ROOT_ID;
use crate::instrumentation::FirstFrameProbe;
use crate::messages::MessageCentre;
use crate::model::DashboardModel;
use crate::runtime::DashboardRuntime;
use crate::theme;

pub struct DashboardView {
    runtime: DashboardRuntime,
    messages: Entity<MessageCentre>,
    probe: FirstFrameProbe,
    model: DashboardModel,
    reopening: HashSet<String>,
    reported_failure: Option<String>,
    last_removed: Option<RecentRepositoryEntry>,
}

impl DashboardView {
    pub fn new(
        runtime: DashboardRuntime,
        messages: Entity<MessageCentre>,
        probe: FirstFrameProbe,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut receiver = runtime.subscribe();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let model = DashboardModel::from_snapshot(&receiver.borrow_and_update());
                if this.update(cx, |view, cx| view.apply(model, cx)).is_err() {
                    break;
                }
                if receiver.changed().await.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            runtime,
            messages,
            probe,
            model: DashboardModel::empty(),
            reopening: HashSet::new(),
            reported_failure: None,
            last_removed: None,
        }
    }

    pub fn model(&self) -> &DashboardModel {
        &self.model
    }

    pub fn is_reopening(&self, path: &str) -> bool {
        self.reopening.contains(path)
    }

    pub fn last_removed(&self) -> Option<&RecentRepositoryEntry> {
        self.last_removed.as_ref()
    }

    fn report(&self, summary: &str, detail: Option<String>, cx: &mut Context<Self>) {
        let summary = SharedString::from(summary.to_owned());
        self.messages.update(cx, |messages, cx| messages.push(summary, detail, cx));
    }

    fn settle(
        this: &WeakEntity<Self>,
        messages: &Entity<MessageCentre>,
        cx: &mut AsyncApp,
        update: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        if let Err(error) = this.update(cx, update) {
            messages.update(cx, |messages, cx| {
                messages.push(copy::VIEW_CLOSED, Some(error.to_string()), cx)
            });
        }
    }

    fn apply(&mut self, model: DashboardModel, cx: &mut Context<Self>) {
        if model.recent_failure != self.reported_failure {
            if let Some(failure) = &model.recent_failure {
                self.report(copy::RECENT_FAILED, Some(failure.clone()), cx);
            }
            self.reported_failure = model.recent_failure.clone();
        }
        self.model = model;
        cx.notify();
    }

    pub fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let opening = self.runtime.open_repository(path);
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = opening.await;
            Self::settle(&this, &messages, cx, |view, cx| match outcome {
                Ok(_) => view.runtime.refresh(),
                Err(error) => view.report(copy::OPEN_FAILED, Some(error.to_string()), cx),
            });
        })
        .detach();
    }

    pub fn pick_and_open(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(copy::PICKER_PROMPT.into()),
        });
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = picked.await;
            Self::settle(&this, &messages, cx, |view, cx| match outcome {
                Ok(Ok(Some(paths))) => {
                    for path in paths {
                        view.open_path(path, cx);
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => view.report(copy::PICKER_FAILED, Some(error.to_string()), cx),
                Err(error) => view.report(copy::PICKER_FAILED, Some(error.to_string()), cx),
            });
        })
        .detach();
    }

    fn open_row(&mut self, path: String, source: RowFailureSource, cx: &mut Context<Self>) {
        let opening = self.runtime.open_repository(PathBuf::from(&path));
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = opening.await;
            Self::settle(&this, &messages, cx, |view, cx| {
                view.finish_row_open(&path, source, outcome, cx)
            });
        })
        .detach();
    }

    fn finish_row_open(
        &mut self,
        path: &str,
        source: RowFailureSource,
        outcome: Result<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(_) => {
                self.runtime.clear_row_failure(path);
                self.runtime.refresh();
            }
            Err(error) => {
                self.runtime.report_row_failure(path, source, &error);
                let summary = match source {
                    RowFailureSource::Open => copy::OPEN_FAILED,
                    RowFailureSource::Attention => copy::ATTENTION_OPEN_FAILED,
                };
                self.report(summary, Some(error.to_string()), cx);
            }
        }
    }

    pub fn reopen_remote(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.reopening.insert(path.clone()) {
            return;
        }
        cx.notify();
        let reopening = self.runtime.reopen_remote(path.clone());
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = reopening.await;
            Self::settle(&this, &messages, cx, |view, cx| {
                view.reopening.remove(&path);
                view.finish_reopen(outcome, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_reopen(&mut self, outcome: Result<ReopenOutcome>, cx: &mut Context<Self>) {
        match outcome {
            Ok(ReopenOutcome::Reopened { .. }) => self.runtime.refresh(),
            Ok(ReopenOutcome::AlreadyReopening) => self.report(copy::REOPEN_ALREADY, None, cx),
            Ok(ReopenOutcome::ConsentRequired(_)) => self.report(copy::REOPEN_CONSENT, None, cx),
            Ok(ReopenOutcome::Abandoned(failure)) => {
                self.report(copy::REOPEN_ABANDONED, Some(failure.detail), cx)
            }
            Ok(ReopenOutcome::Failed(failure)) => {
                self.report(copy::REOPEN_FAILED, Some(failure.detail), cx)
            }
            Err(error) => self.report(copy::RUNTIME_STOPPED, Some(error.to_string()), cx),
        }
    }

    pub fn remove_recent(&mut self, path: String, cx: &mut Context<Self>) {
        let removing = self.runtime.remove_recent(path);
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = removing.await;
            Self::settle(&this, &messages, cx, |view, cx| match outcome {
                Ok(entry) => {
                    view.last_removed = Some(entry);
                    cx.notify();
                }
                Err(error) => view.report(copy::REMOVE_FAILED, Some(error.to_string()), cx),
            });
        })
        .detach();
    }

    pub fn restore_last_removed(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.last_removed.clone() else {
            return;
        };
        let restoring = self.runtime.restore_recent(entry);
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = restoring.await;
            Self::settle(&this, &messages, cx, |view, cx| match outcome {
                Ok(()) => {
                    view.last_removed = None;
                    cx.notify();
                }
                Err(error) => view.report(copy::RESTORE_FAILED, Some(error.to_string()), cx),
            });
        })
        .detach();
    }

    fn run_row_action(&mut self, action: RecentAction, path: String, cx: &mut Context<Self>) {
        match action {
            RecentAction::Open | RecentAction::Regrant => {
                self.open_row(path, RowFailureSource::Open, cx)
            }
            RecentAction::ReopenRemote => self.reopen_remote(path, cx),
            RecentAction::Remove => self.remove_recent(path, cx),
        }
    }

    fn run_attention_action(
        &mut self,
        kind: AttentionActionKind,
        path: String,
        cx: &mut Context<Self>,
    ) {
        match kind {
            AttentionActionKind::Conflicts
            | AttentionActionKind::Changes
            | AttentionActionKind::Branches
            | AttentionActionKind::ReopenStale => {
                self.open_row(path, RowFailureSource::Attention, cx)
            }
        }
    }
}

impl Render for DashboardView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.model.rows_loaded {
            self.probe.rows_rendered();
        }
        div()
            .id(DASHBOARD_ROOT_ID)
            .flex()
            .flex_col()
            .gap_4()
            .p(px(theme::CONTENT_PADDING_PX))
            .size_full()
            .overflow_y_scroll()
            .child(self.render_header(cx))
            .child(self.render_attention(cx))
            .child(self.render_recents(cx))
    }
}
