use std::collections::BTreeSet;
use std::time::SystemTime;

use gitvane_core::dependency_local::ReleaseFetch;
use gpui::{
    App, ClipboardItem, Context, Div, InteractiveElement, KeyDownEvent, MouseButton,
    MouseDownEvent, Stateful, Window, div, point, px,
};
use shared_errors::{Error, Result};
use shared_types::{DependencyInsight, DependencyInventoryOutcome, PolicyGroup};

use super::insights::draft_field;
use super::{DiffSlot, RepositoryState, RepositoryView};
use crate::atoms::{FieldKey, edited_query, field_key, scrolled_rows, scrolled_top, viewport_rows};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_SEARCH_ID, DEPENDENCIES_TABLE_ID, DEPENDENCY_POLICY_FORM_ID, KEY_DOWN, KEY_ENTER,
    KEY_ESCAPE, KEY_UP,
};
use crate::messages::{MessageKey, MessageKind, MessageSeverity};
use crate::model::{
    DependencyAction, DependencyInsightsModel, DependencySelection, DependencyStep, RefSide,
    RepositorySubview, day_label, epoch_day,
};
use crate::organisms::{
    DependencyInventoryPanel, DependencySidebar, PolicyHost, dependency_delta_pane,
    dependency_detail_pane, dependency_inventory_panel, dependency_sidebar,
};
use crate::runtime::{DependencyDetailRequest, PolicyChange, PolicyOutcome};
use crate::theme;

const DEPENDENCY_PARTIAL_GROUP: &str = "repository-dependency-partial";
const DEPENDENCY_LOCKFILE_GROUP: &str = "repository-dependency-lockfile";
const COMPARED_REVISIONS_SEPARATOR: &str = "..";

impl RepositoryView {
    pub(super) fn load_dependency_inventory(&mut self, cx: &mut Context<Self>) {
        self.start_dependency_refresh(cx);
        let load = self.history_deps_mut().begin_inventory();
        let reading = self.runtime.dependency_inventory(self.path.clone(), load.head);
        let generation = load.generation;
        self.spawn_tracked(
            copy::JOB_LOADING_DEPENDENCY_INVENTORY,
            reading,
            cx,
            move |view, outcome, cx| {
                let notices = match &outcome {
                    Ok(DependencyInventoryOutcome::Ready(read))
                        if view.history_deps().inventory_admits(generation) =>
                    {
                        read.notices.iter().map(copy::dependency_notice_line).collect()
                    }
                    _ => Vec::new(),
                };
                let mut direct = None;
                view.settle_dependency_load(
                    outcome,
                    copy::DEPENDENCY_INVENTORY_FAILED,
                    |model, outcome| {
                        direct = model.apply_inventory(generation, outcome);
                        None
                    },
                    move |model| model.fail_inventory(generation),
                    cx,
                );
                view.report_dependency_notices(&notices, cx);
                if let Some(direct) = direct {
                    view.load_dependency_releases(generation, direct, cx);
                }
            },
        );
        self.load_dependency_compare(cx);
        self.load_dependency_policies(cx);
    }

    fn report_dependency_notices(&mut self, lines: &[String], cx: &mut Context<Self>) {
        if lines.is_empty() {
            return;
        }
        let key = MessageKey {
            group: self.notice_group(DEPENDENCY_LOCKFILE_GROUP),
            kind: MessageKind::DependencyLockfileNotice,
            code: Some(lines.join("\n")),
        };
        let repository = Some(self.repository_label.clone());
        self.messages.update(cx, |messages, cx| {
            messages.push_keyed_in(
                key,
                MessageSeverity::Warning,
                repository,
                copy::DEPENDENCY_LOCKFILE_NOTICE,
                Some(lines.join("\n")),
                cx,
            )
        });
    }

    fn load_dependency_policies(&mut self, cx: &mut Context<Self>) {
        let generation = self.history_deps_mut().begin_policies();
        let reading = self.runtime.dependency_policies(&self.path);
        self.spawn_tracked(
            copy::JOB_LOADING_DEPENDENCY_POLICIES,
            reading,
            cx,
            move |view, outcome, cx| {
                view.settle_dependency_load(
                    outcome,
                    copy::DEPENDENCY_POLICIES_FAILED,
                    |model, state| {
                        model.apply_policies(generation, state, epoch_day(SystemTime::now()));
                        None
                    },
                    move |model| model.policies_current(generation),
                    cx,
                );
            },
        );
    }

    fn load_dependency_releases(
        &mut self,
        generation: u64,
        direct: Vec<DependencyInsight>,
        cx: &mut Context<Self>,
    ) {
        if !self.history_deps_mut().inventory_admits(generation) {
            return;
        }
        let latest = self.history_deps_mut().inventory_latest();
        let fetching = self.runtime.dependency_releases(&self.path, direct, latest, generation);
        self.spawn_tracked(
            copy::JOB_FETCHING_DEPENDENCY_RELEASES,
            fetching,
            cx,
            move |view, outcome, cx| {
                if !view.history_deps_mut().inventory_admits(generation) {
                    return;
                }
                match outcome {
                    Ok(fetch) => {
                        let (incident, policy_failure) = match &fetch {
                            ReleaseFetch::Fetched(fetched) => {
                                (fetched.incident(), fetched.policy_failure.clone())
                            }
                            ReleaseFetch::Offline => (None, None),
                        };
                        view.history_deps_mut().apply_releases(generation, fetch);
                        if let Some(error) = incident {
                            view.report_operation_error(
                                copy::DEPENDENCY_RELEASES_FAILED,
                                &error,
                                cx,
                            );
                        }
                        if let Some(error) = policy_failure {
                            view.report_operation_error(copy::DEPENDENCY_POLICY_FAILED, &error, cx);
                        }
                    }
                    Err(error) => {
                        view.report_operation_error(copy::DEPENDENCY_RELEASES_FAILED, &error, cx);
                    }
                }
            },
        );
    }

    fn load_dependency_compare(&mut self, cx: &mut Context<Self>) {
        let Some(load) = self.history_deps_mut().begin_compare() else {
            return;
        };
        let compared = format!("{}{COMPARED_REVISIONS_SEPARATOR}{}", load.base, load.head);
        let comparing = self.runtime.dependency_compare(self.path.clone(), load.base, load.head);
        let generation = load.generation;
        self.spawn_tracked(
            copy::JOB_COMPARING_DEPENDENCIES,
            comparing,
            cx,
            move |view, outcome, cx| {
                view.settle_dependency_load(
                    outcome,
                    copy::DEPENDENCY_COMPARE_FAILED,
                    move |model, outcome| {
                        model.apply_compare(generation, outcome);
                        None
                    },
                    move |model| model.fail_compare(generation),
                    cx,
                );
                if view.history_deps_mut().compare_is_partial() {
                    let key = MessageKey {
                        group: view.notice_group(DEPENDENCY_PARTIAL_GROUP),
                        kind: MessageKind::DependencyComparePartial,
                        code: Some(compared),
                    };
                    let repository = Some(view.repository_label.clone());
                    view.messages.update(cx, |messages, cx| {
                        messages.push_keyed_in(
                            key,
                            MessageSeverity::Warning,
                            repository,
                            copy::DEPENDENCY_PARTIAL_TITLE,
                            Some(copy::DEPENDENCY_PARTIAL.to_owned()),
                            cx,
                        )
                    });
                }
            },
        );
    }

    fn load_dependency_selection(
        &mut self,
        selection: DependencySelection,
        scan: bool,
        cx: &mut Context<Self>,
    ) {
        let generation = selection.generation;
        let reading = self.runtime.dependency_inventory_detail(DependencyDetailRequest {
            path: self.path.clone(),
            head: selection.head.clone(),
            base: selection.base,
            manifest: selection.manifest,
            scan,
        });
        let label = if scan {
            copy::JOB_SCANNING_DEPENDENCIES
        } else {
            copy::JOB_LOADING_DEPENDENCY_DETAIL
        };
        self.spawn_tracked(label, reading, cx, move |view, outcome, cx| {
            view.settle_dependency_load(
                outcome,
                copy::DEPENDENCY_DETAIL_FAILED,
                move |model, detail| model.apply_selection_detail(generation, scan, detail),
                move |model| model.fail_selection_detail(generation),
                cx,
            )
        });
        let origin_generation = selection.origin_generation;
        let finding =
            self.runtime.dependency_origin(self.path.clone(), selection.head, selection.identity);
        self.spawn_tracked(
            copy::JOB_LOADING_DEPENDENCY_ORIGIN,
            finding,
            cx,
            move |view, outcome, cx| {
                view.settle_dependency_load(
                    outcome,
                    copy::DEPENDENCY_ORIGIN_FAILED,
                    move |model, outcome| {
                        model.apply_origin(origin_generation, outcome);
                        None
                    },
                    move |model| model.fail_origin(origin_generation),
                    cx,
                )
            },
        );
    }

    fn settle_dependency_load<T>(
        &mut self,
        outcome: Result<T>,
        failure: &'static str,
        apply: impl FnOnce(&mut DependencyInsightsModel, T) -> Option<Vec<String>>,
        fail: impl FnOnce(&mut DependencyInsightsModel) -> bool,
        cx: &mut Context<Self>,
    ) {
        let model = self.history_deps_mut();
        match outcome {
            Ok(value) => {
                let reasons = apply(model, value);
                self.report_dependency_failure(reasons, cx);
            }
            Err(error) => {
                if fail(model) {
                    self.report_operation_error(failure, &error, cx);
                }
            }
        }
        cx.notify();
    }

    fn dependency_ref_choices(&self) -> Vec<String> {
        let RepositoryState::Ready(data) = &self.state else {
            return Vec::new();
        };
        let named: BTreeSet<&str> = data
            .branches
            .iter()
            .map(|branch| branch.name.as_str())
            .chain(data.tags.listed().into_iter().flatten().map(String::as_str))
            .filter(|name| *name != copy::DEPENDENCY_REVISION_HEAD)
            .collect();
        std::iter::once(copy::DEPENDENCY_REVISION_HEAD).chain(named).map(str::to_owned).collect()
    }

    fn history_deps(&self) -> &DependencyInsightsModel {
        self.dependencies_in(DiffSlot::History)
    }

    fn history_deps_mut(&mut self) -> &mut DependencyInsightsModel {
        self.dependencies_mut(DiffSlot::History)
    }

    pub(super) fn dependency_tab_active(&self) -> bool {
        self.subview == RepositorySubview::Dependencies
    }

    pub(super) fn dependency_tab_action(
        &mut self,
        action: DependencyAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            DependencyAction::ToggleFacet(value) => {
                self.history_deps_mut().toggle_facet(value);
                self.reset_dependency_scroll();
            }
            DependencyAction::ClearFilters => {
                self.history_deps_mut().clear_filters();
                self.reset_dependency_scroll();
            }
            DependencyAction::RevealRow(key) => {
                if let Some(selection) = self.history_deps_mut().reveal_row(key) {
                    self.load_dependency_selection(selection, false, cx);
                }
            }
            DependencyAction::ToggleCompare => {
                let restored = self.history_deps_mut().toggle_compare();
                if let Some(selection) = restored {
                    self.load_dependency_selection(selection, false, cx);
                }
                self.load_dependency_compare(cx);
            }
            DependencyAction::SetRefMenu(menu) => {
                let menu = menu.map(|side| (side, self.dependency_ref_choices()));
                self.history_deps_mut().set_ref_menu(menu);
            }
            DependencyAction::PickRef(index) => match self.history_deps_mut().pick_ref(index) {
                Some(RefSide::Base) => self.load_dependency_compare(cx),
                Some(RefSide::Head) => self.load_dependency_inventory(cx),
                None => {}
            },
            DependencyAction::SwapRefs => {
                if self.history_deps_mut().swap_refs() {
                    self.load_dependency_inventory(cx);
                }
            }
            DependencyAction::ToggleSidebar => self.history_deps_mut().toggle_sidebar(),
            DependencyAction::ToggleGroupByRisk => self.history_deps_mut().toggle_group_by_risk(),
            DependencyAction::ScanManifests => self.load_dependency_inventory(cx),
            DependencyAction::SortBy(column) => {
                self.history_deps_mut().sort_by(column);
                self.reset_dependency_scroll();
            }
            DependencyAction::ToggleGroup(group) => {
                self.history_deps_mut().toggle_group(group);
                self.reset_dependency_scroll();
            }
            DependencyAction::MoveSelection(step) => {
                let model = self.history_deps_mut();
                if model.comparing_deltas() {
                    if let Some(line) = model.step_delta(step) {
                        self.scroll_dependency_line_into_view(line);
                    }
                } else if let Some((line, selection)) = model.step_selection(step) {
                    self.scroll_dependency_line_into_view(line);
                    self.load_dependency_selection(selection, false, cx);
                }
            }
            DependencyAction::OpenRowMenu(key) => self.history_deps_mut().open_menu(key),
            DependencyAction::CloseRowMenu => self.history_deps_mut().close_menu(),
            DependencyAction::CopyPackageUrl(key) => {
                let model = self.history_deps_mut();
                model.close_menu();
                if let Some(url) = model.package_url(key) {
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                }
            }
            DependencyAction::SelectRow(key) => {
                self.history_deps_mut().close_menu();
                if let Some(selection) = self.history_deps_mut().select_row(key) {
                    self.load_dependency_selection(selection, false, cx);
                }
            }
            DependencyAction::RowPolicy(key, kind) => {
                let model = self.history_deps_mut();
                model.close_menu();
                let Some(selection) = model.select_row(key) else {
                    return;
                };
                let opened = model.open_policy_form(kind);
                self.dependency_policy_focus_pending = opened.is_ok();
                self.load_dependency_selection(selection, false, cx);
                if let Err(error) = opened {
                    self.report_operation_error(copy::DEPENDENCY_POLICY_OPEN_FAILED, &error, cx);
                }
            }
            DependencyAction::CloseDetail => self.history_deps_mut().dismiss_selection(),
            DependencyAction::Refresh | DependencyAction::Scan => {
                let scan =
                    action == DependencyAction::Scan || self.history_deps().selection_scanned();
                if let Some(selection) = self.history_deps_mut().reload_selection(scan) {
                    self.load_dependency_selection(selection, scan, cx);
                }
            }
            DependencyAction::OpenOrigin => {
                let commit = self.history_deps().origin_commit().map(str::to_owned);
                if let Some(commit) = commit {
                    self.show_subview(RepositorySubview::History, cx);
                    self.reveal_commit(&commit, cx);
                }
            }
            DependencyAction::OpenPolicyForm(kind) => {
                let was_open = self.history_deps().policy_field_text().is_some();
                self.dependency_policy_focus_pending = !was_open;
                if let Err(error) = self.history_deps_mut().open_policy_form(kind) {
                    self.report_operation_error(copy::DEPENDENCY_POLICY_OPEN_FAILED, &error, cx);
                }
            }
            DependencyAction::CancelPolicyForm => self.history_deps_mut().cancel_policy_form(),
            DependencyAction::SetPolicyScope(scope) => {
                self.history_deps_mut().set_policy_scope(scope);
            }
            DependencyAction::SetPolicyDays(days) => self.history_deps_mut().set_policy_days(days),
            DependencyAction::TogglePolicyAcknowledged => {
                self.history_deps_mut().toggle_policy_acknowledged();
            }
            DependencyAction::FocusPolicyField(field) => {
                self.history_deps_mut().focus_policy_field(field);
            }
            DependencyAction::SavePolicy => self.save_dependency_policy(cx),
            DependencyAction::ExtendPolicy(index) => self.change_listed_policy(
                index,
                (PolicyChange::Extend, copy::DEPENDENCY_POLICY_EXTEND_FAILED),
                cx,
            ),
            DependencyAction::RemovePolicy(index) => self.change_listed_policy(
                index,
                (PolicyChange::Remove, copy::DEPENDENCY_POLICY_REMOVE_FAILED),
                cx,
            ),
            DependencyAction::SyncCorpus
            | DependencyAction::OpenSettings
            | DependencyAction::OpenConfig
            | DependencyAction::CloseConfig
            | DependencyAction::PickConfigTab(_)
            | DependencyAction::WriteConfig => {}
        }
    }

    fn save_dependency_policy(&mut self, cx: &mut Context<Self>) {
        let Some(identity) = self.identity.as_ref() else {
            let missing =
                Error::Validation { reason: copy::DEPENDENCY_POLICY_IDENTITY_MISSING.to_owned() };
            self.report_operation_error(copy::DEPENDENCY_POLICY_SAVE_FAILED, &missing, cx);
            return;
        };
        let today = epoch_day(SystemTime::now());
        match self.history_deps().policy_draft(&identity.name, today) {
            Ok(draft) => self.change_dependency_policy(PolicyChange::Save(draft), cx),
            Err(error) => {
                self.report_operation_error(copy::DEPENDENCY_POLICY_SAVE_FAILED, &error, cx);
            }
        }
    }

    fn change_listed_policy(
        &mut self,
        index: usize,
        (change, failure): (fn(PolicyGroup) -> PolicyChange, &'static str),
        cx: &mut Context<Self>,
    ) {
        match self.history_deps().policy_group(index) {
            Ok(group) => self.change_dependency_policy(change(group), cx),
            Err(error) => self.report_operation_error(failure, &error, cx),
        }
    }

    fn change_dependency_policy(&mut self, change: PolicyChange, cx: &mut Context<Self>) {
        let (job, failure) = match change {
            PolicyChange::Save(_) => {
                (copy::JOB_SAVING_DEPENDENCY_POLICY, copy::DEPENDENCY_POLICY_SAVE_FAILED)
            }
            PolicyChange::Remove(_) => {
                (copy::JOB_REMOVING_DEPENDENCY_POLICY, copy::DEPENDENCY_POLICY_REMOVE_FAILED)
            }
            PolicyChange::Extend(_) => {
                (copy::JOB_EXTENDING_DEPENDENCY_POLICY, copy::DEPENDENCY_POLICY_EXTEND_FAILED)
            }
        };
        let today = epoch_day(SystemTime::now());
        let updating = self.runtime.dependency_policy_update(&self.path, change, today);
        self.spawn_tracked(job, updating, cx, move |view, outcome, cx| {
            let announced = outcome.and_then(|outcome| match outcome {
                PolicyOutcome::Saved => {
                    view.history_deps_mut().cancel_policy_form();
                    Ok(copy::DEPENDENCY_POLICY_SAVED.to_owned())
                }
                PolicyOutcome::Removed => Ok(copy::DEPENDENCY_POLICY_REMOVED.to_owned()),
                PolicyOutcome::Extended(day) => day_label(day)
                    .map(|date| copy::dependency_policy_extended(&date))
                    .ok_or_else(|| Error::Validation {
                        reason: copy::DEPENDENCY_POLICY_DAY_UNREPRESENTABLE.to_owned(),
                    }),
            });
            match announced {
                Ok(line) => {
                    view.announce(line, cx);
                    view.load_dependency_policies(cx);
                }
                Err(error) => view.report_operation_error(failure, &error, cx),
            }
            cx.notify();
        });
    }

    fn dependency_policy_host<'a>(
        &'a self,
        window: &Window,
        cx: &'a Context<Self>,
    ) -> PolicyHost<'a> {
        let focus = self.dependency_form_focus.clone();
        let focused = focus.is_focused(window);
        let target = focus.clone();
        let editing = focus.clone();
        let element = div()
            .id(DEPENDENCY_POLICY_FORM_ID)
            .track_focus(&focus)
            .tab_index(0)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _: &MouseDownEvent, window, cx| window.focus(&target, cx)),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if !editing.is_focused(window) {
                    return;
                }
                let key = {
                    let Some(text) = this.history_deps().policy_field_text() else {
                        return;
                    };
                    field_key(text, &event.keystroke, true, cx)
                };
                let model = this.history_deps_mut();
                match key {
                    FieldKey::Edit(text) => model.write_policy_field(text),
                    FieldKey::Next if model.advance_policy_field() => {}
                    FieldKey::Leave => window.blur(cx),
                    FieldKey::Next | FieldKey::Submit | FieldKey::Idle => return,
                }
                cx.stop_propagation();
                cx.notify();
            }));
        let app: &App = cx;
        PolicyHost { element, focused, focus: (&self.dependency_policy_focus, app) }
    }

    fn reset_dependency_scroll(&self) {
        self.dependency_scroll.set_offset(point(px(0.0), px(0.0)));
    }

    fn scroll_dependency_line_into_view(&self, line: usize) {
        let row_px = theme::DEPENDENCY_ROW_HEIGHT_PX;
        let top = scrolled_top(&self.dependency_scroll, row_px);
        let last_visible = top + viewport_rows(&self.dependency_scroll, row_px).saturating_sub(1);
        let target = if line < top {
            line
        } else if line > last_visible {
            line + 1 - (last_visible - top + 1)
        } else {
            return;
        };
        let offset = self.dependency_scroll.offset();
        self.dependency_scroll.set_offset(point(offset.x, px(-(target as f32 * row_px))));
    }

    fn dependency_table_frame(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let focus = self.dependency_table_focus.clone();
        let focus_on_press = || {
            let target = focus.clone();
            cx.listener(move |_, _: &MouseDownEvent, window, cx| window.focus(&target, cx))
        };
        div()
            .id(DEPENDENCIES_TABLE_ID)
            .track_focus(&focus)
            .tab_index(0)
            .on_mouse_down(MouseButton::Left, focus_on_press())
            .on_mouse_down(MouseButton::Right, focus_on_press())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let action = match event.keystroke.key.as_str() {
                    KEY_UP => DependencyAction::MoveSelection(DependencyStep::Previous),
                    KEY_DOWN => DependencyAction::MoveSelection(DependencyStep::Next),
                    KEY_ENTER => DependencyAction::MoveSelection(DependencyStep::Open),
                    KEY_ESCAPE => {
                        if this.history_deps_mut().clear_transient() {
                            cx.stop_propagation();
                            cx.notify();
                        }
                        return;
                    }
                    _ => return,
                };
                cx.stop_propagation();
                this.dependency_tab_action(action, cx);
                cx.notify();
            }))
    }

    fn dependency_search_field(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let text = self.history_deps().query();
        draft_field(
            DEPENDENCIES_SEARCH_ID,
            text,
            copy::DEPENDENCY_SEARCH_PLACEHOLDER,
            &self.dependency_search_focus,
            window,
            cx,
            move |this, event, cx| {
                if let Some(draft) = edited_query(this.history_deps().query(), &event.keystroke, cx)
                {
                    this.history_deps_mut().set_query(draft);
                    this.reset_dependency_scroll();
                    cx.notify();
                }
            },
        )
    }

    pub(super) fn dependencies_panel(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let handler = self.dependency_handler(cx);
        let model = self.history_deps();
        let scroll = &self.dependency_scroll;
        let view = model
            .inventory_view(|total| scrolled_rows(scroll, total, theme::DEPENDENCY_ROW_HEIGHT_PX));
        let comparing = model.comparing_refs();
        let search = self.dependency_search_field(window, cx);
        let detail = match model.delta_detail_view() {
            Some(delta) => Some(dependency_delta_pane(&delta, &handler)),
            None => model.selection_view().map(|selection| {
                dependency_detail_pane(
                    &selection,
                    Some(self.dependency_policy_host(window, cx)),
                    &handler,
                )
            }),
        };
        let sidebar = model.sidebar_open().then(|| {
            dependency_sidebar(
                DependencySidebar {
                    view: &view,
                    comparing,
                    group_by_risk: model.grouping_by_risk(),
                    refs: model.refs_view(),
                    config_available: model.config_available(),
                },
                &handler,
            )
        });
        let table = self.dependency_table_frame(cx);
        dependency_inventory_panel(
            DependencyInventoryPanel { view: &view, scroll, table, search, sidebar, detail },
            &handler,
        )
    }
}
