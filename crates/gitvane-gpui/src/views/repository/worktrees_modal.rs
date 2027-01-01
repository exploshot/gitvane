use std::path::Path;

use gitvane_core::stack_plan::local_branch_names;
use gpui::{App, Context, Keystroke, Window, point, px};
use shared_types::RepositoryStatus;

use super::modal_focus::ModalFocus;
use super::{RepositoryState, RepositoryView};
use crate::atoms::reveal_row;
use crate::copy;
use crate::element_ids::{KEY_DOWN, KEY_ENTER, KEY_F10, KEY_MENU, KEY_UP};
use crate::messages::{MessageSeverity, ToastAction, push_note, push_severity};
use crate::model::{
    HighlightStep, Listing, ManagementAction, ManagementTab, WorktreeEntry, WorktreeListRow,
    WorktreeModalAction, WorktreeModalModel, WriteAction, update_workspace_plan, worktree_entries,
    worktree_list_rows,
};
use crate::organisms::{WorktreesContent, WorktreesHandler, WorktreesModal, worktrees_page};
use crate::theme;
use crate::views::bind;
use texts::Label;

pub(super) struct WorktreesModalState {
    model: WorktreeModalModel,
    modal: ModalFocus,
    stale: bool,
}

impl WorktreesModalState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self { model: WorktreeModalModel::default(), modal: ModalFocus::new(cx), stale: false }
    }

    pub(super) fn finish_add(&mut self, refusal: Option<Label>) {
        self.model.finish_add(refusal);
    }

    pub(super) fn creating(&self) -> bool {
        self.model.create().is_some()
    }

    pub(super) fn open(&mut self) {
        self.model.reset();
        self.modal.rewind();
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
                self.load_worktree_defaults(cx);
            }
            WorktreeModalAction::CloseCreate => self.worktrees_modal.model.close_create(),
            WorktreeModalAction::DismissCreate => self.worktrees_modal.model.dismiss_create(),
            WorktreeModalAction::CreateExisting(existing) => {
                self.worktrees_modal.model.edit_create(|draft| draft.existing = existing)
            }
            WorktreeModalAction::CreateBranch(branch) => {
                self.worktrees_modal.model.branch_menu = false;
                self.worktrees_modal.model.edit_create(|draft| draft.branch = branch)
            }
            WorktreeModalAction::BranchMenu(open) => self.worktrees_modal.model.branch_menu = open,
            WorktreeModalAction::CreateFrom(from) => {
                self.worktrees_modal.model.edit_create(|draft| draft.from = from)
            }
            WorktreeModalAction::SubmitCreate => self.submit_worktree_create(cx),
            WorktreeModalAction::OpenSelected => self.open_selected_worktree(cx),
            WorktreeModalAction::Reveal(index) => self.reveal_worktree(index, cx),
            WorktreeModalAction::Manage(action) => self.management_action(action, cx),
        }
        cx.notify();
    }

    pub(super) fn follow_workspace(
        &mut self,
        status: Option<&RepositoryStatus>,
        cx: &mut Context<Self>,
    ) {
        let Some(status) = status else {
            return;
        };
        self.management.set_workspaces(status.jujutsu);
        if std::mem::replace(&mut self.worktrees_modal.stale, status.stale) || !status.stale {
            return;
        }
        let view = cx.entity().downgrade();
        let messages = self.messages.clone();
        let update = ToastAction::new(copy::WORKSPACE_UPDATE, move |_, cx| {
            let updated =
                view.update(cx, |view, cx| view.spawn_or_refuse(Ok(update_workspace_plan()), cx));
            if updated.is_err() {
                let messages = messages.clone();
                cx.defer(move |cx| push_note(&messages, copy::RETRY_UNAVAILABLE, None, cx));
            }
        });
        push_severity(
            &self.messages,
            MessageSeverity::Warning,
            copy::WORKSPACE_STALE,
            None,
            Some(update),
            cx,
        );
    }

    fn load_worktree_defaults(&mut self, cx: &mut Context<Self>) {
        let reading = self.runtime.worktree_settings();
        self.spawn_tracked(None, reading, cx, |view, outcome, cx| match outcome {
            Ok(mut defaults) => {
                if !view.shows_path() {
                    defaults.default_parent_template.clear();
                }
                view.worktrees_modal.model.set_defaults(defaults);
                cx.notify();
            }
            Err(error) => view.report_operation_error(copy::SETTINGS_LOAD_FAILED, &error, cx),
        });
    }

    fn submit_worktree_create(&mut self, cx: &mut Context<Self>) {
        if self.worktrees_modal.model.adding() {
            return;
        }
        let planned = self.worktrees_modal.model.create_plan(&self.path);
        if planned.is_ok() {
            self.worktrees_modal.model.begin_add();
        }
        self.spawn_or_refuse(planned, cx);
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
            KEY_ENTER if self.page_focus.trap.is_focused(window) => {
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
            reveal_row(scroll, position, theme::sized(theme::WORKTREES_ROW_HEIGHT_PX));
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
        let below = px((position + 1) as f32 * theme::sized(theme::WORKTREES_ROW_HEIGHT_PX));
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

    fn worktree_empty_line(&self, entries: &[WorktreeEntry]) -> ::texts::Text {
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

    pub(super) fn worktrees_page(&self, cx: &mut Context<Self>) -> Option<WorktreesContent> {
        if !self.worktrees_modal_open() {
            return None;
        }
        let on_action: WorktreesHandler = bind(&cx.entity(), Self::worktree_modal_action);
        let model = &self.worktrees_modal.model;
        let entries = self.worktree_entries();
        let rows = self.worktree_rows(&entries);
        let branches = local_branch_names(&self.repository_data()?.branches);
        Some(worktrees_page(
            &WorktreesModal {
                entries: &entries,
                rows: &rows,
                model,
                empty_line: self.worktree_empty_line(&entries).as_str(),
                derived_path: model.derived_path(&self.path),
                holder: model.branch_holder(self.management.worktree_listing()),
                scroll: &self.worktrees_modal.modal.scroll,
                branches: &branches,
                refused: self.refused(WriteAction::Workspace),
            },
            &on_action,
        ))
    }
}
