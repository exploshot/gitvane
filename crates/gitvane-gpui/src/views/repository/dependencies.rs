use std::collections::BTreeSet;
use std::time::SystemTime;

use gitvane_core::dependency_local::{DependencyDetail, DependencyDiffSummary};
use gpui::{
    AnyElement, App, AppContext, AsyncApp, ClickEvent, Context, Deferred, Div, Entity,
    EventEmitter, Global, InteractiveElement, IntoElement, KeyDownEvent, MouseDownEvent, Styled,
    Window, deferred, px, rgb,
};
use gpui_component::scroll::Scrollable;
use shared_errors::{Error, Result};
use shared_types::AdvisoryCorpusSyncOutcome;

use crate::atoms::{ActionHandler, TokenHover};
use crate::copy;
use crate::jobs::{BackgroundJobs, JobOutcome, settle};
use crate::messages::MessageCentre;
use crate::messages::MessageSeverity;
use crate::model::{
    DependencyAction, DependencyConfigDialog, DependencyInsightsModel, DependencySettled, epoch_day,
};
use crate::molecules::{DetailsAction, FocusTrap};
use crate::organisms::{
    dependency_config_dialog, dependency_detail_pane, dependency_fix_dialog, modal_frame_sized,
};
use crate::runtime::{CorpusRefreshEvent, DependencyDetailRequest, RuntimeFuture};
use crate::theme;

use super::operations::push_note;
use super::{DiffSlot, RepositoryEvent, RepositoryView};
use crate::views::{dependency_card_host, dependency_token_hover, spawn_token_releases};

impl RepositoryView {
    pub(super) fn comparing(&self) -> bool {
        let compared = self.shown_compare.as_ref().map(|shown| shown.subject.as_str());
        compared.is_some() && self.diff.subject() == compared
    }

    pub(super) fn dependencies_in(&self, slot: DiffSlot) -> &DependencyInsightsModel {
        &self.dependencies[slot as usize]
    }

    pub(super) fn dependencies_mut(&mut self, slot: DiffSlot) -> &mut DependencyInsightsModel {
        &mut self.dependencies[slot as usize]
    }

    fn showing_working_diff(&self) -> bool {
        self.diff.subject() == Some(copy::WORKING_DIFF_SUBJECT)
    }

    fn dependency_path(&self) -> Option<&str> {
        self.dependency_path_in(self.shown_slot())
    }

    fn dependency_path_in(&self, slot: DiffSlot) -> Option<&str> {
        match slot {
            DiffSlot::Review => self.review_diff.listed_path(self.local_review.selected_file()?),
            DiffSlot::History if self.comparing() => match self.range_files() {
                Some(range) => range.path(self.compared_file()?),
                None => self.diff.listed_path(self.compared_file()?),
            },
            DiffSlot::History if self.showing_working_diff() => self.shown().selected_path(),
            DiffSlot::History => self.detail.selected_path(),
        }
    }

    fn focus_dependency_tokens(&mut self, slot: DiffSlot) {
        if let Some(path) = self.dependency_path_in(slot).map(str::to_owned) {
            self.dependencies_mut(slot).focus_tokens(&path);
        }
    }

    pub(super) fn select_dependency_file(&mut self) {
        let slot = self.shown_slot();
        self.dependencies_mut(slot).dismiss_detail();
        self.focus_dependency_tokens(slot);
    }

    pub(super) fn detail_sources_dependencies(&self, slot: DiffSlot) -> bool {
        slot == DiffSlot::History
            && (self.range_files().is_some() || !self.comparing() && !self.detail.is_empty())
    }

    pub(super) fn load_dependencies(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        let changed = if let Some(range) = self.range_files().filter(|_| slot == DiffSlot::History)
        {
            range.changed_paths()
        } else if self.detail_sources_dependencies(slot) {
            self.detail.changed_paths()
        } else {
            self.slot_diff(slot).new_paths()
        };
        if slot == DiffSlot::History && self.showing_working_diff() {
            self.load_working_dependencies(&changed, cx);
            return;
        }
        let Some(load) = self.dependencies_mut(slot).begin(&changed) else {
            return;
        };
        self.start_dependency_refresh(cx);
        let reading = self.runtime.dependency_summary(self.path.clone(), load.head, load.paths);
        let generation = load.generation;
        self.spawn_loading(
            copy::JOB_LOADING_DEPENDENCIES,
            reading,
            cx,
            move |view, outcome, cx| view.apply_dependencies(slot, generation, outcome, cx),
        );
    }

    fn load_working_dependencies(&mut self, changed: &[String], cx: &mut Context<Self>) {
        let Some((generation, paths)) =
            self.dependencies_mut(DiffSlot::History).begin_working(changed)
        else {
            return;
        };
        self.start_dependency_refresh(cx);
        let reading = self.runtime.working_dependency_summary(self.shown_path(), paths);
        self.spawn_loading(
            copy::JOB_LOADING_DEPENDENCIES,
            reading,
            cx,
            move |view, outcome, cx| {
                view.apply_dependencies(DiffSlot::History, generation, outcome, cx)
            },
        );
    }

    fn load_token_releases(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        if let Some(load) = self.dependencies_mut(slot).begin_token_releases() {
            let env = (&self.jobs, &self.messages, &self.runtime);
            spawn_token_releases(
                env,
                &self.path,
                load,
                move |view: &mut Self| view.dependencies_mut(slot),
                cx,
            );
        }
    }

    fn apply_dependencies(
        &mut self,
        slot: DiffSlot,
        generation: u64,
        outcome: Result<DependencyDiffSummary>,
        cx: &mut Context<Self>,
    ) {
        match self.dependencies_mut(slot).settle(generation, outcome) {
            DependencySettled::Applied(reasons) => {
                self.focus_dependency_tokens(slot);
                self.load_token_releases(slot, cx);
                self.report_dependency_failure(reasons, cx);
            }
            DependencySettled::Failed(error) => {
                self.report_operation_error(copy::DEPENDENCY_FAILED, &error, cx)
            }
            DependencySettled::Quiet => {}
        }
        cx.notify();
    }

    pub(super) fn report_dependency_failure(
        &mut self,
        reasons: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        let Some(reasons) = reasons else {
            return;
        };
        let detail = (!reasons.is_empty()).then(|| reasons.join("\n"));
        push_note(&self.messages, copy::DEPENDENCY_FAILED, detail, cx);
    }

    pub(super) fn dependency_handler(
        &self,
        cx: &mut Context<Self>,
    ) -> ActionHandler<DependencyAction> {
        Self::bind(&cx.entity(), Self::dependency_action)
    }

    pub(super) fn dependency_detail_pane(&self, cx: &mut Context<Self>) -> Option<Scrollable<Div>> {
        let selected = self.dependency_path()?;
        let view = self.dependencies_in(self.shown_slot()).detail_view(selected)?;
        let palette = theme::palette();
        Some(
            dependency_detail_pane(&view, None, &self.dependency_handler(cx))
                .flex_none()
                .w(px(theme::DEPENDENCY_DETAIL_WIDTH_PX))
                .border_l_1()
                .border_color(rgb(palette.panel_border))
                .bg(rgb(palette.panel_background)),
        )
    }

    fn open_dependency_detail(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(selected) = self.dependency_path().map(str::to_owned) else {
            return;
        };
        self.dismiss_dependency_card();
        if self.dependencies_mut(self.shown_slot()).open_detail(&selected, name) {
            self.load_dependency_detail(false, cx);
        }
        cx.notify();
    }

    pub(super) fn dependency_token_hover(&self, cx: &mut Context<Self>) -> TokenHover {
        dependency_token_hover(
            |view: &mut Self, token| view.dependencies_mut(view.shown_slot()).pointer(token),
            |view: &mut Self| &mut view.dependency_card,
            Self::redraw_diff,
            cx,
        )
    }

    pub(super) fn dismiss_dependency_card(&mut self) {
        self.dependency_card.dismiss();
        self.dependencies.iter_mut().for_each(|model| model.clear_token_hover());
    }

    pub(super) fn dependency_card_host(&self, cx: &mut Context<Self>) -> Option<Deferred> {
        let key = self.dependency_card.open()?.to_owned();
        let card = self.dependencies_in(self.shown_slot()).token_card(&key)?;
        let opener = cx.entity();
        let name = card.row.name.clone();
        let on_details = (!self.dependencies_in(self.shown_slot()).working()).then(|| {
            let action: DetailsAction =
                Box::new(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    opener.update(cx, |this, cx| this.open_dependency_detail(&name, cx))
                });
            action
        });
        Some(dependency_card_host(
            &self.dependency_card,
            (key, card),
            |view: &mut Self| &mut view.dependency_card,
            Self::dismiss_dependency_card,
            on_details,
            Self::redraw_diff,
            cx,
        ))
    }

    fn dependency_action(&mut self, action: DependencyAction, cx: &mut Context<Self>) {
        let shared = matches!(
            action,
            DependencyAction::SyncCorpus
                | DependencyAction::EnableLookups
                | DependencyAction::OpenSettings
                | DependencyAction::OpenConfig
                | DependencyAction::CloseConfig
                | DependencyAction::PickConfigTab(_)
                | DependencyAction::WriteConfig
        );
        if self.dependency_tab_active() && !shared {
            self.dependency_tab_action(action, cx);
            cx.notify();
            return;
        }
        match action {
            DependencyAction::CloseDetail => {
                self.dependencies_mut(self.shown_slot()).dismiss_detail()
            }
            DependencyAction::Scan => self.load_dependency_detail(true, cx),
            DependencyAction::SyncCorpus => self.sync_dependency_corpus(false, cx),
            DependencyAction::EnableLookups => self.sync_dependency_corpus(true, cx),
            DependencyAction::OpenSettings => cx.emit(RepositoryEvent::OpenDependencySettings),
            DependencyAction::OpenConfig => self.open_dependency_config(cx),
            DependencyAction::CloseConfig => self.dismiss_dependency_config(),
            DependencyAction::PickConfigTab(tab) => {
                self.dependency_config.iter_mut().for_each(|dialog| dialog.pick(tab))
            }
            DependencyAction::WriteConfig => self.write_dependency_config(cx),
            DependencyAction::SetTreeMode(_)
            | DependencyAction::ToggleInventoryTree(_)
            | DependencyAction::SelectInventoryTree(_)
            | DependencyAction::OpenInventoryTreeMenu(_)
            | DependencyAction::TreeHorizontal(_)
            | DependencyAction::ToggleFacet(_)
            | DependencyAction::ClearFilters
            | DependencyAction::RevealRow(_)
            | DependencyAction::ToggleCompare
            | DependencyAction::SetRefMenu(_)
            | DependencyAction::PickRef(..)
            | DependencyAction::SwapRefs
            | DependencyAction::ToggleSidebar
            | DependencyAction::ToggleGroupByRisk
            | DependencyAction::ScanManifests
            | DependencyAction::StepCooldown(..)
            | DependencyAction::ToggleSecurityBypass
            | DependencyAction::ToggleCooldownOverrides
            | DependencyAction::SelectRow(_)
            | DependencyAction::SortBy(_)
            | DependencyAction::ToggleGroup(_)
            | DependencyAction::MoveSelection(_)
            | DependencyAction::OpenRowMenu(_)
            | DependencyAction::CloseRowMenu
            | DependencyAction::CopyPackageUrl(_)
            | DependencyAction::RowPolicy(..)
            | DependencyAction::OpenPolicyForm(_)
            | DependencyAction::CancelPolicyForm
            | DependencyAction::SetPolicyScope(_)
            | DependencyAction::SetPolicyDays(_)
            | DependencyAction::TogglePolicyAcknowledged
            | DependencyAction::SavePolicy
            | DependencyAction::ExtendPolicy(_)
            | DependencyAction::RemovePolicy(_)
            | DependencyAction::ToggleTreeNode(_)
            | DependencyAction::OpenLocation(_)
            | DependencyAction::OpenUsage(_)
            | DependencyAction::OpenAdvisory(_)
            | DependencyAction::ShowManifests
            | DependencyAction::ChooseFixedBump
            | DependencyAction::PlanFixedBump(_)
            | DependencyAction::PlanBump
            | DependencyAction::PlanWantedBump
            | DependencyAction::ConfirmBump
            | DependencyAction::DismissBump
            | DependencyAction::OpenOrigin => {}
        }
        cx.notify();
    }

    fn dismiss_dependency_config(&mut self) {
        self.dependency_config_generation += 1;
        self.dependency_config = None;
    }

    fn open_dependency_config(&mut self, cx: &mut Context<Self>) {
        if self.dependency_config.is_some() {
            return;
        }
        let Some(advisory_packages) =
            self.dependencies_in(self.shown_slot()).advisory_npm_packages()
        else {
            return;
        };
        self.dependency_config_generation += 1;
        let generation = self.dependency_config_generation;
        self.dependency_config = Some(DependencyConfigDialog::default());
        self.dependency_config_focus_pending = true;
        let today = epoch_day(SystemTime::now());
        let preview =
            self.runtime.dependency_config_preview(self.path.clone(), today, advisory_packages);
        self.spawn_tracked(
            copy::JOB_PREVIEWING_DEPENDENCY_CONFIG,
            preview,
            cx,
            move |view, outcome, cx| {
                let current = view.dependency_config_generation == generation;
                match outcome {
                    Ok(preview) => {
                        if current && let Some(dialog) = view.dependency_config.as_mut() {
                            dialog.load(preview);
                        }
                    }
                    Err(error) => {
                        if current {
                            view.dismiss_dependency_config();
                        }
                        view.report_operation_error(
                            copy::DEPENDENCY_CONFIG_PREVIEW_FAILED,
                            &error,
                            cx,
                        );
                    }
                }
                cx.notify();
            },
        );
    }

    fn write_dependency_config(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.dependency_config.as_mut() else {
            return;
        };
        if !dialog.begin_write() {
            return;
        }
        let writing = self.runtime.dependency_config_write(self.path.clone(), dialog.files());
        let generation = self.dependency_config_generation;
        self.spawn_tracked(
            copy::JOB_WRITING_DEPENDENCY_CONFIG,
            writing,
            cx,
            move |view, outcome, cx| {
                let current = view.dependency_config_generation == generation;
                match outcome {
                    Ok(count) => {
                        if current {
                            view.dismiss_dependency_config();
                        }
                        view.messages.update(cx, |messages, cx| {
                            messages.push_severity(
                                MessageSeverity::Info,
                                copy::dependency_config_written(count),
                                None,
                                None,
                                cx,
                            )
                        });
                    }
                    Err(error) => {
                        view.dependency_config
                            .iter_mut()
                            .filter(|_| current)
                            .for_each(DependencyConfigDialog::end_write);
                        view.report_operation_error(
                            copy::DEPENDENCY_CONFIG_WRITE_FAILED,
                            &error,
                            cx,
                        );
                    }
                }
                cx.notify();
            },
        );
    }

    pub(super) fn dependency_fix_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.dependency_tab_active() {
            return None;
        }
        let fix = self.history_deps().fix_view().filter(|fix| fix.open)?;
        let panel = dependency_fix_dialog(&fix, &self.dependency_handler(cx));
        Some(
            deferred(
                modal_frame_sized(panel, theme::DEPENDENCY_CONFIG_MODAL_WIDTH_PX)
                    .bg(theme::MODAL_SCRIM.rgba())
                    .trap_focus(&self.dependency_config_focus)
                    .on_escape(cx.listener(|this, _: &KeyDownEvent, _, cx| {
                        this.history_deps_mut().explore_mut().dismiss_plan();
                        cx.notify();
                    })),
            )
            .with_priority(theme::MODAL_SHELL_PRIORITY)
            .into_any_element(),
        )
    }

    pub(super) fn dependency_config_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.dependency_config.as_ref()?;
        let panel = dependency_config_dialog(dialog, &self.dependency_handler(cx))
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.dismiss_dependency_config();
                cx.notify();
            }));
        Some(
            deferred(
                modal_frame_sized(panel, theme::DEPENDENCY_CONFIG_MODAL_WIDTH_PX)
                    .bg(theme::MODAL_SCRIM.rgba())
                    .trap_focus(&self.dependency_config_focus)
                    .on_escape(cx.listener(|this, _: &KeyDownEvent, _, cx| {
                        this.dismiss_dependency_config();
                        cx.notify();
                    })),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    fn load_dependency_detail(&mut self, scan: bool, cx: &mut Context<Self>) {
        let Some(manifest) = self.dependency_path().map(str::to_owned) else {
            return;
        };
        let slot = self.shown_slot();
        let Some(load) = self.dependencies_mut(slot).begin_detail(&manifest) else {
            return;
        };
        let reading = self.runtime.dependency_detail(DependencyDetailRequest {
            path: self.path.clone(),
            head: load.head,
            base: load.base,
            manifest: manifest.clone(),
            loaded: None,
            scan,
        });
        let label = if scan {
            copy::JOB_SCANNING_DEPENDENCIES
        } else {
            copy::JOB_LOADING_DEPENDENCY_DETAIL
        };
        let generation = load.generation;
        self.spawn_tracked(label, reading, cx, move |view, outcome, cx| {
            view.apply_dependency_detail(slot, &manifest, generation, scan, outcome, cx)
        });
    }

    fn apply_dependency_detail(
        &mut self,
        slot: DiffSlot,
        manifest: &str,
        generation: u64,
        scan: bool,
        outcome: Result<DependencyDetail>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(detail) => {
                let reasons = self.dependencies_mut(slot).apply_detail(generation, scan, detail);
                self.report_dependency_failure(reasons, cx);
            }
            Err(error) => {
                if self.dependencies_mut(slot).fail_detail(manifest, generation) {
                    self.report_operation_error(copy::DEPENDENCY_DETAIL_FAILED, &error, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn start_dependency_refresh(&mut self, cx: &mut Context<Self>) {
        if self.dependency_refresh_subscribed {
            return;
        }
        self.dependency_refresh_subscribed = true;
        let beacon = self.corpus_beacon(cx);
        let syncing = beacon.read(cx).syncing;
        self.history_deps_mut().set_syncing(syncing);
        cx.subscribe(&beacon, |view, beacon, event: &CorpusChanged, cx| {
            let syncing = beacon.read(cx).syncing;
            view.history_deps_mut().set_syncing(syncing);
            if event.installed {
                view.reload_after_corpus_sync(cx);
            }
            cx.notify();
        })
        .detach();
    }

    fn corpus_beacon(&self, cx: &mut Context<Self>) -> Entity<CorpusBeacon> {
        if cx.has_global::<CorpusScheduler>() {
            return cx.global::<CorpusScheduler>().beacon.clone();
        }
        let beacon = cx.new(|_| CorpusBeacon::default());
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let (events, received) = tokio::sync::mpsc::unbounded_channel();
        let running = self.runtime.dependency_corpus_refresh(stopped, events);
        let jobs = self.jobs.clone();
        let messages = self.messages.clone();
        let emitter = beacon.clone();
        App::spawn(cx, async move |cx: &mut AsyncApp| {
            relay_corpus_events(received, running, jobs, messages, emitter, cx).await;
            cx.update(|cx| {
                cx.remove_global::<CorpusScheduler>();
            });
        })
        .detach();
        cx.set_global(CorpusScheduler { _stop: stop, beacon: beacon.clone() });
        beacon
    }

    fn reload_after_corpus_sync(&mut self, cx: &mut Context<Self>) {
        let slot = self.shown_slot();
        let selected = self
            .dependency_path()
            .filter(|path| self.dependencies_in(slot).tracked(path))
            .map(str::to_owned);
        let scan = selected.as_deref().is_some_and(|path| self.dependencies_in(slot).scanned(path));
        self.dependencies_mut(slot).retain_slot(selected.as_deref());
        if selected.is_some() {
            self.load_dependency_detail(scan, cx);
        }
        self.load_dependencies(slot, cx);
        if self.dependency_tab_active() {
            self.load_dependency_inventory(cx);
        }
    }

    fn sync_dependency_corpus(&mut self, enable_lookups: bool, cx: &mut Context<Self>) {
        if self.history_deps_mut().syncing() {
            return;
        }
        let syncing = self.runtime.dependency_sync_corpus(enable_lookups);
        self.history_deps_mut().set_syncing(true);
        self.spawn_tracked(
            copy::JOB_SYNCING_ADVISORY_CORPUS,
            syncing,
            cx,
            move |view, outcome, cx| view.apply_corpus_sync(outcome, cx),
        );
    }

    fn apply_corpus_sync(
        &mut self,
        outcome: Result<AdvisoryCorpusSyncOutcome>,
        cx: &mut Context<Self>,
    ) {
        self.history_deps_mut().set_syncing(false);
        match outcome {
            Ok(synced) => {
                for error in sync_failures(&synced) {
                    self.report_operation_error(copy::DEPENDENCY_SYNC_FAILED, &error, cx);
                }
                self.reload_after_corpus_sync(cx);
            }
            Err(error) => {
                self.report_operation_error(copy::DEPENDENCY_SYNC_FAILED, &error, cx);
                self.reload_after_corpus_sync(cx);
            }
        }
        cx.notify();
    }
}

#[derive(Default)]
struct CorpusBeacon {
    syncing: bool,
}

struct CorpusChanged {
    installed: bool,
}

impl EventEmitter<CorpusChanged> for CorpusBeacon {}

impl CorpusBeacon {
    fn change(&mut self, syncing: bool, installed: bool, cx: &mut Context<Self>) {
        if installed || self.syncing != syncing {
            self.syncing = syncing;
            cx.emit(CorpusChanged { installed });
        }
    }
}

struct CorpusScheduler {
    _stop: tokio::sync::watch::Sender<bool>,
    beacon: Entity<CorpusBeacon>,
}

impl Global for CorpusScheduler {}

async fn relay_corpus_events(
    mut received: tokio::sync::mpsc::UnboundedReceiver<CorpusRefreshEvent>,
    running: RuntimeFuture<()>,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    beacon: Entity<CorpusBeacon>,
    cx: &mut AsyncApp,
) {
    let mut job = None;
    let mut failing = BTreeSet::new();
    while let Some(event) = received.recv().await {
        match event {
            CorpusRefreshEvent::Syncing => {
                job =
                    Some(jobs.update(cx, |jobs, cx| {
                        jobs.start(copy::JOB_REFRESHING_ADVISORY_CORPUS, cx)
                    }));
                beacon.update(cx, |beacon, cx| beacon.change(true, false, cx));
            }
            CorpusRefreshEvent::Settled { ecosystem, result } => {
                let errors = corpus_errors(&result);
                if let Some(id) = job.take() {
                    let outcome =
                        if errors.is_empty() { JobOutcome::Finished } else { JobOutcome::Failed };
                    settle(&jobs, &messages, id, outcome, cx);
                }
                if errors.is_empty() {
                    failing.retain(|failed: &Option<_>| failed.is_some() && *failed != ecosystem);
                } else if failing.insert(ecosystem) {
                    for error in &errors {
                        messages.update(cx, |messages, cx| {
                            messages.push_error_with_action(
                                copy::DEPENDENCY_SYNC_FAILED,
                                error,
                                None,
                                cx,
                            );
                        });
                    }
                }
                let installed = matches!(result, Ok(Some(_)));
                beacon.update(cx, |beacon, cx| beacon.change(false, installed, cx));
            }
        }
    }
    if let Err(error) = running.await {
        messages.update(cx, |messages, cx| {
            messages.push_error_with_action(copy::DEPENDENCY_SYNC_FAILED, &error, None, cx);
        });
    }
}

fn corpus_errors(result: &Result<Option<AdvisoryCorpusSyncOutcome>>) -> Vec<Error> {
    match result {
        Ok(Some(synced)) => sync_failures(synced),
        Ok(None) => Vec::new(),
        Err(error) => vec![error.clone()],
    }
}

fn sync_failures(synced: &AdvisoryCorpusSyncOutcome) -> Vec<Error> {
    synced
        .failures
        .iter()
        .map(|failure| Error::Ipc {
            detail: copy::dependency_sync_failure(failure.ecosystem.name(), &failure.message),
        })
        .collect()
}
