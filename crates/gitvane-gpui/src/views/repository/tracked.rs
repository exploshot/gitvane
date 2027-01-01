use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::Result;
use texts::Caption;

use super::RepositoryView;
use crate::copy;
use crate::jobs::{
    JobOutcome, discard, is_cancelled, run_started, settle, settle_work, tracked_view,
};
use crate::messages::push_note;
use crate::model::ExploreKind;
use crate::runtime::ReadStart;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum LoadKind {
    Repository,
    StackLandings,
    Listings,
    Identity,
    Coupling,
    Divergence,
    Inspection,
    Blame,
    Diff { review: bool },
    Highlight { review: bool },
    Subtrees,
    Working,
    Stats,
    BranchContains,
    FileSearch,
    WorktreeStatus,
    CommandOptions,
    MessageInsights,
    Stacks,
    Leases,
    SelectionCheck,
    HistoryCheck,
    DependencyDetail,
    DependencyOrigin,
    DependencyLicence,
    DependencyExplore(ExploreKind),
    PeriodDependencies,
    AiHelpOff,
    CodeNotes,
}

tracked_view!(RepositoryView);

impl RepositoryView {
    pub(super) fn spawn_loading<T: 'static>(
        &mut self,
        label: impl Into<Caption>,
        work: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
    ) {
        let label: Caption = label.into();
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        let id = jobs.update(cx, |jobs, cx| jobs.start_routine(label, cx));
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                settle_work(&jobs, &messages, id, work, |_| JobOutcome::Finished, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.background_loads.remove(&id);
                    apply(view, outcome, cx);
                    cx.notify();
                });
            }
        });
        self.background_loads.insert(id, task);
    }

    pub(super) fn spawn_restore<T: 'static>(
        &mut self,
        loading: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
    ) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = loading.await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| apply(view, outcome, cx));
        })
        .detach();
    }

    pub(super) fn spawn_tracked_if<T: 'static>(
        &self,
        label: impl Into<Option<::texts::Text>>,
        work: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        admits: impl Fn(&mut Self) -> bool + 'static,
        apply: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
    ) {
        self.spawn_tracked(label, work, cx, move |view, outcome, cx| {
            if !admits(view) {
                return;
            }
            apply(view, outcome, cx);
        });
    }

    pub(super) fn spawn_single_flight<T: 'static>(
        &mut self,
        kind: LoadKind,
        label: impl Into<Caption>,
        work: impl Future<Output = Result<T>> + ReadStart + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
    ) {
        let label: Caption = label.into();
        self.cancel_flight(kind, cx);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let id = jobs.update(cx, |jobs, cx| match work.read_start() {
            Some(_) => jobs.enqueue_routine(label, cx),
            None => jobs.start_routine(label, cx),
        });
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = run_started(&jobs, &messages, id, work, cx).await;
            match &outcome {
                Err(error) if is_cancelled(error) => discard(&jobs, &messages, id, cx),
                Err(_) => settle(&jobs, &messages, id, JobOutcome::Failed, cx),
                Ok(_) => settle(&jobs, &messages, id, JobOutcome::Finished, cx),
            }
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.flights.remove(&kind);
                    apply(view, outcome, cx);
                    if view.pending.remove(&kind) {
                        view.rerun(kind, cx);
                    }
                    cx.notify();
                });
            }
        });
        self.flights.insert(kind, (id, task));
    }

    pub(super) fn coalesced(&mut self, kind: LoadKind) -> bool {
        let busy = self.flights.contains_key(&kind);
        if busy {
            self.pending.insert(kind);
        }
        busy
    }

    fn rerun(&mut self, kind: LoadKind, cx: &mut Context<Self>) {
        match kind {
            LoadKind::Repository => self.start_reload(cx),
            LoadKind::Listings => self.load_listings(cx),
            LoadKind::Identity => self.load_identity(cx),
            LoadKind::CodeNotes => self.load_code_notes(cx),
            LoadKind::Subtrees => self.load_subtrees(cx),
            LoadKind::WorktreeStatus => self.pump_worktree_reads(cx),
            LoadKind::Working => self.load_working(self.working_target(), None, cx),
            LoadKind::Stats => {
                let target = self.working_target();
                let generation = self.working_model_mut(target).generation();
                self.load_working_stats(generation, target, None, cx);
            }
            LoadKind::Diff { .. } => {
                if let Some(side) = self.working_side {
                    self.refresh_working_diff(side, cx);
                }
            }
            LoadKind::Highlight { .. }
            | LoadKind::Coupling
            | LoadKind::Divergence
            | LoadKind::Inspection
            | LoadKind::Blame
            | LoadKind::CommandOptions
            | LoadKind::MessageInsights
            | LoadKind::BranchContains
            | LoadKind::FileSearch
            | LoadKind::Stacks
            | LoadKind::StackLandings
            | LoadKind::Leases
            | LoadKind::SelectionCheck
            | LoadKind::HistoryCheck
            | LoadKind::DependencyDetail
            | LoadKind::DependencyOrigin
            | LoadKind::DependencyLicence
            | LoadKind::DependencyExplore(_)
            | LoadKind::PeriodDependencies
            | LoadKind::AiHelpOff => {}
        }
    }

    pub(super) fn cancel_flight(&mut self, kind: LoadKind, cx: &mut Context<Self>) {
        if let Some((id, _task)) = self.flights.remove(&kind) {
            self.finish_cancelled(id, cx);
        }
    }

    pub(super) fn cancel_flights(&mut self, cx: &mut Context<Self>) {
        let kept = self.flights.remove(&LoadKind::Repository);
        if self.flights.contains_key(&LoadKind::FileSearch) {
            self.code_search.clear();
        }
        for (_, (id, _task)) in std::mem::take(&mut self.flights) {
            self.finish_cancelled(id, cx);
        }
        self.pending.retain(|kind| *kind == LoadKind::Repository);
        self.flights.extend(kept.map(|flight| (LoadKind::Repository, flight)));
    }

    pub(super) fn cancel_all_flights(&mut self, cx: &mut Context<Self>) {
        self.cancel_flights(cx);
        self.cancel_flight(LoadKind::Repository, cx);
        for (id, _task) in std::mem::take(&mut self.background_loads) {
            self.finish_cancelled(id, cx);
        }
        self.pending.clear();
    }

    fn finish_cancelled(&self, id: u64, cx: &mut Context<Self>) {
        let outcome = self.jobs.update(cx, |jobs, cx| jobs.discard(id, cx));
        if let Err(error) = outcome {
            push_note(&self.messages, copy::JOB_UNTRACKED, Some(error.to_string()), cx);
        }
    }
}
