use std::rc::Rc;

use gitvane_core::dependency_local::{DependencyDetail, DependencyDiffSummary};
use gpui::{
    App, AppContext, AsyncApp, ClickEvent, Context, Deferred, Div, Entity, EventEmitter, Global,
    IntoElement, Pixels, Point, Stateful, Window,
};
use shared_errors::{Error, Result};
use shared_types::AdvisoryCorpusSyncOutcome;

use crate::atoms::{ActionHandler, HoverHandler, TokenHover};
use crate::copy;
use crate::jobs::{BackgroundJobs, JobOutcome, settle};
use crate::messages::MessageCentre;
use crate::model::{DependencyAction, DependencyInsightsModel, TokenPointer};
use crate::molecules::{dependency_hovercard, hovercard_host};
use crate::organisms::dependency_detail_pane;
use crate::runtime::{CorpusRefreshEvent, DependencyDetailRequest, RuntimeFuture};
use crate::theme;

use super::{DiffSlot, RepositoryEvent, RepositoryView};

impl RepositoryView {
    pub(super) fn comparing(&self) -> bool {
        self.diff.subject().is_some() && self.diff.subject() == self.compare_subject.as_deref()
    }

    pub(super) fn dependencies_in(&self, slot: DiffSlot) -> &DependencyInsightsModel {
        &self.dependencies[slot as usize]
    }

    pub(super) fn dependencies_mut(&mut self, slot: DiffSlot) -> &mut DependencyInsightsModel {
        &mut self.dependencies[slot as usize]
    }

    fn dependency_path(&self) -> Option<&str> {
        self.dependency_path_in(self.shown_slot())
    }

    fn dependency_path_in(&self, slot: DiffSlot) -> Option<&str> {
        match slot {
            DiffSlot::Review => self.review_diff.new_path(self.local_review.selected_file()?),
            DiffSlot::History if self.comparing() => self.diff.new_path(self.compare_file?),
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
        slot == DiffSlot::History && !self.comparing() && !self.detail.is_empty()
    }

    pub(super) fn load_dependencies(&mut self, slot: DiffSlot, cx: &mut Context<Self>) {
        let changed = if self.detail_sources_dependencies(slot) {
            self.detail.changed_paths()
        } else {
            self.slot_diff(slot).new_paths()
        };
        self.start_dependency_refresh(cx);
        let Some(load) = self.dependencies_mut(slot).begin(&changed) else {
            return;
        };
        let reading =
            self.runtime.dependency_summary(self.path.clone(), load.head, load.base, load.paths);
        let generation = load.generation;
        self.spawn_tracked(
            copy::JOB_LOADING_DEPENDENCIES,
            reading,
            cx,
            move |view, outcome, cx| view.apply_dependencies(slot, generation, outcome, cx),
        );
    }

    fn apply_dependencies(
        &mut self,
        slot: DiffSlot,
        generation: u64,
        outcome: Result<DependencyDiffSummary>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(summary) => {
                if self.dependencies_mut(slot).apply(generation, summary) {
                    self.focus_dependency_tokens(slot);
                    let reasons = self.dependencies_mut(slot).take_failure_report();
                    self.report_dependency_failure(reasons, cx);
                }
            }
            Err(error) => {
                if self.dependencies_mut(slot).fail(generation) {
                    self.report_operation_error(copy::DEPENDENCY_FAILED, &error, cx);
                }
            }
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
        self.messages.update(cx, |messages, cx| messages.push(copy::DEPENDENCY_FAILED, detail, cx));
    }

    pub(super) fn dependency_handler(
        &self,
        cx: &mut Context<Self>,
    ) -> ActionHandler<DependencyAction> {
        let entity = cx.entity();
        Rc::new(move |action: DependencyAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.dependency_action(action, cx))
        })
    }

    pub(super) fn dependency_detail_pane(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let selected = self.dependency_path()?;
        let view = self.dependencies_in(self.shown_slot()).detail_view(selected)?;
        Some(dependency_detail_pane(&view, &self.dependency_handler(cx)))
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
        let entity = cx.entity();
        Rc::new(move |token: TokenPointer, pointer: Point<Pixels>, cx: &mut App| {
            entity.update(cx, |this, cx| this.hover_dependency_token(token, pointer, cx))
        })
    }

    pub(super) fn dismiss_dependency_card(&mut self) {
        self.dependency_card.dismiss();
        self.dependencies.iter_mut().for_each(DependencyInsightsModel::clear_token_hover);
    }

    pub(super) fn dependency_card_host(&self, cx: &mut Context<Self>) -> Option<Deferred> {
        let key = self.dependency_card.open()?.to_owned();
        let card = self.dependencies_in(self.shown_slot()).token_card(&key)?;
        let entity = cx.entity();
        let closer = cx.entity();
        let opener = cx.entity();
        let name = card.row.name.clone();
        let on_hover: HoverHandler = Box::new(move |hovered, window, cx| {
            let pointer = window.mouse_position();
            entity.update(cx, |this, cx| {
                this.hover_card(|view| &mut view.dependency_card, &key, *hovered, pointer, None, cx)
            })
        });
        let on_close = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            closer.update(cx, |this, cx| {
                this.dismiss_dependency_card();
                cx.notify();
            })
        };
        let on_details = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            opener.update(cx, |this, cx| this.open_dependency_detail(&name, cx))
        };
        let panel = dependency_hovercard(card, self.dependency_card.pinned(), on_close, on_details)
            .into_any_element();
        Some(hovercard_host(
            panel,
            theme::COMMIT_CARD_WIDTH_PX,
            self.dependency_card.anchor(),
            on_hover,
            None,
        ))
    }

    fn dependency_action(&mut self, action: DependencyAction, cx: &mut Context<Self>) {
        let shared =
            matches!(action, DependencyAction::SyncCorpus | DependencyAction::OpenSettings);
        if self.dependency_tab_active() && !shared {
            self.dependency_tab_action(action, cx);
            cx.notify();
            return;
        }
        match action {
            DependencyAction::CloseDetail => {
                self.dependencies_mut(self.shown_slot()).dismiss_detail()
            }
            DependencyAction::Refresh => {
                let Some(selected) = self.dependency_path() else {
                    return;
                };
                let scan = self.dependencies_in(self.shown_slot()).scanned(selected);
                self.load_dependency_detail(scan, cx);
            }
            DependencyAction::Scan => self.load_dependency_detail(true, cx),
            DependencyAction::SyncCorpus => self.sync_dependency_corpus(cx),
            DependencyAction::OpenSettings => cx.emit(RepositoryEvent::OpenDependencySettings),
            DependencyAction::ToggleFacet(_)
            | DependencyAction::ClearFilters
            | DependencyAction::RevealRow(_)
            | DependencyAction::ToggleCompare
            | DependencyAction::ToggleSidebar
            | DependencyAction::ToggleGroupByRisk
            | DependencyAction::ScanManifests
            | DependencyAction::SelectRow(_)
            | DependencyAction::OpenOrigin => {}
        }
        cx.notify();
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
        cx.subscribe(&beacon, |view, _, _: &CorpusSynced, cx| {
            view.reload_after_corpus_sync(cx);
            cx.notify();
        })
        .detach();
    }

    fn corpus_beacon(&self, cx: &mut Context<Self>) -> Entity<CorpusBeacon> {
        if cx.has_global::<CorpusScheduler>() {
            return cx.global::<CorpusScheduler>().beacon.clone();
        }
        let beacon = cx.new(|_| CorpusBeacon);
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

    fn sync_dependency_corpus(&mut self, cx: &mut Context<Self>) {
        let syncing = self.runtime.dependency_sync_corpus();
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
        match outcome {
            Ok(synced) => {
                for error in sync_failures(&synced) {
                    self.report_operation_error(copy::DEPENDENCY_SYNC_FAILED, &error, cx);
                }
                self.reload_after_corpus_sync(cx);
            }
            Err(error) => self.report_operation_error(copy::DEPENDENCY_SYNC_FAILED, &error, cx),
        }
        cx.notify();
    }
}

struct CorpusBeacon;

struct CorpusSynced;

impl EventEmitter<CorpusSynced> for CorpusBeacon {}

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
    let mut failing = false;
    while let Some(event) = received.recv().await {
        match event {
            CorpusRefreshEvent::Syncing => {
                job =
                    Some(jobs.update(cx, |jobs, cx| {
                        jobs.start(copy::JOB_REFRESHING_ADVISORY_CORPUS, cx)
                    }));
            }
            CorpusRefreshEvent::Settled(result) => {
                let errors = corpus_errors(&result);
                if let Some(id) = job.take() {
                    let outcome =
                        if errors.is_empty() { JobOutcome::Finished } else { JobOutcome::Failed };
                    settle(&jobs, &messages, id, outcome, cx);
                }
                if !errors.is_empty() && !failing {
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
                failing = !errors.is_empty();
                if matches!(result, Ok(Some(_))) {
                    beacon.update(cx, |_, cx| cx.emit(CorpusSynced));
                }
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
