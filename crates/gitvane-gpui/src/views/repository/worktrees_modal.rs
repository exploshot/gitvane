use std::path::Path;
use std::rc::Rc;

use gpui::{AnyElement, App, Context, Keystroke, Window, point, px};

use super::modal_focus::ModalFocus;
use super::{RepositoryState, RepositoryView};
use crate::atoms::reveal_row;
use crate::copy;
use crate::element_ids::{KEY_DOWN, KEY_ENTER, KEY_F10, KEY_MENU, KEY_UP};
use crate::model::{
    HighlightStep, Listing, ManagementAction, ManagementTab, WorktreeEntry, WorktreeListRow,
    WorktreeModalAction, WorktreeModalModel, worktree_entries, worktree_list_rows,
};
use crate::organisms::{WorktreesHandler, WorktreesModal, worktrees_modal};
use crate::theme;

pub(super) struct WorktreesModalState {
    model: WorktreeModalModel,
    modal: ModalFocus,
}

impl WorktreesModalState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self { model: WorktreeModalModel::default(), modal: ModalFocus::new(cx) }
    }

    pub(super) fn finish_add(&mut self, refusal: Option<String>) {
        self.model.finish_add(refusal);
    }

    pub(super) fn open(&mut self) {
        self.model.reset();
        self.modal.open();
    }

    pub(super) fn take_focus(&mut self, window: &mut Window, cx: &mut App) {
        self.modal.take_focus(window, cx);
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
            WorktreeModalAction::OpenCreate => {
                self.worktrees_modal.model.open_create();
                self.check_worktree_create();
            }
            WorktreeModalAction::CloseCreate => self.worktrees_modal.model.close_create(),
            WorktreeModalAction::DismissCreate => self.worktrees_modal.model.dismiss_create(),
            WorktreeModalAction::CreateExisting(existing) => {
                self.worktrees_modal.model.edit_create(|draft| draft.existing = existing);
                self.check_worktree_create();
            }
            WorktreeModalAction::CreateBranch(branch) => {
                self.worktrees_modal.model.edit_create(|draft| draft.branch = branch);
                self.check_worktree_create();
            }
            WorktreeModalAction::CreateFrom(from) => {
                self.worktrees_modal.model.edit_create(|draft| draft.from = from);
                self.check_worktree_create();
            }
            WorktreeModalAction::SubmitCreate => self.submit_worktree_create(cx),
            WorktreeModalAction::OpenSelected => self.open_selected_worktree(cx),
            WorktreeModalAction::Reveal(index) => self.reveal_worktree(index, cx),
            WorktreeModalAction::Manage(action) => self.management_action(action, cx),
        }
        cx.notify();
    }

    fn submit_worktree_create(&mut self, cx: &mut Context<Self>) {
        if self.worktrees_modal.model.create_blocked() {
            return;
        }
        self.check_worktree_create();
        if self.worktrees_modal.model.create_blocked() {
            return;
        }
        let planned = self.worktrees_modal.model.create_plan(&self.path);
        if planned.is_ok() {
            self.worktrees_modal.model.begin_add();
        }
        self.spawn_or_refuse(planned, cx);
    }

    fn check_worktree_create(&mut self) {
        let local = self.remote_host.is_none();
        let worktrees = self.management.worktree_listing();
        self.worktrees_modal.model.check_create(&self.path, local, worktrees);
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

    pub(super) fn worktrees_key(
        &mut self,
        keystroke: &Keystroke,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.worktrees_keys_live() {
            return false;
        }
        match keystroke.key.as_str() {
            KEY_UP => self.step_worktree(HighlightStep::Previous, cx),
            KEY_DOWN => self.step_worktree(HighlightStep::Next, cx),
            KEY_ENTER if self.worktrees_modal.modal.focus.is_focused(window) => {
                self.open_selected_worktree(cx);
                true
            }
            KEY_MENU => self.open_selected_worktree_menu(cx),
            KEY_F10 if keystroke.modifiers.shift => self.open_selected_worktree_menu(cx),
            _ => false,
        }
    }

    pub(super) fn step_worktree(&mut self, step: HighlightStep, cx: &mut Context<Self>) -> bool {
        if !self.worktrees_keys_live() {
            return false;
        }
        let entries = self.worktree_entries();
        let rows = self.worktree_rows(&entries);
        if let Some(position) = self.worktrees_modal.model.step(step, &rows, &entries) {
            let scroll = &self.worktrees_modal.modal.scroll;
            reveal_row(scroll, position, theme::WORKTREES_ROW_HEIGHT_PX);
        }
        cx.notify();
        true
    }

    fn worktrees_keys_live(&self) -> bool {
        self.worktrees_modal_open()
            && self.worktrees_modal.model.create().is_none()
            && !self.management.has_pending()
            && !self.context.is_open()
    }

    fn open_selected_worktree(&mut self, cx: &mut Context<Self>) {
        if !self.worktrees_keys_live() {
            return;
        }
        let model = &self.worktrees_modal.model;
        let openable = self
            .worktree_entries()
            .into_iter()
            .find(|entry| model.is_selected(entry) && !entry.registration_only);
        if let Some(entry) = openable {
            self.management_action(ManagementAction::OpenWorktree(entry.index), cx);
        }
    }

    fn open_selected_worktree_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let entries = self.worktree_entries();
        let rows = self.worktree_rows(&entries);
        let model = &self.worktrees_modal.model;
        let Some((position, entry)) =
            entries.iter().find(|entry| model.is_selected(entry) && entry.menu).and_then(|entry| {
                let row = WorktreeListRow::Entry(entry.index);
                Some((rows.iter().position(|candidate| *candidate == row)?, entry))
            })
        else {
            return false;
        };
        let scroll = &self.worktrees_modal.modal.scroll;
        let below = px((position + 1) as f32 * theme::WORKTREES_ROW_HEIGHT_PX);
        let at = point(
            scroll.bounds().left() + px(theme::SPACE_12_PX),
            scroll.bounds().top() + scroll.offset().y + below,
        );
        self.management_action(ManagementAction::WorktreeMenu(entry.index, at), cx);
        true
    }

    fn worktree_rows(&self, entries: &[WorktreeEntry]) -> Vec<WorktreeListRow> {
        let model = &self.worktrees_modal.model;
        worktree_list_rows(&model.visible(entries), model.filter().is_none())
    }

    fn worktree_entries(&self) -> Vec<WorktreeEntry> {
        let Some(worktrees) = self.management.worktree_listing() else {
            return Vec::new();
        };
        worktree_entries(
            worktrees,
            self.management.worktree_leases(),
            self.management.lease_state_confirmed(),
            &self.graph_worktrees(),
            &self.worktree_overlaps,
            self.management.bisecting_paths(),
        )
    }

    fn worktree_empty_line(&self, entries: &[WorktreeEntry]) -> &'static str {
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
        let rows = self.worktree_rows(&entries);
        let stashes = self.stashes();
        Some(worktrees_modal(
            &WorktreesModal {
                entries: &entries,
                rows: &rows,
                model,
                empty_line: self.worktree_empty_line(&entries),
                confirmation: self.management.confirmation(stashes),
                consequence: &self.management.consequence_view(),
                derived_path: model.derived_path(&self.path),
                focus: &self.worktrees_modal.modal.focus,
                scroll: &self.worktrees_modal.modal.scroll,
            },
            &on_action,
        ))
    }
}
