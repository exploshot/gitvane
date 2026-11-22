use std::time::SystemTime;

use gitvane_core::dependency_local::ReleaseFetch;
use gpui::{
    ClipboardItem, Context, Div, FocusHandle, InteractiveElement, KeyDownEvent, MouseButton,
    MouseDownEvent, Stateful, Window, div, point, px,
};
use shared_errors::Result;
use shared_types::DependencyInsight;

use super::insights::draft_field;
use super::{DiffSlot, RepositoryView};
use crate::atoms::{edited_query, scrolled_rows, scrolled_top, viewport_rows};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_BASE_ID, DEPENDENCIES_HEAD_ID, DEPENDENCIES_SEARCH_ID, DEPENDENCIES_TABLE_ID,
    KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_UP,
};
use crate::messages::{MessageKey, MessageKind, MessageSeverity};
use crate::model::{
    DependencyAction, DependencyInsightsModel, DependencySelection, DependencyStep,
    RepositorySubview, epoch_day,
};
use crate::organisms::{
    DependencyInventoryPanel, DependencySidebar, dependency_detail_pane,
    dependency_inventory_panel, dependency_sidebar,
};
use crate::runtime::DependencyDetailRequest;
use crate::theme;

const DEPENDENCY_PARTIAL_GROUP: &str = "repository-dependency-partial";
const COMPARED_REVISIONS_SEPARATOR: &str = "..";

struct DependencyField {
    id: &'static str,
    placeholder: &'static str,
    read: fn(&DependencyInsightsModel) -> &str,
    write: fn(&mut DependencyInsightsModel, String),
    submits: bool,
}

static SEARCH_FIELD: DependencyField = DependencyField {
    id: DEPENDENCIES_SEARCH_ID,
    placeholder: copy::DEPENDENCY_SEARCH_PLACEHOLDER,
    read: DependencyInsightsModel::query,
    write: DependencyInsightsModel::set_query,
    submits: false,
};

static BASE_FIELD: DependencyField = DependencyField {
    id: DEPENDENCIES_BASE_ID,
    placeholder: copy::DEPENDENCY_COMPARE_BASE_PLACEHOLDER,
    read: DependencyInsightsModel::base_draft,
    write: DependencyInsightsModel::set_base_draft,
    submits: true,
};

static HEAD_FIELD: DependencyField = DependencyField {
    id: DEPENDENCIES_HEAD_ID,
    placeholder: copy::DEPENDENCY_COMPARE_HEAD_PLACEHOLDER,
    read: DependencyInsightsModel::head_draft,
    write: DependencyInsightsModel::set_head_draft,
    submits: true,
};

impl RepositoryView {
    pub(super) fn load_dependency_inventory(&mut self, cx: &mut Context<Self>) {
        self.start_dependency_refresh(cx);
        let load = self.dependencies_mut(DiffSlot::History).begin_inventory();
        let reading = self.runtime.dependency_inventory(self.path.clone(), load.head);
        let generation = load.generation;
        self.spawn_tracked(
            copy::JOB_LOADING_DEPENDENCY_INVENTORY,
            reading,
            cx,
            move |view, outcome, cx| {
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
                if let Some(direct) = direct {
                    view.load_dependency_releases(generation, direct, cx);
                }
            },
        );
        self.load_dependency_compare(cx);
        self.load_dependency_policies(cx);
    }

    fn load_dependency_policies(&mut self, cx: &mut Context<Self>) {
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
                        model.apply_policies(state, epoch_day(SystemTime::now()));
                        None
                    },
                    |_| true,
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
        if !self.dependencies_mut(DiffSlot::History).inventory_admits(generation) {
            return;
        }
        let epoch = self.dependencies_mut(DiffSlot::History).release_epoch();
        let fetching = self.runtime.dependency_releases(direct, epoch);
        self.spawn_tracked(
            copy::JOB_FETCHING_DEPENDENCY_RELEASES,
            fetching,
            cx,
            move |view, outcome, cx| {
                if !view.dependencies_mut(DiffSlot::History).inventory_admits(generation) {
                    return;
                }
                match outcome {
                    Ok(fetch) => {
                        let incident = match &fetch {
                            ReleaseFetch::Fetched(fetched) => fetched.incident(),
                            ReleaseFetch::Offline => None,
                        };
                        view.dependencies_mut(DiffSlot::History).apply_releases(generation, fetch);
                        if let Some(error) = incident {
                            view.report_operation_error(
                                copy::DEPENDENCY_RELEASES_FAILED,
                                &error,
                                cx,
                            );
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
        let Some(load) = self.dependencies_mut(DiffSlot::History).begin_compare() else {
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
                if view.dependencies_mut(DiffSlot::History).compare_is_partial() {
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
        let model = self.dependencies_mut(DiffSlot::History);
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
                self.dependencies_mut(DiffSlot::History).toggle_facet(value);
                self.reset_dependency_scroll();
            }
            DependencyAction::ClearFilters => {
                self.dependencies_mut(DiffSlot::History).clear_filters();
                self.reset_dependency_scroll();
            }
            DependencyAction::RevealRow(key) => {
                if let Some(selection) = self.dependencies_mut(DiffSlot::History).reveal_row(key) {
                    self.load_dependency_selection(selection, false, cx);
                }
            }
            DependencyAction::ToggleCompare => {
                self.dependencies_mut(DiffSlot::History).toggle_compare();
                self.load_dependency_compare(cx);
            }
            DependencyAction::ToggleSidebar => {
                self.dependencies_mut(DiffSlot::History).toggle_sidebar();
            }
            DependencyAction::ToggleGroupByRisk => {
                self.dependencies_mut(DiffSlot::History).toggle_group_by_risk();
            }
            DependencyAction::ScanManifests => self.load_dependency_inventory(cx),
            DependencyAction::SortBy(column) => {
                self.dependencies_mut(DiffSlot::History).sort_by(column);
                self.reset_dependency_scroll();
            }
            DependencyAction::ToggleGroup(group) => {
                self.dependencies_mut(DiffSlot::History).toggle_group(group);
                self.reset_dependency_scroll();
            }
            DependencyAction::MoveSelection(step) => {
                let line = self.dependencies_mut(DiffSlot::History).move_cursor(step);
                if let Some(line) = line {
                    self.scroll_dependency_line_into_view(line);
                }
            }
            DependencyAction::OpenSelected => {
                if let Some(selection) = self.dependencies_mut(DiffSlot::History).select_cursor() {
                    self.load_dependency_selection(selection, false, cx);
                }
            }
            DependencyAction::OpenRowMenu(key) => {
                self.dependencies_mut(DiffSlot::History).open_menu(key);
            }
            DependencyAction::CloseRowMenu => {
                self.dependencies_mut(DiffSlot::History).close_menu();
            }
            DependencyAction::CopyPackageUrl(key) => {
                let model = self.dependencies_mut(DiffSlot::History);
                model.close_menu();
                if let Some(url) = model.package_url(key) {
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                }
            }
            DependencyAction::SelectRow(key) => {
                self.dependencies_mut(DiffSlot::History).close_menu();
                if let Some(selection) = self.dependencies_mut(DiffSlot::History).select_row(key) {
                    self.load_dependency_selection(selection, false, cx);
                }
            }
            DependencyAction::CloseDetail => {
                self.dependencies_mut(DiffSlot::History).dismiss_selection()
            }
            DependencyAction::Refresh | DependencyAction::Scan => {
                let scan = action == DependencyAction::Scan
                    || self.dependencies_in(DiffSlot::History).selection_scanned();
                if let Some(selection) =
                    self.dependencies_mut(DiffSlot::History).reload_selection(scan)
                {
                    self.load_dependency_selection(selection, scan, cx);
                }
            }
            DependencyAction::OpenOrigin => {
                let commit =
                    self.dependencies_in(DiffSlot::History).origin_commit().map(str::to_owned);
                if let Some(commit) = commit {
                    self.show_subview(RepositorySubview::History, cx);
                    self.reveal_commit(&commit, cx);
                }
            }
            DependencyAction::SyncCorpus
            | DependencyAction::OpenSettings
            | DependencyAction::OpenConfig
            | DependencyAction::CloseConfig
            | DependencyAction::PickConfigTab(_)
            | DependencyAction::WriteConfig => {}
        }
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
        let target = focus.clone();
        div()
            .id(DEPENDENCIES_TABLE_ID)
            .track_focus(&focus)
            .tab_index(0)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _: &MouseDownEvent, window, cx| window.focus(&target, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let action = match event.keystroke.key.as_str() {
                    KEY_UP => DependencyAction::MoveSelection(DependencyStep::Previous),
                    KEY_DOWN => DependencyAction::MoveSelection(DependencyStep::Next),
                    KEY_ENTER => DependencyAction::OpenSelected,
                    KEY_ESCAPE => DependencyAction::CloseRowMenu,
                    _ => return,
                };
                this.dependency_tab_action(action, cx);
                cx.notify();
            }))
    }

    fn dependency_field(
        &self,
        spec: &'static DependencyField,
        focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let DependencyField { id, placeholder, read, write, submits } = *spec;
        let text = read(self.dependencies_in(DiffSlot::History));
        draft_field(id, text, placeholder, focus, window, cx, move |this, event, cx| {
            if submits && event.keystroke.key == KEY_ENTER {
                this.load_dependency_inventory(cx);
                return;
            }
            let history = DiffSlot::History;
            if let Some(draft) =
                edited_query(read(this.dependencies_in(history)), &event.keystroke, cx)
            {
                write(this.dependencies_mut(history), draft);
                if !submits {
                    this.reset_dependency_scroll();
                }
                cx.notify();
            }
        })
    }

    pub(super) fn dependencies_panel(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let handler = self.dependency_handler(cx);
        let model = self.dependencies_in(DiffSlot::History);
        let scroll = &self.dependency_scroll;
        let view = model
            .inventory_view(|total| scrolled_rows(scroll, total, theme::DEPENDENCY_ROW_HEIGHT_PX));
        let comparing = model.comparing_refs();
        let search =
            self.dependency_field(&SEARCH_FIELD, &self.dependency_search_focus, window, cx);
        let refs = comparing.then(|| {
            (
                self.dependency_field(&BASE_FIELD, &self.dependency_base_focus, window, cx),
                self.dependency_field(&HEAD_FIELD, &self.dependency_head_focus, window, cx),
            )
        });
        let detail =
            model.selection_view().map(|selection| dependency_detail_pane(&selection, &handler));
        let sidebar = model.sidebar_open().then(|| {
            dependency_sidebar(
                DependencySidebar {
                    view: &view,
                    comparing,
                    group_by_risk: model.grouping_by_risk(),
                },
                &handler,
            )
        });
        let table = self.dependency_table_frame(cx);
        dependency_inventory_panel(
            DependencyInventoryPanel { view: &view, scroll, table, search, refs, sidebar, detail },
            &handler,
        )
    }
}
