use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::SystemTime;
use texts::Caption;

use gitvane_core::dependency_local::{MatchedInventory, ReleaseFetch, ReleaseScan};
use gpui::{
    App, Context, Div, InteractiveElement, KeyDownEvent, ListOffset, MouseButton, MouseDownEvent,
    Stateful, div, px,
};
use shared_errors::{Error, Result};
use shared_types::{
    BumpTarget, DependencyCooldown, DependencyInsight, DependencyInventoryOutcome, PolicyGroup,
};

use super::{DiffSlot, LoadKind, RepositoryState, RepositoryView};
use crate::clipboard::copy_to_clipboard;
use crate::copy;
use crate::element_ids::{
    DEPENDENCIES_REF_FILTER_ID, DEPENDENCIES_SEARCH_ID, DEPENDENCIES_TABLE_ID,
    DEPENDENCY_POLICY_FORM_ID, KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_LEFT, KEY_RIGHT, KEY_UP,
};
use crate::messages::MessageKind;
use crate::model::{
    DependencyAction, DependencyInsightsModel, DependencySelection, DependencyStep, ExploreKind,
    Notice, RefSide, RepositorySubview, day_label, epoch_day, read_notices,
};
use crate::organisms::{
    DependencyInventoryPanel, DependencySidebar, LineSource, PolicyHost, PolicyTyped,
    dependency_delta_pane, dependency_detail_pane, dependency_inventory_panel, dependency_sidebar,
};
use crate::runtime::{DependencyDetailRequest, ReleaseSource};
use crate::views::open_external;
use gitvane_core::dependency_policy::{PolicyChange, PolicyOutcome};

const DEPENDENCY_NOTICE_GROUP: &str = "repository-dependency-notice";
const DEPENDENCY_PARTIAL_GROUP: &str = "repository-dependency-partial";

fn ready_notices(outcome: &DependencyInventoryOutcome) -> Option<Vec<Notice>> {
    match outcome {
        DependencyInventoryOutcome::Ready(read) => Some(read_notices(read)),
        DependencyInventoryOutcome::Unavailable { .. } => None,
    }
}

impl RepositoryView {
    pub(super) fn load_dependency_inventory(&mut self, cx: &mut Context<Self>) {
        self.start_dependency_refresh(cx);
        let load = self.history_deps_mut().begin_inventory();
        let generation = load.generation;
        self.show_stored_dependency_inventory(generation, load.head.clone(), cx);
        let reading = self.runtime.dependency_inventory(self.path.clone(), load.head);
        self.spawn_loading(
            copy::JOB_LOADING_DEPENDENCY_INVENTORY,
            reading,
            cx,
            move |view, outcome, cx| {
                let mut unmatched = None;
                view.settle_dependency_load(
                    outcome,
                    copy::DEPENDENCY_INVENTORY_FAILED,
                    |model, (shown, listed)| {
                        if model.inventory_admits(generation) {
                            let notices = ready_notices(&shown.outcome);
                            model.list_inventory(shown);
                            unmatched = Some((listed, notices));
                        }
                        None
                    },
                    move |model| model.fail_inventory(generation),
                    cx,
                );
                if let Some((listed, notices)) = unmatched {
                    view.match_dependency_inventory(generation, listed, notices, cx);
                }
            },
        );
        self.load_dependency_compare(cx);
        self.load_dependency_policies(cx);
    }

    fn show_stored_dependency_inventory(
        &mut self,
        generation: u64,
        head: String,
        cx: &mut Context<Self>,
    ) {
        let reading = self.runtime.stored_dependency_inventory(self.path.clone(), head);
        self.spawn_tracked(None, reading, cx, move |view, outcome, cx| match outcome {
            Ok(Some(stored)) => {
                if let Some(rows) = view.history_deps_mut().show_stored(generation, stored) {
                    view.apply_stored_dependency_releases(generation, rows, cx);
                    cx.notify();
                }
            }
            Ok(None) => {}
            Err(error) => {
                view.report_operation_error(copy::DEPENDENCY_INVENTORY_FAILED, &error, cx)
            }
        });
    }

    fn apply_stored_dependency_releases(
        &mut self,
        generation: u64,
        rows: Vec<DependencyInsight>,
        cx: &mut Context<Self>,
    ) {
        let latest = self.history_deps_mut().inventory_latest();
        let source = ReleaseSource::Cache;
        let judged = self.history_deps_mut().inventory_revision();
        let reading =
            self.runtime.dependency_releases(&self.path, rows, latest, generation, source, judged);
        self.spawn_tracked(None, reading, cx, move |view, outcome, cx| match outcome {
            Ok(fetch) => {
                let reasons = view.history_deps_mut().apply_stored_releases(generation, fetch);
                view.report_dependency_failure(reasons, cx);
                cx.notify();
            }
            Err(error) => view.report_operation_error(copy::DEPENDENCY_RELEASES_FAILED, &error, cx),
        });
    }

    fn load_dependency_forest(&mut self, cx: &mut Context<Self>) {
        for (generation, head, manifest, prepare) in self.history_deps_mut().begin_forest() {
            let reading =
                self.runtime.dependency_tree(self.path.clone(), head, manifest.clone(), prepare);
            self.spawn_tracked(
                copy::JOB_READING_DEPENDENCY_TREE,
                reading,
                cx,
                move |view, outcome, cx| {
                    view.history_deps_mut().apply_forest(generation, manifest, outcome);
                    view.load_dependency_forest(cx);
                    cx.notify();
                },
            );
        }
        for (manifest, generation, typing, project) in
            self.history_deps_mut().begin_forest_projection()
        {
            let projecting = self.runtime.dependency_tree_projection(typing, project);
            self.spawn_tracked(
                copy::JOB_READING_DEPENDENCY_TREE,
                projecting,
                cx,
                move |view, outcome, cx| {
                    view.history_deps_mut().apply_forest_projection(manifest, generation, outcome);
                    view.load_dependency_forest(cx);
                    if let Some(position) = view.history_deps_mut().take_forest_reveal() {
                        view.scroll_dependency_line_into_view(position);
                    }
                    cx.notify();
                },
            );
        }
    }

    fn match_dependency_inventory(
        &mut self,
        generation: u64,
        listed: MatchedInventory,
        listed_notices: Option<Vec<Notice>>,
        cx: &mut Context<Self>,
    ) {
        let matching = self.runtime.dependency_matching(self.path.clone(), listed);
        self.spawn_loading(
            copy::JOB_MATCHING_DEPENDENCY_ADVISORIES,
            matching,
            cx,
            move |view, outcome, cx| {
                let mut rows = None;
                let mut unresolved = None;
                let mut notices = None;
                view.settle_dependency_load(
                    outcome,
                    copy::DEPENDENCY_MATCHING_FAILED,
                    |model, matched| {
                        if model.inventory_admits(generation) {
                            notices = ready_notices(&matched.outcome);
                        }
                        let (matched, failures) = model.apply_inventory(generation, matched);
                        rows = matched;
                        failures
                    },
                    |model| {
                        let admitted = model.inventory_admits(generation);
                        if admitted {
                            unresolved = model.fail_matching();
                        }
                        admitted
                    },
                    cx,
                );
                if view.history_deps().inventory_admits(generation) {
                    view.sync_dependency_read_notices(notices.or(listed_notices), cx);
                }
                view.report_dependency_failure(unresolved, cx);
                if let Some(rows) = rows {
                    view.settle_dependency_selection(cx);
                    view.load_dependency_releases(generation, rows, cx);
                }
            },
        );
    }

    fn sync_dependency_read_notices(
        &mut self,
        notices: Option<Vec<Notice>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(notices) = notices {
            self.sync_notices(
                DEPENDENCY_NOTICE_GROUP,
                MessageKind::DependencyReadNotice,
                &notices,
                cx,
            );
        }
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

    fn settle_dependency_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(selection) = self.history_deps_mut().settle_selection() {
            self.load_dependency_selection(selection, false, cx);
        }
    }

    fn apply_dependency_releases(
        &mut self,
        generation: u64,
        fetch: ReleaseFetch,
        cx: &mut Context<Self>,
    ) {
        let reasons = self.history_deps_mut().apply_releases(generation, fetch);
        self.show_dependency_statuses(reasons, cx);
    }

    fn show_dependency_statuses(&mut self, reasons: Option<Vec<String>>, cx: &mut Context<Self>) {
        self.report_dependency_failure(reasons, cx);
        self.settle_dependency_selection(cx);
        self.load_dependency_forest(cx);
        cx.notify();
    }

    fn load_dependency_releases(
        &mut self,
        generation: u64,
        rows: Vec<DependencyInsight>,
        cx: &mut Context<Self>,
    ) {
        if !self.history_deps_mut().inventory_admits(generation) {
            return;
        }
        let latest = self.history_deps_mut().inventory_latest();
        let judged = self.history_deps_mut().inventory_revision();
        let reading = self.runtime.dependency_releases(
            &self.path,
            rows,
            latest,
            generation,
            ReleaseSource::Cache,
            judged,
        );
        self.spawn_tracked_if(
            copy::JOB_LOADING_CACHED_DEPENDENCY_RELEASES,
            reading,
            cx,
            move |view| view.history_deps_mut().inventory_admits(generation),
            move |view, outcome, cx| match outcome {
                Ok(ReleaseFetch::Fetched(fetched)) => {
                    let policy_failure = fetched.policy_failure.clone();
                    let scan = ReleaseScan::begin(*fetched);
                    view.apply_dependency_releases(generation, scan.snapshot(), cx);
                    if let Some(error) = policy_failure {
                        view.report_operation_error(copy::DEPENDENCY_POLICY_FAILED, &error, cx);
                    }
                    view.fetch_dependency_release_batch(generation, scan, cx);
                }
                Ok(ReleaseFetch::Offline) => view.releases_offline(generation, cx),
                Err(error) => {
                    view.report_operation_error(copy::DEPENDENCY_RELEASES_FAILED, &error, cx);
                    let reasons = view.history_deps_mut().fail_releases(generation);
                    view.show_dependency_statuses(reasons, cx);
                }
            },
        );
    }

    fn releases_offline(&mut self, generation: u64, cx: &mut Context<Self>) {
        self.history_deps_mut().finish_releases(generation);
        self.apply_dependency_releases(generation, ReleaseFetch::Offline, cx);
    }

    fn fetch_dependency_release_batch(
        &mut self,
        generation: u64,
        mut scan: ReleaseScan,
        cx: &mut Context<Self>,
    ) {
        let Some(batch) = scan.next_batch() else {
            self.history_deps_mut().finish_releases(generation);
            cx.notify();
            return;
        };
        if !self.history_deps_mut().inventory_admits(generation) {
            return;
        }
        let position = scan.position();
        let latest = self.history_deps_mut().inventory_latest();
        let judged = self.history_deps_mut().inventory_revision();
        let fetching = self.runtime.dependency_releases(
            &self.path,
            batch,
            latest,
            generation,
            ReleaseSource::Registry,
            judged,
        );
        self.spawn_tracked_if(
            copy::JOB_FETCHING_DEPENDENCY_RELEASES,
            fetching,
            cx,
            move |view| view.history_deps_mut().inventory_admits(generation),
            move |view, outcome, cx| match outcome {
                Ok(ReleaseFetch::Offline) => view.releases_offline(generation, cx),
                Ok(ReleaseFetch::Fetched(fetched)) => {
                    if let Some(error) = fetched.incident() {
                        let (failed, unstable) = (fetched.failures(), fetched.no_stable_release);
                        let summary = ::texts::Label::sentence(move || {
                            copy::dependency_releases_failed(position, failed, unstable)
                        });
                        view.report_operation_error(summary, &error, cx);
                    }
                    if let Some(error) = scan.absorb(*fetched) {
                        view.report_operation_error(copy::DEPENDENCY_POLICY_FAILED, &error, cx);
                    }
                    view.apply_dependency_releases(generation, scan.snapshot(), cx);
                    view.fetch_dependency_release_batch(generation, scan, cx);
                }
                Err(error) => {
                    let summary = ::texts::Label::sentence(move || {
                        copy::dependency_release_batch_failed(position)
                    });
                    view.report_operation_error(summary, &error, cx);
                    view.history_deps_mut().finish_releases(generation);
                    cx.notify();
                }
            },
        );
    }

    fn load_dependency_compare(&mut self, cx: &mut Context<Self>) {
        let Some(load) = self.history_deps_mut().begin_compare() else {
            return;
        };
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
                    let partial = Notice::warning(
                        copy::DEPENDENCY_PARTIAL_TITLE,
                        vec![copy::DEPENDENCY_PARTIAL.to_owned()],
                    );
                    view.sync_notices(
                        DEPENDENCY_PARTIAL_GROUP,
                        MessageKind::DependencyComparePartial,
                        &[partial],
                        cx,
                    );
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
        self.load_dependency_exploration(&selection, cx);
        if scan || !selection.detail_ready {
            let reading = self.runtime.dependency_detail(DependencyDetailRequest {
                path: self.path.clone(),
                head: selection.head.clone(),
                base: selection.base,
                manifest: selection.manifest,
                scan,
                loaded: selection.loaded,
            });
            let label = if scan {
                copy::JOB_SCANNING_DEPENDENCIES
            } else {
                copy::JOB_LOADING_DEPENDENCY_DETAIL
            };
            self.spawn_single_flight(
                LoadKind::DependencyDetail,
                label,
                reading,
                cx,
                move |view, outcome, cx| {
                    view.settle_dependency_load(
                        outcome,
                        copy::DEPENDENCY_DETAIL_FAILED,
                        move |model, detail| model.apply_selection_detail(generation, scan, detail),
                        move |model| model.fail_selection_detail(generation),
                        cx,
                    )
                },
            );
        }
        if let Some((generation, version)) = self.history_deps_mut().licence_wanted() {
            let head = selection.head.clone();
            let identity = selection.identity.clone();
            let reading =
                self.runtime.dependency_licence(self.path.clone(), head, identity, version);
            self.spawn_single_flight(
                LoadKind::DependencyLicence,
                copy::JOB_LOADING_DEPENDENCY_LICENCE,
                reading,
                cx,
                move |view, outcome, cx| {
                    view.settle_dependency_load(
                        outcome,
                        copy::DEPENDENCY_DETAIL_FAILED,
                        move |model, found| {
                            model.apply_licence(generation, found);
                            None
                        },
                        move |model| model.selection_current(generation),
                        cx,
                    )
                },
            );
        }
        let origin_generation = selection.origin_generation;
        let finding =
            self.runtime.dependency_origin(self.path.clone(), selection.head, selection.identity);
        self.spawn_single_flight(
            LoadKind::DependencyOrigin,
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

    fn load_dependency_exploration(
        &mut self,
        selection: &DependencySelection,
        cx: &mut Context<Self>,
    ) {
        let generation = selection.explore_generation;
        for (kind, job, failure) in [
            (ExploreKind::Tree, copy::JOB_READING_DEPENDENCY_TREE, copy::DEPENDENCY_TREE_FAILED),
            (ExploreKind::Paths, copy::JOB_READING_DEPENDENCY_PATHS, copy::DEPENDENCY_PATHS_FAILED),
            (
                ExploreKind::Locations,
                copy::JOB_LOCATING_DEPENDENCY,
                copy::DEPENDENCY_LOCATIONS_FAILED,
            ),
            (
                ExploreKind::Usages,
                copy::JOB_SCANNING_DEPENDENCY_USAGES,
                copy::DEPENDENCY_USAGES_FAILED,
            ),
        ] {
            if kind == ExploreKind::Tree
                && let Some(tree) = self.history_deps().shared_forest_tree(&selection.manifest)
            {
                let failures = self
                    .history_deps_mut()
                    .apply_explore(generation, crate::model::ExploreData::Tree(tree));
                self.report_dependency_failure(failures, cx);
                continue;
            }
            let reading = self.runtime.dependency_explore(
                self.path.clone(),
                selection.head.clone(),
                selection.identity.clone(),
                kind,
            );
            let flight = LoadKind::DependencyExplore(kind);
            self.spawn_single_flight(flight, job, reading, cx, move |view, outcome, cx| {
                view.settle_dependency_load(
                    outcome,
                    failure,
                    move |model, data| model.apply_explore(generation, data),
                    move |model| model.explore_mut().fail(generation),
                    cx,
                )
            });
        }
    }

    fn open_dependency_file(&mut self, target: Option<(String, usize)>, cx: &mut Context<Self>) {
        let Some((path, line)) = target else {
            return;
        };
        let revision = self.history_deps().loaded_head().to_owned();
        let resolving = self.runtime.revision_oid(self.path.clone(), revision);
        self.spawn_tracked(
            copy::JOB_OPENING_DEPENDENCY_FILE,
            resolving,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(oid) => view.open_revision_file_at_line(oid, path, Some(line), cx),
                Err(error) => view.report_read_error(copy::DEPENDENCY_OPEN_FAILED, &error, cx),
            },
        );
    }

    fn plan_dependency_bump(&mut self, target: BumpTarget, cx: &mut Context<Self>) {
        let model = self.history_deps_mut();
        let (Some(generation), Some(identity)) =
            (model.explore_mut().begin_plan(), model.selected_identity().cloned())
        else {
            return;
        };
        let head = model.loaded_head().to_owned();
        self.dependency_config_focus_pending = true;
        let planning = self.runtime.dependency_bump_plan(self.path.clone(), head, identity, target);
        self.spawn_tracked(
            copy::JOB_PLANNING_DEPENDENCY_BUMP,
            planning,
            cx,
            move |view, outcome, cx| {
                view.settle_dependency_load(
                    outcome,
                    copy::DEPENDENCY_BUMP_PLAN_FAILED,
                    move |model, plan| {
                        model.explore_mut().apply_plan(generation, plan);
                        None
                    },
                    move |model| model.explore_mut().fail_plan(generation),
                    cx,
                )
            },
        );
    }

    fn confirm_dependency_bump(&mut self, cx: &mut Context<Self>) {
        let Some(plan) = self.history_deps_mut().explore_mut().begin_apply() else {
            return;
        };
        let (name, from, to) = (plan.identity.name.clone(), plan.from.clone(), plan.to.clone());
        let applying = self.runtime.dependency_bump_apply(self.path.clone(), plan);
        self.spawn_tracked(
            copy::JOB_APPLYING_DEPENDENCY_BUMP,
            applying,
            cx,
            move |view, outcome, cx| {
                let applied = outcome.is_ok();
                view.history_deps_mut().explore_mut().finish_apply(applied);
                match outcome {
                    Ok(_) => {
                        let applied = ::texts::Label::sentence(move || {
                            copy::dependency_bump_applied(&name, &from, &to)
                        });
                        view.announce(applied, cx);
                        view.load_dependency_inventory(cx);
                    }
                    Err(error) => {
                        view.report_operation_error(copy::DEPENDENCY_BUMP_APPLY_FAILED, &error, cx)
                    }
                }
                cx.notify();
            },
        );
    }

    fn settle_dependency_load<T>(
        &mut self,
        outcome: Result<T>,
        failure: impl Into<Caption>,
        apply: impl FnOnce(&mut DependencyInsightsModel, T) -> Option<Vec<String>>,
        fail: impl FnOnce(&mut DependencyInsightsModel) -> bool,
        cx: &mut Context<Self>,
    ) {
        let failure: Caption = failure.into();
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
        self.load_dependency_forest(cx);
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

    pub(super) fn history_deps(&self) -> &DependencyInsightsModel {
        self.dependencies_in(DiffSlot::History)
    }

    pub(super) fn history_deps_mut(&mut self) -> &mut DependencyInsightsModel {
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
                self.edit_filters(|m| m.toggle_facet(value), cx)
            }
            DependencyAction::ClearFilters => self.edit_filters(|m| m.clear_filters(), cx),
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
                let opening = menu.is_some();
                let menu = menu.map(|side| (side, self.dependency_ref_choices()));
                self.history_deps_mut().set_ref_menu(menu);
                if opening {
                    self.focus_search(DEPENDENCIES_REF_FILTER_ID, cx);
                }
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
            DependencyAction::SetTreeMode(enabled) => {
                self.edit_filters(|model| model.set_tree_mode(enabled), cx);
            }
            DependencyAction::ToggleInventoryTree(position) => {
                self.history_deps_mut().toggle_inventory_tree(position)
            }
            DependencyAction::SelectInventoryTree(position) => {
                if let Some(selection) = self.history_deps_mut().select_inventory_tree(position) {
                    self.load_dependency_selection(selection, false, cx);
                }
            }
            DependencyAction::TreeHorizontal(expand) => {
                if let Some((line, selection)) = self.history_deps_mut().tree_horizontal(expand) {
                    self.scroll_dependency_line_into_view(line);
                    self.load_dependency_selection(selection, false, cx);
                }
            }
            DependencyAction::ToggleSidebar => self.history_deps_mut().toggle_sidebar(),
            DependencyAction::ToggleOnlyProblems => {
                self.edit_filters(|m| m.toggle_only_problems(), cx)
            }
            DependencyAction::ToggleGroupByRisk => self.history_deps_mut().toggle_group_by_risk(),
            DependencyAction::ScanManifests => self.load_dependency_inventory(cx),
            DependencyAction::SortBy(column) => self.edit_filters(|m| m.sort_by(column), cx),
            DependencyAction::ToggleGroup(group) => {
                self.edit_filters(|m| m.toggle_group(group), cx)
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
            DependencyAction::OpenInventoryTreeMenu(position) => {
                self.history_deps_mut().open_inventory_tree_menu(position)
            }
            DependencyAction::OpenRowMenu(key) => self.history_deps_mut().open_menu(key),
            DependencyAction::CloseRowMenu => self.history_deps_mut().close_menu(),
            DependencyAction::ShowPlaces(key) => self.history_deps_mut().show_places(key),
            DependencyAction::CopyPackageUrl(key) => {
                let model = self.history_deps_mut();
                model.close_menu();
                if let Some(url) = model.package_url(key) {
                    copy_to_clipboard(url, copy::COPIED_PACKAGE_URL, cx);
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
                let selection = model.select_row(key);
                if selection.is_none() && !model.comparing_deltas() {
                    return;
                }
                let opened = model.open_policy_form(kind);
                if let Some(selection) = selection {
                    self.load_dependency_selection(selection, false, cx);
                }
                if let Err(error) = opened {
                    self.report_operation_error(copy::DEPENDENCY_POLICY_OPEN_FAILED, &error, cx);
                }
            }
            DependencyAction::CloseDetail => self.history_deps_mut().dismiss_selection(),
            DependencyAction::OpenOrigin => {
                let commit = self.history_deps().origin_commit().map(str::to_owned);
                if let Some(commit) = commit {
                    self.show_subview(RepositorySubview::History, cx);
                    self.reveal_commit(&commit, cx);
                }
            }
            DependencyAction::OpenPolicyForm(kind) => {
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
            DependencyAction::StepCooldown(field, delta) => {
                let cooldown = self.history_deps_mut().stepped_cooldown(field, delta);
                self.save_dependency_cooldown(cooldown, cx);
            }
            DependencyAction::ToggleSecurityBypass => {
                let cooldown = self.history_deps_mut().toggled_bypass();
                self.save_dependency_cooldown(cooldown, cx);
            }
            DependencyAction::ToggleCooldownOverrides => {
                self.history_deps_mut().toggle_cooldown_overrides()
            }
            DependencyAction::ToggleTreeNode(position) => {
                let reasons = self.history_deps_mut().explore_mut().toggle(position);
                self.report_dependency_failure(reasons, cx);
            }
            DependencyAction::OpenLocation(kind) => {
                let target = self.history_deps().explore().location(kind);
                self.open_dependency_file(target, cx);
            }
            DependencyAction::OpenUsage(index) => {
                let target = self.history_deps().explore().usage(index);
                self.open_dependency_file(target, cx);
            }
            DependencyAction::OpenAdvisory(index) => open_external(
                Ok(self.history_deps().advisory_link(index)),
                copy::DEPENDENCY_ADVISORY_OPEN_FAILED,
                &self.messages,
                None,
                cx,
            ),
            DependencyAction::ShowManifests => self.history_deps_mut().show_manifests(),
            DependencyAction::ShowAllUsages => self.history_deps_mut().show_all_usages(),
            DependencyAction::ChooseFixedBump => match self.history_deps().fix_view() {
                Some(fix) => {
                    self.history_deps_mut().explore_mut().open_fix(fix.versions);
                    self.dependency_config_focus_pending = true;
                }
                None => self.report_missing_fix(cx),
            },
            DependencyAction::PlanFixedBump(index) => {
                let version =
                    self.history_deps().fix_view().and_then(|fix| fix.versions.get(index).cloned());
                match version {
                    Some(version) => self.plan_dependency_bump(BumpTarget::Fixed(version), cx),
                    None => self.report_missing_fix(cx),
                }
            }
            DependencyAction::PlanBump => self.plan_dependency_bump(BumpTarget::Latest, cx),
            DependencyAction::PlanWantedBump => self.plan_dependency_bump(BumpTarget::Wanted, cx),
            DependencyAction::ConfirmBump => self.confirm_dependency_bump(cx),
            DependencyAction::DismissBump => self.history_deps_mut().explore_mut().dismiss_plan(),
            DependencyAction::Scan
            | DependencyAction::SyncCorpus
            | DependencyAction::OpenSettings
            | DependencyAction::OpenConfig
            | DependencyAction::CloseConfig
            | DependencyAction::PickConfigTab(_)
            | DependencyAction::WriteConfig => {}
        }
        self.load_dependency_forest(cx);
    }

    fn report_missing_fix(&mut self, cx: &mut Context<Self>) {
        let missing = Error::Validation { reason: copy::DEPENDENCY_BUMP_PLAN_FAILED.to_owned() };
        self.report_read_error(copy::DEPENDENCY_BUMP_PLAN_FAILED, &missing, cx);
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
        (change, failure): (fn(PolicyGroup) -> PolicyChange, ::texts::Text),
        cx: &mut Context<Self>,
    ) {
        match self.history_deps().policy_group(index) {
            Ok(group) => self.change_dependency_policy(change(group), cx),
            Err(error) => self.report_operation_error(failure, &error, cx),
        }
    }

    fn save_dependency_cooldown(&mut self, cooldown: DependencyCooldown, cx: &mut Context<Self>) {
        if self.history_deps_mut().cooldown_saving() {
            return;
        }
        self.history_deps_mut().set_cooldown_saving(true);
        self.change_dependency_policy(PolicyChange::Cooldown(cooldown), cx);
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
            PolicyChange::Cooldown(_) => {
                (copy::JOB_SAVING_DEPENDENCY_COOLDOWN, copy::DEPENDENCY_COOLDOWN_SAVE_FAILED)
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
                PolicyOutcome::CooldownSaved => Ok(copy::DEPENDENCY_COOLDOWN_SAVED.to_owned()),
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
                    if let Some((generation, rows)) = view.history_deps_mut().begin_reevaluation() {
                        let reasons = view.history_deps_mut().republish_statuses();
                        view.show_dependency_statuses(reasons, cx);
                        view.load_dependency_releases(generation, rows, cx);
                    }
                }
                Err(error) => view.report_operation_error(failure, &error, cx),
            }
            view.history_deps_mut().set_cooldown_saving(false);
            cx.notify();
        });
    }

    fn dependency_policy_host<'a>(&'a self, cx: &'a Context<Self>) -> PolicyHost<'a> {
        let entity = cx.entity();
        let typed: PolicyTyped = Rc::new(move |field, text, _, cx| {
            entity.update(cx, |this, cx| {
                this.history_deps_mut().write_policy_field(field, text);
                cx.notify();
            });
        });
        let element = div().id(DEPENDENCY_POLICY_FORM_ID).on_key_down(cx.listener(
            |_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == KEY_ESCAPE {
                    window.blur(cx);
                    cx.stop_propagation();
                }
            },
        ));
        let app: &App = cx;
        PolicyHost { element, focus: (&self.dependency_policy_focus, app), typed }
    }

    pub(super) fn edit_filters(
        &mut self,
        edit: impl FnOnce(&mut DependencyInsightsModel),
        cx: &mut Context<Self>,
    ) {
        edit(self.history_deps_mut());
        self.load_dependency_forest(cx);
        self.dependency_scroll.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(0.0) });
    }

    fn scroll_dependency_line_into_view(&self, line: usize) {
        self.dependency_scroll.scroll_to_reveal_item(line);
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
                    KEY_LEFT if this.history_deps().tree_mode() => {
                        DependencyAction::TreeHorizontal(false)
                    }
                    KEY_RIGHT if this.history_deps().tree_mode() => {
                        DependencyAction::TreeHorizontal(true)
                    }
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

    pub(super) fn dependencies_panel(&self, cx: &mut Context<Self>) -> Div {
        let handler = self.dependency_handler(cx);
        let model = self.history_deps();
        let scroll = &self.dependency_scroll;
        let comparing = model.comparing_refs();
        let view = model.inventory_view(|_| 0..0);
        let source = model.line_source();
        let rows = cx.entity();
        let line: LineSource =
            Rc::new(move |index: usize, cx: &mut App| source(rows.read(cx).history_deps(), index));
        let search = self.search_field(DEPENDENCIES_SEARCH_ID);
        let detail = match model.delta_detail_view() {
            Some(delta) => {
                Some(dependency_delta_pane(&delta, self.dependency_policy_host(cx), &handler))
            }
            None => model.selection_view().filter(|_| !comparing).map(|selection| {
                dependency_detail_pane(&selection, Some(self.dependency_policy_host(cx)), &handler)
            }),
        };
        let sidebar = model.sidebar_open().then(|| {
            dependency_sidebar(
                DependencySidebar {
                    view: &view,
                    comparing,
                    group_by_risk: model.grouping_by_risk(),
                    refs: model.refs_view(),
                    ref_filter: self
                        .searches
                        .get(DEPENDENCIES_REF_FILTER_ID)
                        .map(|search| search.state().clone()),
                    config_refusal: model.config_refusal(),
                    ref_focus: &self.ref_focus,
                },
                &handler,
            )
        });
        let table = self.dependency_table_frame(cx);
        dependency_inventory_panel(
            DependencyInventoryPanel { view: &view, scroll, line, table, search, sidebar, detail },
            &handler,
        )
    }
}
