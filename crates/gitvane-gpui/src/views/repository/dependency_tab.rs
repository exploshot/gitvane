use gitvane_core::dependency_local::DependencyDetail;
use gpui::prelude::*;
use gpui::{
    Context, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, Stateful, Window, point,
    px,
};
use shared_errors::Result;
use shared_types::{DependencyInventoryOutcome, DependencyOriginOutcome};

use super::{DiffSlot, RepositoryView};
use crate::atoms::{edited_query, scrolled_rows, search_field};
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_BASE_ID, DEPENDENCIES_HEAD_ID, DEPENDENCIES_SEARCH_ID, KEY_ENTER,
};
use crate::model::{
    DependencyAction, DependencyCompareOutcome, DependencyInsightsModel, DependencySelection,
    RepositorySubview,
};
use crate::organisms::{
    DependencyInventoryPanel, dependency_detail_pane, dependency_inventory_panel,
};
use crate::runtime::DependencyDetailRequest;
use crate::theme;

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
        let load = self.dependencies_mut(DiffSlot::History).begin_inventory();
        let reading = self.runtime.dependency_inventory(self.path.clone(), load.head);
        let generation = load.generation;
        self.spawn_tracked(
            copy::JOB_LOADING_DEPENDENCY_INVENTORY,
            reading,
            cx,
            move |view, outcome, cx| view.apply_dependency_inventory(generation, outcome, cx),
        );
        self.load_dependency_compare(cx);
    }

    fn apply_dependency_inventory(
        &mut self,
        generation: u64,
        outcome: Result<DependencyInventoryOutcome>,
        cx: &mut Context<Self>,
    ) {
        let model = self.dependencies_mut(DiffSlot::History);
        match outcome {
            Ok(outcome) => {
                model.apply_inventory(generation, outcome);
            }
            Err(error) => {
                if model.fail_inventory(generation) {
                    self.report_operation_error(copy::DEPENDENCY_INVENTORY_FAILED, &error, cx);
                }
            }
        }
        cx.notify();
    }

    fn load_dependency_compare(&mut self, cx: &mut Context<Self>) {
        let Some(load) = self.dependencies_mut(DiffSlot::History).begin_compare() else {
            return;
        };
        let comparing = self.runtime.dependency_compare(self.path.clone(), load.base, load.head);
        let generation = load.generation;
        self.spawn_tracked(
            copy::JOB_COMPARING_DEPENDENCIES,
            comparing,
            cx,
            move |view, outcome, cx| view.apply_dependency_compare(generation, outcome, cx),
        );
    }

    fn apply_dependency_compare(
        &mut self,
        generation: u64,
        outcome: Result<DependencyCompareOutcome>,
        cx: &mut Context<Self>,
    ) {
        let model = self.dependencies_mut(DiffSlot::History);
        match outcome {
            Ok(outcome) => {
                model.apply_compare(generation, outcome);
            }
            Err(error) => {
                if model.fail_compare(generation) {
                    self.report_operation_error(copy::DEPENDENCY_COMPARE_FAILED, &error, cx);
                }
            }
        }
        cx.notify();
    }

    fn load_dependency_selection(
        &mut self,
        selection: DependencySelection,
        scan: bool,
        cx: &mut Context<Self>,
    ) {
        let generation = selection.generation;
        let reading = self.runtime.dependency_detail(DependencyDetailRequest {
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
            view.apply_selection_detail(generation, scan, outcome, cx)
        });
        let origin_generation = selection.origin_generation;
        let finding =
            self.runtime.dependency_origin(self.path.clone(), selection.head, selection.identity);
        self.spawn_tracked(
            copy::JOB_LOADING_DEPENDENCY_ORIGIN,
            finding,
            cx,
            move |view, outcome, cx| view.apply_dependency_origin(origin_generation, outcome, cx),
        );
    }

    fn apply_selection_detail(
        &mut self,
        generation: u64,
        scan: bool,
        outcome: Result<DependencyDetail>,
        cx: &mut Context<Self>,
    ) {
        let model = self.dependencies_mut(DiffSlot::History);
        match outcome {
            Ok(detail) => {
                let reasons = model.apply_selection_detail(generation, scan, detail);
                self.report_dependency_failure(reasons, cx);
            }
            Err(error) => {
                if model.fail_selection_detail(generation) {
                    self.report_operation_error(copy::DEPENDENCY_DETAIL_FAILED, &error, cx);
                }
            }
        }
        cx.notify();
    }

    fn apply_dependency_origin(
        &mut self,
        generation: u64,
        outcome: Result<DependencyOriginOutcome>,
        cx: &mut Context<Self>,
    ) {
        let model = self.dependencies_mut(DiffSlot::History);
        match outcome {
            Ok(outcome) => {
                model.apply_origin(generation, outcome);
            }
            Err(error) => {
                if model.fail_origin(generation) {
                    self.report_operation_error(copy::DEPENDENCY_ORIGIN_FAILED, &error, cx);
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
            DependencyAction::PickEcosystem(ecosystem) => {
                self.dependencies_mut(DiffSlot::History).pick_ecosystem(ecosystem);
                self.reset_dependency_scroll();
            }
            DependencyAction::PickFilter(filter) => {
                self.dependencies_mut(DiffSlot::History).pick_filter(filter);
                self.reset_dependency_scroll();
            }
            DependencyAction::ToggleCompare => {
                self.dependencies_mut(DiffSlot::History).toggle_compare();
                self.load_dependency_compare(cx);
            }
            DependencyAction::SelectRow(key) => {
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
            DependencyAction::SyncCorpus | DependencyAction::OpenSettings => {}
        }
    }

    fn reset_dependency_scroll(&self) {
        self.dependency_scroll.set_offset(point(px(0.0), px(0.0)));
    }

    fn dependency_field(
        &self,
        spec: &'static DependencyField,
        focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let DependencyField { id, placeholder, read, write, submits } = *spec;
        let target = focus.clone();
        let text = read(self.dependencies_in(DiffSlot::History));
        search_field(id, text, placeholder, focus.is_focused(window))
            .debug_selector(move || id.to_owned())
            .track_focus(focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _: &MouseDownEvent, window, cx| window.focus(&target, cx)),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if submits && event.keystroke.key == KEY_ENTER {
                    this.load_dependency_inventory(cx);
                    return;
                }
                let draft =
                    edited_query(read(this.dependencies_in(DiffSlot::History)), &event.keystroke);
                if let Some(draft) = draft {
                    write(this.dependencies_mut(DiffSlot::History), draft);
                    if !submits {
                        this.reset_dependency_scroll();
                    }
                    cx.notify();
                }
            }))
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
        dependency_inventory_panel(
            DependencyInventoryPanel { view: &view, scroll, search, refs, comparing, detail },
            &handler,
        )
    }
}
