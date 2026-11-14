use std::path::{Path, PathBuf};

use gpui::{AsyncApp, Context, Entity, SharedString, WeakEntity};

use shared_types::RepositoryUnavailableReason;
use workspace_runtime::repository_watch::RepositoryWatchEvent;

use super::RepositoryView;
use crate::copy;
use crate::messages::{MessageCentre, deliver_from_task};
use crate::model::{WorkingTreeModel, watch_start_effect};
use crate::runtime::{RepositoryWatch, RuntimeFuture, StopOutcome, WatchMessage, WatchStop};

pub(super) struct InspectedWorktree {
    path: PathBuf,
    stop: WatchStop,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkingTarget {
    Current,
    Inspected,
}

enum WatchSignal {
    Unavailable(RepositoryUnavailableReason),
    Failed(String),
    Changed,
}

impl WatchSignal {
    fn of(event: RepositoryWatchEvent) -> Self {
        match (event.unavailable_reason, event.error) {
            (Some(reason), _) => Self::Unavailable(reason),
            (None, Some(detail)) => Self::Failed(detail),
            (None, None) => Self::Changed,
        }
    }
}

pub(super) fn end_watch(stop: &WatchStop) {
    match stop.stop() {
        StopOutcome::Requested | StopOutcome::AlreadyEnded => {}
    }
}

impl RepositoryView {
    pub(super) fn working_target(&self) -> WorkingTarget {
        match &self.inspected {
            Some(_) => WorkingTarget::Inspected,
            None => WorkingTarget::Current,
        }
    }

    pub(super) fn working_model_mut(&mut self, target: WorkingTarget) -> &mut WorkingTreeModel {
        match target {
            WorkingTarget::Current => &mut self.working,
            WorkingTarget::Inspected => &mut self.inspected_working,
        }
    }

    pub(super) fn shown(&self) -> &WorkingTreeModel {
        match self.working_target() {
            WorkingTarget::Current => &self.working,
            WorkingTarget::Inspected => &self.inspected_working,
        }
    }

    pub(super) fn shown_mut(&mut self) -> &mut WorkingTreeModel {
        self.working_model_mut(self.working_target())
    }

    pub(super) fn shown_path(&self) -> PathBuf {
        match &self.inspected {
            Some(inspected) => inspected.path.clone(),
            None => self.path.clone(),
        }
    }

    pub(super) fn working_title(&self) -> SharedString {
        match &self.inspected {
            Some(inspected) => {
                let shown = match inspected.path.file_name() {
                    Some(name) => name.to_string_lossy().into_owned(),
                    None => inspected.path.display().to_string(),
                };
                SharedString::from(copy::worktree_title(&shown))
            }
            None => SharedString::from(copy::WORKING_TITLE),
        }
    }

    pub(super) fn working_path_line(&self) -> Option<SharedString> {
        self.inspected
            .as_ref()
            .map(|inspected| SharedString::from(inspected.path.display().to_string()))
    }

    pub(super) fn selected_worktree(&self) -> Option<&str> {
        if self.graph_selected.is_some() {
            return None;
        }
        match &self.inspected {
            Some(inspected) => inspected.path.to_str(),
            None => self.working_side.and(self.path.to_str()),
        }
    }

    pub(super) fn close_inspection(&mut self) {
        self.show_worktree(None);
    }

    fn show_worktree(&mut self, inspected: Option<InspectedWorktree>) {
        if let Some(previous) = self.inspected.take() {
            end_watch(&previous.stop);
        }
        self.inspected_working.reset();
        self.diff.reset();
        self.working_side = None;
        self.pending_file = None;
        self.pending_discard = None;
        self.inspected = inspected;
    }

    pub(super) fn select_worktree(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        if !self.release_source(cx) {
            return false;
        }
        self.card.set_cursor(Some(path.to_owned()));
        let target = PathBuf::from(path);
        if target == self.path {
            self.close_inspection();
            self.refresh_amend_notices(cx);
            self.select_working(0, cx);
            return true;
        }
        let (stop, watching) = self.runtime.watch(target.clone());
        self.show_worktree(Some(InspectedWorktree { path: target.clone(), stop }));
        self.refresh_amend_notices(cx);
        self.graph_selected = None;
        self.graph_members.clear();
        self.detail.reset();
        self.load_working(WorkingTarget::Inspected, cx);
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            follow_inspection(&this, &messages, watching, target, cx).await;
        })
        .detach();
        cx.notify();
        true
    }

    pub(super) fn inspects(&self, path: &Path) -> bool {
        self.inspected.as_ref().is_some_and(|inspected| inspected.path == path)
    }

    fn apply_inspection_watch(&mut self, path: &Path, signal: WatchSignal, cx: &mut Context<Self>) {
        if !self.inspects(path) {
            return;
        }
        match signal {
            WatchSignal::Unavailable(reason) => {
                self.inspected_working.mark_unavailable(reason);
                cx.notify();
            }
            WatchSignal::Failed(detail) => self.messages.update(cx, |messages, cx| {
                messages.push(copy::REPOSITORY_WATCH_FAILED, Some(detail), cx)
            }),
            WatchSignal::Changed => self.refresh_working(cx),
        }
    }
}

async fn follow_inspection(
    view: &WeakEntity<RepositoryView>,
    messages: &Entity<MessageCentre>,
    watching: RuntimeFuture<RepositoryWatch>,
    path: PathBuf,
    cx: &mut AsyncApp,
) {
    let mut watch = match watching.await {
        Ok(watch) => watch,
        Err(error) => {
            let effect = watch_start_effect(&error);
            match effect.unavailable {
                Some(reason) => {
                    if let Some(entity) = view.upgrade() {
                        entity.update(cx, |view, cx| {
                            view.apply_inspection_watch(&path, WatchSignal::Unavailable(reason), cx)
                        });
                    }
                }
                None => deliver_from_task(
                    messages,
                    copy::REPOSITORY_WATCH_FAILED,
                    Some(error.to_string()),
                    cx,
                ),
            }
            return;
        }
    };
    while let Some(WatchMessage::Event(event)) = watch.next().await {
        let Some(entity) = view.upgrade() else {
            break;
        };
        let signal = WatchSignal::of(event);
        entity.update(cx, |view, cx| view.apply_inspection_watch(&path, signal, cx));
    }
    if let Err(error) = watch.close().await {
        deliver_from_task(messages, copy::REPOSITORY_WATCH_FAILED, Some(error.to_string()), cx);
    }
}
