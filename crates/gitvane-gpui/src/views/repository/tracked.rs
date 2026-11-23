use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::Result;

use super::RepositoryView;
use crate::copy;
use crate::jobs::{JobOutcome, failure_outcome, settle, track};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum LoadKind {
    Subtrees,
    Working { inspected: bool },
    Stats { inspected: bool, staged: bool },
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
            let settled = outcome.as_ref().map_or_else(failure_outcome, |_| JobOutcome::Finished);
            settle(&jobs, &messages, id, settled, cx);
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.flights.remove(&kind);
                    apply(view, outcome, cx);
                    cx.notify();
                });
            }
        });
        self.flights.insert(kind, (id, task));
    }

    fn cancel_flight(&mut self, kind: LoadKind, cx: &mut Context<Self>) {
        if let Some((id, _task)) = self.flights.remove(&kind) {
            self.finish_cancelled(id, cx);
        }
    }

    pub(super) fn cancel_flights(&mut self, cx: &mut Context<Self>) {
        for (_, (id, _task)) in std::mem::take(&mut self.flights) {
            self.finish_cancelled(id, cx);
        }
    }

    fn finish_cancelled(&self, id: u64, cx: &mut Context<Self>) {
        let outcome = self.jobs.update(cx, |jobs, cx| jobs.finish(id, JobOutcome::Cancelled, cx));
        if let Err(error) = outcome {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::JOB_UNTRACKED, Some(error.to_string()), cx)
            });
        }
    }
}
