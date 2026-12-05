use std::path::Path;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, FocusHandle, ScrollHandle, Window, point, px};

use super::{RepositoryState, RepositoryView};
use crate::copy;
use crate::model::{
    Listing, ManagementTab, WorktreeModalAction, WorktreeModalModel, group_position,
    worktree_entries, worktree_list_rows,
};
use crate::organisms::{WorktreesHandler, WorktreesModal, worktrees_modal};
use crate::theme;

pub(super) struct WorktreesModalState {
    model: WorktreeModalModel,
    focus: FocusHandle,
    scroll: ScrollHandle,
    focus_pending: bool,
}

impl WorktreesModalState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            model: WorktreeModalModel::default(),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            focus_pending: false,
        }
    }

    pub(super) fn open(&mut self) {
        self.model.reset();
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        self.focus_pending = true;
    }

    pub(super) fn take_focus(&mut self, window: &mut Window, cx: &mut App) {
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus, cx);
        }
    }
}

impl RepositoryView {
    pub(super) fn worktree_modal_action(
        &mut self,
        action: WorktreeModalAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            WorktreeModalAction::Query(query) => self.worktrees_modal.model.set_query(query),
            WorktreeModalAction::Filter(filter) => {
                let next =
                    if self.worktrees_modal.model.filter() == filter { None } else { filter };
                self.worktrees_modal.model.set_filter(next);
            }
            WorktreeModalAction::Jump(group) => self.jump_to_worktree_group(group),
            WorktreeModalAction::ToggleSelect(index) => {
                if let Some(path) = self.management.worktree_path(index).map(str::to_owned) {
                    self.worktrees_modal.model.toggle_selected(&path);
                }
            }
            WorktreeModalAction::OpenCreate => self.worktrees_modal.model.open_create(),
            WorktreeModalAction::CloseCreate => self.worktrees_modal.model.close_create(),
            WorktreeModalAction::CreateExisting(existing) => {
                self.worktrees_modal.model.edit_create(|draft| draft.existing = existing)
            }
            WorktreeModalAction::CreateBranch(branch) => {
                self.worktrees_modal.model.edit_create(|draft| draft.branch = branch)
            }
            WorktreeModalAction::CreateFrom(from) => {
                self.worktrees_modal.model.edit_create(|draft| draft.from = from)
            }
            WorktreeModalAction::SubmitCreate => {
                let planned = self.worktrees_modal.model.create_plan(&self.path);
                if planned.is_ok() {
                    self.worktrees_modal.model.close_create();
                }
                self.spawn_or_refuse(planned, cx);
            }
            WorktreeModalAction::Reveal(index) => self.reveal_worktree(index, cx),
            WorktreeModalAction::Manage(action) => self.management_action(action, cx),
        }
        cx.notify();
    }

    fn reveal_worktree(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.remote_host.is_some() {
            self.refuse_management(copy::WORKTREES_REVEAL_REMOTE, cx);
            return;
        }
        match self.management.worktree_path(index) {
            Some(path) => cx.reveal_path(Path::new(path)),
            None => self.refuse_management(copy::REFUSAL_WORKTREE_MISSING, cx),
        }
    }

    fn jump_to_worktree_group(&mut self, group: crate::model::WorktreeGroup) {
        let entries = self.worktree_entries();
        let visible = self.worktrees_modal.model.visible(&entries);
        let rows = worktree_list_rows(&visible);
        if let Some(position) = group_position(&rows, group) {
            let offset = -(position as f32) * theme::WORKTREES_ROW_HEIGHT_PX;
            self.worktrees_modal.scroll.set_offset(point(px(0.0), px(offset)));
        }
    }

    fn worktree_entries(&self) -> Vec<crate::model::WorktreeEntry> {
        let Some(worktrees) = self.management.worktree_listing() else {
            return Vec::new();
        };
        worktree_entries(
            worktrees,
            self.management.worktree_leases(),
            self.management.lease_state_confirmed(),
            &self.graph_worktrees(),
        )
    }

    fn worktree_empty_line(&self, entries: &[crate::model::WorktreeEntry]) -> &'static str {
        match self.management.worktree_listing_state() {
            None | Some(Listing::Pending) => copy::WORKTREES_LOADING,
            Some(Listing::Unavailable(_)) => copy::WORKTREES_UNAVAILABLE,
            Some(Listing::Listed(_)) if entries.is_empty() => copy::WORKTREE_EMPTY,
            Some(Listing::Listed(_)) => copy::WORKTREES_EMPTY,
        }
    }

    pub(super) fn worktrees_modal_open(&self) -> bool {
        self.management.tab() == Some(ManagementTab::Worktrees)
            && matches!(self.state, RepositoryState::Ready(_))
    }

    pub(super) fn worktrees_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.worktrees_modal_open() {
            return None;
        }
        let entity = cx.entity();
        let on_action: WorktreesHandler = Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| view.worktree_modal_action(action, cx))
        });
        let model = &self.worktrees_modal.model;
        let entries = self.worktree_entries();
        let visible = model.visible(&entries);
        let rows = worktree_list_rows(&visible);
        let stashes = match &self.state {
            RepositoryState::Ready(data) => data.stashes.as_slice(),
            _ => &[],
        };
        Some(worktrees_modal(
            &WorktreesModal {
                entries: &entries,
                rows: &rows,
                model,
                empty_line: self.worktree_empty_line(&entries),
                confirmation: self.management.confirmation(stashes),
                consequence: &self.management.consequence_view(),
                derived_path: model.derived_path(&self.path),
                focus: &self.worktrees_modal.focus,
                scroll: &self.worktrees_modal.scroll,
            },
            &on_action,
        ))
    }
}
