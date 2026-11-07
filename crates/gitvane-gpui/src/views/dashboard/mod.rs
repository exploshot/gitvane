mod attention;
mod header;
mod recents;

use std::collections::HashSet;
use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{
    AsyncApp, Context, Entity, FocusHandle, KeyDownEvent, PathPromptOptions, Render, SharedString,
    WeakEntity, Window, div, px,
};
use shared_errors::{Error, Result};
use shared_types::recent_repositories::RecentRepositoryEntry;
use workspace_runtime::dashboard::{DashboardSnapshot, RowFailureSource};
use workspace_runtime::dashboard_actions::{AttentionActionKind, RecentAction};
use workspace_runtime::dashboard_filter::{RecentFilter, RecentScope};
use workspace_runtime::dashboard_reopen::ReopenOutcome;

use crate::copy;
use crate::element_ids::DASHBOARD_ROOT_ID;
use crate::instrumentation::FirstFrameProbe;
use crate::messages::{MessageCentre, ToastAction};
use crate::model::DashboardModel;
use crate::runtime::DashboardRuntime;
use crate::theme;

pub struct DashboardView {
    runtime: DashboardRuntime,
    messages: Entity<MessageCentre>,
    probe: FirstFrameProbe,
    model: DashboardModel,
    snapshot: DashboardSnapshot,
    filter: RecentFilter,
    search_focus: FocusHandle,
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
                let snapshot = receiver.borrow_and_update().clone();
                if this.update(cx, |view, cx| view.apply(snapshot, cx)).is_err() {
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
            snapshot: DashboardSnapshot::default(),
            filter: RecentFilter::default(),
            search_focus: cx.focus_handle(),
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

    fn apply(&mut self, snapshot: DashboardSnapshot, cx: &mut Context<Self>) {
        let model = DashboardModel::from_snapshot(&snapshot, &self.filter);
        self.snapshot = snapshot;
        if model.recent_failure != self.reported_failure {
            if let Some(failure) = &model.recent_failure {
                self.report(copy::RECENT_FAILED, Some(failure.clone()), cx);
            }
            self.reported_failure = model.recent_failure.clone();
        }
        self.model = model;
        cx.notify();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.model = DashboardModel::from_snapshot(&self.snapshot, &self.filter);
        cx.notify();
    }

    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.filter.query = query;
        self.rebuild(cx);
    }

    pub fn toggle_scope(&mut self, scope: RecentScope, cx: &mut Context<Self>) {
        self.filter.scope = if self.filter.scope == scope { RecentScope::All } else { scope };
        self.rebuild(cx);
    }

    pub fn toggle_show_all(&mut self, cx: &mut Context<Self>) {
        self.filter.show_all = !self.filter.show_all;
        self.rebuild(cx);
    }

    pub fn filter(&self) -> &RecentFilter {
        &self.filter
    }

    fn search_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if modifiers.control || modifiers.platform || modifiers.alt {
            return;
        }
        let mut query = self.filter.query.clone();
        match (keystroke.key.as_str(), &keystroke.key_char) {
            (BACKSPACE_KEY, _) => {
                query.pop();
            }
            (_, Some(text)) if text.chars().all(|character| !character.is_control()) => {
                query.push_str(text);
            }
            _ => return,
        }
        self.set_query(query, cx);
    }

    pub fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            open_and_report(&runtime, &messages, path, cx).await;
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
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| match picked.await {
            Ok(Ok(Some(paths))) => {
                for path in paths {
                    open_and_report(&runtime, &messages, path, cx).await;
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => deliver(&messages, Notice::picker(error.to_string()), cx),
            Err(error) => deliver(&messages, Notice::picker(error.to_string()), cx),
        })
        .detach();
    }

    fn open_row(&mut self, path: String, source: RowFailureSource, cx: &mut Context<Self>) {
        let opening = self.runtime.open_repository(PathBuf::from(&path));
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = opening.await;
            if let Some(notice) = finish_row_open(&runtime, &path, source, outcome) {
                deliver(&messages, notice, cx);
            }
        })
        .detach();
    }

    pub fn reopen_remote(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.reopening.insert(path.clone()) {
            return;
        }
        cx.notify();
        let reopening = self.runtime.reopen_remote(path.clone());
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = reopening.await;
            if let Some(notice) = finish_reopen(&runtime, outcome) {
                deliver(&messages, notice, cx);
            }
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.reopening.remove(&path);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn remove_recent(&mut self, path: String, cx: &mut Context<Self>) {
        let removing = self.runtime.remove_recent(path);
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| match removing.await {
            Ok(entry) => match this.upgrade() {
                Some(view) => {
                    let detail = entry.path.clone();
                    view.update(cx, |view, cx| {
                        view.last_removed = Some(entry);
                        cx.notify();
                    });
                    let action = undo_action(this.clone(), messages.clone());
                    messages.update(cx, |messages, cx| {
                        messages.push_with_action(
                            copy::REMOVED_FROM_RECENTS,
                            Some(detail),
                            action,
                            cx,
                        )
                    });
                }
                None => deliver(&messages, Notice::removed_without_undo(entry), cx),
            },
            Err(error) => deliver(&messages, Notice::failure(copy::REMOVE_FAILED, &error), cx),
        })
        .detach();
    }

    pub fn restore_last_removed(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.last_removed.clone() else {
            return;
        };
        let restoring = self.runtime.restore_recent(entry);
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| match restoring.await {
            Ok(()) => {
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| {
                        view.last_removed = None;
                        cx.notify();
                    });
                }
            }
            Err(error) => deliver(&messages, Notice::failure(copy::RESTORE_FAILED, &error), cx),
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

struct Notice {
    summary: &'static str,
    detail: Option<String>,
}

impl Notice {
    fn failure(summary: &'static str, error: &Error) -> Self {
        let summary = match error {
            Error::Ipc { .. } => copy::RUNTIME_STOPPED,
            _ => summary,
        };
        Self { summary, detail: Some(error.to_string()) }
    }

    fn picker(detail: String) -> Self {
        Self { summary: copy::PICKER_FAILED, detail: Some(detail) }
    }

    fn removed_without_undo(entry: RecentRepositoryEntry) -> Self {
        Self { summary: copy::REMOVED_WITHOUT_UNDO, detail: Some(entry.path) }
    }

    fn reopen(summary: &'static str, detail: Option<String>) -> Self {
        Self { summary, detail }
    }
}

const BACKSPACE_KEY: &str = "backspace";

fn undo_action(view: WeakEntity<DashboardView>, messages: Entity<MessageCentre>) -> ToastAction {
    ToastAction::new(copy::UNDO_REMOVE, move |_, cx| {
        if view.update(cx, |view, cx| view.restore_last_removed(cx)).is_err() {
            let messages = messages.clone();
            cx.defer(move |cx| {
                messages.update(cx, |messages, cx| messages.push(copy::RESTORE_FAILED, None, cx))
            });
        }
    })
}

fn deliver(messages: &Entity<MessageCentre>, notice: Notice, cx: &mut AsyncApp) {
    messages.update(cx, |messages, cx| messages.push(notice.summary, notice.detail, cx));
}

async fn open_and_report(
    runtime: &DashboardRuntime,
    messages: &Entity<MessageCentre>,
    path: PathBuf,
    cx: &mut AsyncApp,
) {
    match runtime.open_repository(path).await {
        Ok(_) => runtime.refresh(),
        Err(error) => deliver(messages, Notice::failure(copy::OPEN_FAILED, &error), cx),
    }
}

fn finish_row_open(
    runtime: &DashboardRuntime,
    path: &str,
    source: RowFailureSource,
    outcome: Result<PathBuf>,
) -> Option<Notice> {
    match outcome {
        Ok(_) => {
            runtime.clear_row_failure(path);
            runtime.refresh();
            None
        }
        Err(error) => {
            runtime.report_row_failure(path, source, &error);
            let summary = match source {
                RowFailureSource::Open => copy::OPEN_FAILED,
                RowFailureSource::Attention => copy::ATTENTION_OPEN_FAILED,
            };
            Some(Notice::failure(summary, &error))
        }
    }
}

fn finish_reopen(runtime: &DashboardRuntime, outcome: Result<ReopenOutcome>) -> Option<Notice> {
    match outcome {
        Ok(ReopenOutcome::Reopened { .. }) => {
            runtime.refresh();
            None
        }
        Ok(ReopenOutcome::AlreadyReopening) => Some(Notice::reopen(copy::REOPEN_ALREADY, None)),
        Ok(ReopenOutcome::ConsentRequired(_)) => Some(Notice::reopen(copy::REOPEN_CONSENT, None)),
        Ok(ReopenOutcome::Abandoned(failure)) => {
            Some(Notice::reopen(copy::REOPEN_ABANDONED, Some(failure.detail)))
        }
        Ok(ReopenOutcome::Failed(failure)) => {
            Some(Notice::reopen(copy::REOPEN_FAILED, Some(failure.detail)))
        }
        Err(error) => Some(Notice::failure(copy::RUNTIME_STOPPED, &error)),
    }
}

impl Render for DashboardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let search_focused = self.search_focus.is_focused(window);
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
            .child(self.render_recents(search_focused, cx))
    }
}
