use std::path::PathBuf;

use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::Result;
use shared_types::repository_insights::OwnershipGaps;

use super::RepositoryView;
use crate::copy;
use crate::model::{OwnershipEffect, ownership_window_start};
use crate::theme;

impl RepositoryView {
    pub(super) fn load_ownership_gaps(&mut self, cx: &mut Context<Self>) {
        let generation = self.ownership.begin();
        let path = self.path.clone();
        let reading = self.runtime.ownership_gaps(path.clone(), ownership_window_start());
        self.spawn_tracked(copy::JOB_LOADING_OWNERSHIP, reading, cx, move |view, outcome, cx| {
            view.apply_ownership_gaps(generation, path, outcome, cx)
        });
    }

    fn poll_ownership_gaps(&mut self, generation: u64, path: PathBuf, cx: &mut Context<Self>) {
        let reading = self.runtime.ownership_gaps(path.clone(), ownership_window_start());
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = reading.await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    view.apply_ownership_gaps(generation, path, outcome, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn apply_ownership_gaps(
        &mut self,
        generation: u64,
        path: PathBuf,
        outcome: Result<OwnershipGaps>,
        cx: &mut Context<Self>,
    ) {
        if path != self.path {
            return;
        }
        match self.ownership.apply(generation, outcome) {
            OwnershipEffect::Stale | OwnershipEffect::Settled => {}
            OwnershipEffect::Building => self.retry_ownership_gaps(generation, path, cx),
            OwnershipEffect::Failed(error) => {
                self.report_operation_error(copy::OWNERSHIP_UNAVAILABLE, &error, cx)
            }
        }
    }

    fn retry_ownership_gaps(&mut self, generation: u64, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(theme::OWNERSHIP_RETRY_INTERVAL).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.ownership.admits(generation) && view.path == path {
                        view.poll_ownership_gaps(generation, path, cx);
                    }
                });
            }
        })
        .detach();
    }
}
