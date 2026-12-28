use std::path::{Path, PathBuf};

use gpui::{AsyncApp, Context, SharedString, Task, WeakEntity};

use shared_types::RepositoryUnavailableReason;
use workspace_runtime::repository_watch::RepositoryWatchEvent;

use super::RepositoryView;
use super::operations::push_note;
use crate::copy;
use crate::model::WorkingTreeModel;

pub(super) struct InspectedWorktree {
    path: PathBuf,
    select_first: bool,
    _following: Task<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkingTarget {
    Current,
    Inspected,
}

pub(super) enum WatchSignal {
    Unavailable(RepositoryUnavailableReason),
    Failed(String),
    Changed,
    Elsewhere,
}

impl WatchSignal {
    pub(super) fn of(event: RepositoryWatchEvent) -> Self {
        match (event.unavailable_reason, event.error) {
            (Some(reason), _) => Self::Unavailable(reason),
            (None, Some(detail)) => Self::Failed(detail),
            (None, None) if event.impact.touches_checkout() => Self::Changed,
            (None, None) => Self::Elsewhere,
        }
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
                    None => copy::home_relative(&inspected.path),
                };
                SharedString::from(copy::worktree_title(&shown))
            }
            None => SharedString::from(copy::WORKING_TITLE),
        }
    }

    pub(super) fn working_path_line(&self) -> Option<SharedString> {
        self.inspected
            .as_ref()
            .map(|inspected| SharedString::from(copy::home_relative(&inspected.path)))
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
        self.inspected_working.reset();
        self.diff.reset();
        self.working_side = None;
        self.pending_file = None;
        self.pending_discard = None;
        let from = self.shown_path();
        self.inspected = inspected;
        let to = self.shown_path();
        if from != to {
            let suggestion = &mut self.commit_suggestion;
            self.drafts.borrow_mut().switch(&mut self.composer, suggestion, from, &to);
        }
    }

    pub(super) fn select_worktree(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        if !self.release_source(cx) {
            return false;
        }
        self.card.set_cursor(Some(path.to_owned()));
        let target = PathBuf::from(path);
        if target == self.path {
            let inspecting = self.inspected.is_some();
            self.close_inspection();
            if inspecting {
                self.load_working(WorkingTarget::Current, None, cx);
            }
            self.refresh_amend_notices(cx);
            self.select_first_shown(cx);
            return true;
        }
        let watching = self.runtime.watch(target.clone());
        let followed = target.clone();
        let following = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            super::follow_inspection(&this, watching, &followed, cx).await;
        });
        self.show_worktree(Some(InspectedWorktree {
            path: target,
            select_first: true,
            _following: following,
        }));
        self.graph_selected = None;
        self.graph_members.clear();
        self.detail_mut().reset();
        self.load_working(WorkingTarget::Inspected, None, cx);
        cx.notify();
        true
    }

    fn select_first_shown(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.shown().first_shown() {
            self.select_working(index, cx);
        }
    }

    pub(super) fn select_first_inspected(&mut self, cx: &mut Context<Self>) {
        if self.inspected.as_mut().is_some_and(|held| std::mem::take(&mut held.select_first)) {
            self.select_first_shown(cx);
        }
    }

    pub(super) fn inspects(&self, path: &Path) -> bool {
        self.inspected.as_ref().is_some_and(|inspected| inspected.path == path)
    }

    pub(super) fn apply_inspection_watch(
        &mut self,
        path: &Path,
        signal: WatchSignal,
        cx: &mut Context<Self>,
    ) {
        if !self.inspects(path) {
            return;
        }
        match signal {
            WatchSignal::Unavailable(reason) => {
                self.inspected_working.mark_unavailable(reason);
                cx.notify();
            }
            WatchSignal::Failed(detail) => {
                push_note(&self.messages, copy::REPOSITORY_WATCH_FAILED, Some(detail), cx)
            }
            WatchSignal::Changed => self.refresh_working(cx),
            WatchSignal::Elsewhere => {}
        }
    }
}
