use std::future::Future;
use texts::Caption;

use gitvane_core::dashboard_pull_requests::dashboard_default_filter;
use gpui::{AnyElement, Context, Entity, KeyDownEvent, Pixels, Point, Window};
use shared_errors::{Error, Result};

use super::{PullRequestPanel, forward};
use crate::copy;
use crate::element_ids::{KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_UP};
use crate::jobs::BackgroundJobs;
use crate::model::{
    ContextAction, ContextTarget, SavedAction, SavedField, SavedKind, SavedRow, ViewEditor,
    ViewMove, items as context_items, without_chip,
};
use crate::organisms::context_menu;

impl PullRequestPanel {
    pub(super) fn open_saved_menu(
        &mut self,
        (target, position): (ContextTarget, Point<Pixels>),
        cx: &mut Context<Self>,
    ) {
        self.saved_menu_items =
            context_items(&target, None).into_iter().map(|item| (item, None)).collect();
        self.saved_menu.show(target, position);
        cx.notify();
    }

    fn saved_menu_enabled(&self) -> Vec<bool> {
        self.saved_menu_items.iter().map(|(item, _)| item.enabled).collect()
    }

    fn saved_menu_action(&mut self, action: ContextAction, cx: &mut Context<Self>) {
        match action {
            ContextAction::Move(step) => {
                let enabled = self.saved_menu_enabled();
                self.saved_menu.step_highlight(step, &enabled);
            }
            ContextAction::Activate(command) => {
                if let Some(action) = self.saved_menu.take_saved(command) {
                    self.saved_action(action, cx);
                }
            }
            _ => self.saved_menu.close(),
        }
        cx.notify();
    }

    pub(super) fn saved_menu_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.saved_menu.is_open() {
            return None;
        }
        let enabled = self.saved_menu_enabled();
        self.saved_menu.seed_highlight(&enabled);
        if self.saved_menu.take_focus_pending() {
            window.focus(&self.saved_menu.focus, cx);
        }
        let handler = forward(cx.entity(), Self::saved_menu_action);
        Some(context_menu(&self.saved_menu, &self.saved_menu_items, window, None, &handler))
    }

    pub fn with_jobs(&mut self, jobs: Entity<BackgroundJobs>) {
        self.jobs = jobs;
    }

    pub(super) fn load_saved(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.saved();
        self.tracked(
            copy::JOB_LOADING_SAVED.as_str(),
            copy::SAVED_LOAD_FAILED,
            loading,
            |panel, snapshot, cx| {
                let notices = panel.saved.apply_snapshot(snapshot);
                panel.messages.update(cx, |messages, cx| {
                    messages.report_saved_rejections(&notices, cx);
                });
                if panel.saved.drop_stale_confirmation() {
                    let missing = Error::Validation { reason: copy::SAVED_VIEW_MISSING.to_owned() };
                    panel.report_error(copy::SAVED_INVALID.as_str(), &missing, cx);
                }
                cx.notify();
            },
            cx,
        );
    }

    pub fn saved_action(&mut self, action: SavedAction, cx: &mut Context<Self>) {
        if !matches!(action, SavedAction::OpenHeaderMenu(_)) {
            self.header_menu = None;
        }
        match action {
            SavedAction::LoadMore(bucket) => self.load_more(bucket, cx),
            SavedAction::OpenChecks(key) => self.open_checks(&key, cx),
            SavedAction::SetScope(filter) => self.set_filter(filter, cx),
            SavedAction::OpenHeaderMenu(menu) => {
                self.saved_action(SavedAction::CloseFilters, cx);
                self.header_menu = Some(menu);
            }
            SavedAction::SetSort(sort) => {
                self.sort = sort;
                self.rebuild(cx);
                cx.notify();
            }
            SavedAction::SetState(state) => {
                self.state_filter = state;
                self.pull_requests = None;
                self.reload(false, cx);
            }
            SavedAction::CloseHeaderMenu => {}
            SavedAction::ToggleDrafts => self.saved.toggle_draft_drafts(),
            SavedAction::ClearFilter => {
                self.inbox_filter = dashboard_default_filter();
                self.saved.set_applied(None);
                self.saved.close_filters();
                self.pull_requests = None;
                self.reload(false, cx);
            }
            SavedAction::ToggleFilters => self.toggle_filters(cx),
            SavedAction::ToggleDeferred => {
                self.show_deferred = !self.show_deferred;
                self.rebuild(cx);
                cx.notify();
            }
            SavedAction::ToggleStack(key) => {
                if !self.collapsed_stacks.remove(&key) {
                    self.collapsed_stacks.insert(key);
                }
            }
            SavedAction::CloseFilters => {
                if self.saved.draft().is_none_or(|draft| draft.menu.is_none()) {
                    self.saved.close_filters();
                }
            }
            SavedAction::ApplyFilter => self.apply_draft_filter(cx),
            SavedAction::RemoveChip(target) => match without_chip(&self.inbox_filter, target) {
                Ok(filter) => {
                    self.inbox_filter = filter;
                    self.saved.set_applied(None);
                    self.pull_requests = None;
                    self.reload(false, cx);
                }
                Err(error) => self.report_error(copy::SAVED_INVALID.as_str(), &error, cx),
            },
            SavedAction::SaveFilterAsView => {
                self.saved.close_filters();
                if let Err(error) = self.saved.begin_view(&self.inbox_filter) {
                    self.report_error(copy::SAVED_INVALID.as_str(), &error, cx);
                }
            }
            SavedAction::BeginNaming => self.saved.begin_naming(),
            SavedAction::SubmitNaming => self.submit_naming(cx),
            SavedAction::CancelNaming => self.saved.cancel_naming(),
            SavedAction::Type(field, text) => {
                if let Err(error) = self.saved.set_text(field, text) {
                    self.report_error(copy::SAVED_INVALID.as_str(), &error, cx);
                }
            }
            SavedAction::Apply(kind, id) => self.apply_saved(kind, &id, cx),
            SavedAction::Edit(id) => self.edit_saved_view(&id, cx),
            SavedAction::AskDelete(kind, id) => self.saved.ask_delete(kind, id),
            SavedAction::ConfirmDelete => self.confirm_delete(cx),
            SavedAction::CancelDelete => {
                self.saved.take_confirmed();
            }
            SavedAction::NewView => {
                self.saved.close_filters();
                if let Err(error) = self.saved.begin_view(&dashboard_default_filter()) {
                    self.report_error(copy::SAVED_INVALID.as_str(), &error, cx);
                }
            }
            SavedAction::SetRaw(raw) => self.try_edit_view(cx, |editor| editor.set_raw(raw)),
            SavedAction::SetAny(any) => self.edit_view(cx, |editor| editor.any = any),
            SavedAction::AddClause => self.edit_view(cx, ViewEditor::add_clause),
            SavedAction::RemoveClause(index) => {
                self.try_edit_view(cx, |editor| editor.remove_clause(index));
            }
            SavedAction::OpenMenu(index) => self.edit_view(cx, |editor| {
                editor.menu = (editor.menu != Some(index)).then_some(index);
            }),
            SavedAction::CloseMenu => self.edit_view(cx, |editor| editor.menu = None),
            SavedAction::PickField(index, field) => {
                self.try_edit_view(cx, |editor| editor.set_field(index, field));
            }
            SavedAction::ToggleNegated(index) => {
                self.try_edit_view(cx, |editor| editor.toggle_negated(index));
            }
            SavedAction::Preview => self.preview_view(cx),
            SavedAction::SaveView => self.save_view(cx),
            SavedAction::CancelEditor => self.saved.close_editor(),
            SavedAction::MoveView(id, direction) => self.move_view(&id, direction, cx),
            SavedAction::RemoveInvalid(index) => {
                self.try_edit_view(cx, |editor| editor.remove_invalid(index));
            }
            SavedAction::RepairInvalid(index) => {
                self.try_edit_view(cx, |editor| editor.repair_invalid(index));
            }
        }
        cx.notify();
    }

    fn edit_saved_view(&mut self, id: &str, cx: &mut Context<Self>) {
        self.saved.close_filters();
        match self.saved.edit_view(id) {
            Ok(reasons) => {
                for reason in reasons {
                    self.report_error(copy::SAVED_INVALID_CLAUSE, &reason, cx);
                }
            }
            Err(error) => self.report_error(copy::SAVED_INVALID.as_str(), &error, cx),
        }
    }

    pub(super) fn saved_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(field) = self.saved.focused() else {
            return;
        };
        match event.keystroke.key.as_str() {
            KEY_DOWN if field == SavedField::List => self.saved.step_active(ViewMove::Down),
            KEY_UP if field == SavedField::List => self.saved.step_active(ViewMove::Up),
            KEY_ENTER if field == SavedField::List => match self.saved.active_row() {
                Some(row) if row.applicable => self.apply_saved(SavedKind::View, &row.id, cx),
                Some(row) if row.editable => self.edit_saved_view(&row.id, cx),
                Some(_) | None => {}
            },
            KEY_ESCAPE => self.saved.focus(None),
            _ => {}
        }
        cx.notify();
    }

    fn edit_view(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ViewEditor)) {
        self.try_edit_view(cx, |editor| {
            change(editor);
            Ok(())
        });
    }

    fn try_edit_view(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut ViewEditor) -> Result<()>,
    ) {
        if let Err(error) = self.saved.clause_editor().and_then(change) {
            self.report_error(copy::SAVED_INVALID.as_str(), &error, cx);
        }
    }

    fn toggle_filters(&mut self, cx: &mut Context<Self>) {
        if self.saved.draft().is_some() {
            self.saved.close_filters();
        } else {
            self.saved.close_editor();
            if let Err(error) = self.saved.open_filters(&self.inbox_filter) {
                self.report_error(copy::SAVED_INVALID.as_str(), &error, cx);
            }
        }
    }

    fn apply_draft_filter(&mut self, cx: &mut Context<Self>) {
        match self.saved.draft_filter() {
            Ok(filter) => {
                self.inbox_filter = filter;
                self.saved.set_applied(None);
                self.saved.close_filters();
                self.pull_requests = None;
                self.reload(false, cx);
            }
            Err(error) => self.report_error(copy::SAVED_INVALID.as_str(), &error, cx),
        }
    }

    fn move_view(&mut self, id: &str, direction: ViewMove, cx: &mut Context<Self>) {
        let Some(account) = self.account_for_view(Some(id), cx) else {
            return;
        };
        match self.saved.moved_order(id, direction) {
            Ok(ordered) => {
                let reordering = self.runtime.reorder_views(account, ordered);
                self.tracked(
                    copy::JOB_REORDERING_VIEWS.as_str(),
                    copy::SAVED_REORDER_FAILED,
                    reordering,
                    |panel, (), cx| panel.load_saved(cx),
                    cx,
                );
            }
            Err(error) => self.report_error(copy::SAVED_REORDER_FAILED, &error, cx),
        }
    }

    pub fn saved_view_rows(&self) -> Vec<SavedRow> {
        self.saved.rows(SavedKind::View)
    }

    fn apply_saved(&mut self, kind: SavedKind, id: &str, cx: &mut Context<Self>) {
        match self.saved.filter_for(kind, id, self.inbox_filter.include_drafts) {
            Some(filter) => {
                self.inbox_filter = filter;
                self.leave_multiplan();
                self.local_selected = false;
                self.saved.set_applied(Some((kind, id.to_owned())));
                if kind == SavedKind::View {
                    self.saved.move_cursor_to(id);
                    self.saved.focus(Some(SavedField::List));
                }
                self.pull_requests = None;
                self.reload(false, cx);
            }
            None => {
                let missing = Error::Validation { reason: copy::SAVED_VIEW_MISSING.to_owned() };
                self.report_error(copy::SAVED_INVALID.as_str(), &missing, cx);
            }
        }
    }

    fn account_for_view(&self, id: Option<&str>, cx: &mut Context<Self>) -> Option<String> {
        let account = self.saved.account_for_view(id).map(str::to_owned);
        if account.is_none() {
            let missing = Error::Validation { reason: copy::SAVED_NO_ACCOUNT_FOR_SAVE.to_owned() };
            self.report_error(copy::SAVED_INVALID.as_str(), &missing, cx);
        }
        account
    }

    fn submit_naming(&mut self, cx: &mut Context<Self>) {
        match self.saved.filter_input(self.inbox_filter.clone()) {
            Ok(input) => {
                let saving = self.runtime.save_filter(input);
                self.tracked(
                    copy::JOB_SAVING_FILTER.as_str(),
                    copy::SAVED_SAVE_FAILED,
                    saving,
                    |panel, (), cx| {
                        panel.saved.cancel_naming();
                        panel.load_saved(cx);
                    },
                    cx,
                );
            }
            Err(error) => self.report_error(copy::SAVED_INVALID.as_str(), &error, cx),
        }
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some((kind, id)) = self.saved.take_confirmed() else {
            return;
        };
        let deleting = match kind {
            SavedKind::Filter => self.runtime.delete_filter(id),
            SavedKind::View => {
                let Some(account) = self.account_for_view(Some(&id), cx) else {
                    return;
                };
                self.runtime.delete_view(account, id)
            }
        };
        self.tracked(
            copy::JOB_DELETING_SAVED.as_str(),
            copy::SAVED_DELETE_FAILED,
            deleting,
            |panel, (), cx| panel.load_saved(cx),
            cx,
        );
    }

    fn save_view(&mut self, cx: &mut Context<Self>) {
        let editing = self.saved.editing_view_id().map(str::to_owned);
        let Some(account) = self.account_for_view(editing.as_deref(), cx) else {
            return;
        };
        match self.saved.view_input() {
            Ok(input) => {
                let saving = self.runtime.save_view(account, input);
                self.tracked(
                    copy::JOB_SAVING_VIEW.as_str(),
                    copy::SAVED_SAVE_FAILED,
                    saving,
                    |panel, (), cx| {
                        panel.saved.close_editor();
                        panel.load_saved(cx);
                    },
                    cx,
                );
            }
            Err(error) => self.report_error(copy::SAVED_INVALID.as_str(), &error, cx),
        }
    }

    fn preview_view(&mut self, cx: &mut Context<Self>) {
        let editing = self.saved.editing_view_id().map(str::to_owned);
        let Some(account) = self.account_for_view(editing.as_deref(), cx) else {
            return;
        };
        match self.saved.editor_required().and_then(|editor| editor.query()) {
            Ok(query) => {
                let previewing = self.runtime.preview_view(account, query.clone());
                self.tracked(
                    copy::JOB_PREVIEWING_VIEW.as_str(),
                    copy::SAVED_PREVIEW_FAILED,
                    previewing,
                    |panel, found, cx| {
                        if let Err(error) = panel
                            .saved
                            .editor_required()
                            .map(|editor| editor.record_preview(query, found))
                        {
                            panel.report_error(copy::SAVED_PREVIEW_FAILED, &error, cx);
                        }
                        cx.notify();
                    },
                    cx,
                );
            }
            Err(error) => self.report_error(copy::SAVED_INVALID.as_str(), &error, cx),
        }
    }

    fn tracked<T: 'static>(
        &self,
        label: &'static str,
        failure: impl Into<Caption>,
        work: impl Future<Output = Result<T>> + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let failure: Caption = failure.into();
        self.spawn_tracked(label, work, cx, move |panel, outcome, cx| match outcome {
            Ok(value) => apply(panel, value, cx),
            Err(error) => panel.report_error(failure, &error, cx),
        });
    }
}
