use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::Result;

use super::RepositoryView;
use crate::copy;
use crate::jobs::{JobOutcome, is_cancelled, settle, track};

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
            match &outcome {
                Err(error) if is_cancelled(error) => discard(&jobs, &messages, id, cx),
                Err(_) => settle(&jobs, &messages, id, JobOutcome::Failed, cx),
                Ok(_) => settle(&jobs, &messages, id, JobOutcome::Finished, cx),
            }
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
        let kept = self.flights.remove(&LoadKind::Repository);
        for (_, (id, _task)) in std::mem::take(&mut self.flights) {
            self.finish_cancelled(id, cx);
        }
        self.flights.extend(kept.map(|flight| (LoadKind::Repository, flight)));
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

fn discard(
    jobs: &gpui::Entity<crate::jobs::BackgroundJobs>,
    messages: &gpui::Entity<crate::messages::MessageCentre>,
    id: u64,
    cx: &mut AsyncApp,
) {
    if let Err(error) = jobs.update(cx, |jobs, cx| jobs.discard(id, cx)) {
        crate::messages::deliver_from_task(
            messages,
            copy::JOB_UNTRACKED,
            Some(error.to_string()),
            cx,
        );
    }
}
