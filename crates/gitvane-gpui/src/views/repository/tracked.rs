use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::Result;

use super::RepositoryView;
use crate::copy;
use crate::jobs::{JobOutcome, discard, is_cancelled, settle, track};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum LoadKind {
    Repository,
    Listings,
    Identity,
    Coupling,
    Divergence,
    Preview,
    Inspection,
    Diff { review: bool },
    Subtrees,
    Working,
    Stats,
    WorktreeStatus,
    CommandOptions,
    MessageInsights,
    Stacks,
    Leases,
}

impl RepositoryView {
    pub(super) fn spawn_tracked<T: 'static>(
        &self,
        label: impl Into<Option<&'static str>>,
        work: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
    ) {
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let label = label.into();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = match label {
                Some(label) => track(&jobs, &messages, label, work, cx).await,
                None => work.await,
            };
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    apply(view, outcome, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn spawn_single_flight<T: 'static>(
        &mut self,
        kind: LoadKind,
        label: &'static str,
        work: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
    ) {
        self.cancel_flight(kind, cx);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        let id = jobs.update(cx, |jobs, cx| jobs.start(label, cx));
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = work.await;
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
            LoadKind::Repository => self.reload(cx),
            LoadKind::Listings => self.load_listings(cx),
            LoadKind::Identity => self.load_identity(cx),
            LoadKind::Subtrees => self.load_subtrees(cx),
            LoadKind::WorktreeStatus => self.pump_worktree_reads(cx),
            LoadKind::Working => self.load_working(self.working_target(), cx),
            LoadKind::Stats => {
                let target = self.working_target();
                let generation = self.working_model_mut(target).generation();
                self.load_working_stats(generation, target, cx);
            }
            LoadKind::Diff { .. } => {
                if let Some(side) = self.working_side {
                    self.load_working_diff(side, cx);
                }
            }
            LoadKind::Coupling
            | LoadKind::Divergence
            | LoadKind::Preview
            | LoadKind::Inspection
            | LoadKind::CommandOptions
            | LoadKind::MessageInsights
            | LoadKind::Stacks
            | LoadKind::Leases => {}
        }
    }

    fn cancel_flight(&mut self, kind: LoadKind, cx: &mut Context<Self>) {
        if let Some((id, _task)) = self.flights.remove(&kind) {
            self.finish_cancelled(id, cx);
        }
    }

    pub(super) fn cancel_flights(&mut self, cx: &mut Context<Self>) {
        let kept = self.flights.remove(&LoadKind::Repository);
        for (_, (id, _task)) in std::mem::take(&mut self.flights) {
            self.finish_cancelled(id, cx);
        }
        self.pending.retain(|kind| *kind == LoadKind::Repository);
        self.flights.extend(kept.map(|flight| (LoadKind::Repository, flight)));
    }

    pub(super) fn cancel_all_flights(&mut self, cx: &mut Context<Self>) {
        self.cancel_flights(cx);
        self.cancel_flight(LoadKind::Repository, cx);
        self.pending.clear();
    }

    fn finish_cancelled(&self, id: u64, cx: &mut Context<Self>) {
        let outcome = self.jobs.update(cx, |jobs, cx| jobs.discard(id, cx));
        if let Err(error) = outcome {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::JOB_UNTRACKED, Some(error.to_string()), cx)
            });
        }
    }
}
