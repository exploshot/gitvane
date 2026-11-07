use std::collections::HashSet;
use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{
    AsyncApp, ClickEvent, Context, Entity, PathPromptOptions, Render, SharedString, WeakEntity,
    Window, div, px,
};
use workspace_runtime::dashboard_reopen::ReopenOutcome;

use crate::atoms::{action_button, heading, muted_text, section_title};
use crate::copy;
use crate::instrumentation::FirstFrameProbe;
use crate::messages::MessageCentre;
use crate::model::{DashboardModel, RowAction};
use crate::organisms::{attention_panel, repository_card};
use crate::runtime::DashboardRuntime;
use crate::theme;

pub const DASHBOARD_ROWS_SELECTOR: &str = "dashboard-rows";
pub const OPEN_REPOSITORY_ACTION_SELECTOR: &str = "open-repository";
pub const REFRESH_ACTION_SELECTOR: &str = "refresh-repositories";

pub struct DashboardView {
    runtime: DashboardRuntime,
    messages: Entity<MessageCentre>,
    probe: FirstFrameProbe,
    model: DashboardModel,
    reopening: HashSet<String>,
    reported_failure: Option<String>,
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
        }
    }

    pub fn model(&self) -> &DashboardModel {
        &self.model
    }

    pub fn is_reopening(&self, path: &str) -> bool {
        self.reopening.contains(path)
    }

    fn report(&self, summary: &str, detail: Option<String>, cx: &mut Context<Self>) {
        let summary = SharedString::from(summary.to_owned());
        self.messages.update(cx, |messages, cx| messages.push(summary, detail, cx));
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
        let receiver = self.runtime.open_repository(path);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = receiver.await;
            this.update(cx, |view, cx| match outcome {
                Ok(Ok(_)) => view.runtime.refresh(),
                Ok(Err(error)) => view.report(copy::OPEN_FAILED, Some(error.to_string()), cx),
                Err(_) => view.report(copy::RUNTIME_STOPPED, None, cx),
            })
            .ok();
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
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = picked.await;
            this.update(cx, |view, cx| match outcome {
                Ok(Ok(Some(paths))) => {
                    for path in paths {
                        view.open_path(path, cx);
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => view.report(copy::PICKER_FAILED, Some(error.to_string()), cx),
                Err(_) => view.report(copy::PICKER_FAILED, None, cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn reopen_remote(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.reopening.insert(path.clone()) {
            return;
        }
        cx.notify();
        let receiver = self.runtime.reopen_remote(path.clone());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = receiver.await;
            this.update(cx, |view, cx| {
                view.reopening.remove(&path);
                view.finish_reopen(outcome, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn finish_reopen(
        &mut self,
        outcome: Result<ReopenOutcome, tokio::sync::oneshot::error::RecvError>,
        cx: &mut Context<Self>,
    ) {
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
            Err(_) => self.report(copy::RUNTIME_STOPPED, None, cx),
        }
    }

    fn run_row_action(&mut self, action: RowAction, path: String, cx: &mut Context<Self>) {
        match action {
            RowAction::ReopenRemote => self.reopen_remote(path, cx),
            RowAction::RegrantLocal => self.open_path(PathBuf::from(path), cx),
        }
    }
}

impl Render for DashboardView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.model.rows_loaded {
            self.probe.rows_rendered();
        }
        let refreshing = self.model.refreshing;
        let cards = self
            .model
            .rows
            .iter()
            .map(|row| {
                let path = row.path.clone();
                let action = row.action;
                repository_card(
                    row,
                    self.reopening.contains(&row.path),
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(action) = action {
                            this.run_row_action(action, path.clone(), cx);
                        }
                    }),
                )
            })
            .collect::<Vec<_>>();
        let panel = attention_panel(self.model.attention, &self.model.groups, |path| {
            let path = path.to_owned();
            Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.open_path(PathBuf::from(path.clone()), cx);
            }))
        });
        let empty = cards.is_empty();
        div()
            .id("dashboard")
            .flex()
            .flex_col()
            .gap_4()
            .p(px(theme::CONTENT_PADDING_PX))
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading(copy::WORKSPACE_TITLE))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div().debug_selector(|| REFRESH_ACTION_SELECTOR.to_owned()).child(
                                    action_button(
                                        "refresh",
                                        if refreshing { copy::REFRESHING } else { copy::REFRESH },
                                        !refreshing,
                                        cx.listener(|this, _: &ClickEvent, _, _| {
                                            this.runtime.refresh()
                                        }),
                                    ),
                                ),
                            )
                            .child(
                                div()
                                    .debug_selector(|| OPEN_REPOSITORY_ACTION_SELECTOR.to_owned())
                                    .child(action_button(
                                        "open-repository",
                                        copy::OPEN_REPOSITORY,
                                        true,
                                        cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.pick_and_open(cx)
                                        }),
                                    )),
                            ),
                    ),
            )
            .child(panel)
            .child(section_title(copy::RECENT_TITLE))
            .children(empty.then(|| muted_text(copy::RECENT_EMPTY)))
            .child(
                div()
                    .debug_selector(|| DASHBOARD_ROWS_SELECTOR.to_owned())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(cards),
            )
    }
}
