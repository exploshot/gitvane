use std::path::PathBuf;

use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::Result;
use shared_types::repository_insights::OwnershipGaps;

use super::RepositoryView;
use crate::copy;
use crate::model::{OwnershipEffect, OwnershipInputs, ownership_window_start};
use crate::theme;

impl RepositoryView {
    pub(super) fn load_ownership_gaps(&mut self, cx: &mut Context<Self>) {
        let inputs = OwnershipInputs::new(self.working.head_sha(), self.working.row_paths());
        self.start_ownership_gaps(inputs, cx);
    }

    fn start_ownership_gaps(&mut self, inputs: OwnershipInputs, cx: &mut Context<Self>) {
        if let Some(generation) = self.ownership.request(inputs) {
            let path = self.path.clone();
            self.read_ownership_gaps(generation, path, Some(copy::JOB_LOADING_OWNERSHIP), cx);
        }
    }

    fn read_ownership_gaps(
        &mut self,
        generation: u64,
        path: PathBuf,
        label: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        let reading = self.runtime.ownership_gaps(path.clone(), ownership_window_start());
        self.spawn_tracked(label, reading, cx, move |view, outcome, cx| {
            view.apply_ownership_gaps(generation, path, outcome, cx)
        });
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
            OwnershipEffect::Stale => return,
            OwnershipEffect::Settled => {}
            OwnershipEffect::Building => return self.retry_ownership_gaps(generation, path, cx),
            OwnershipEffect::Unavailable(reason) => {
                let group = self.path.display().to_string();
                self.messages.update(cx, |messages, cx| {
                    messages.report_ownership_unavailable(&group, reason, cx);
                });
            }
            OwnershipEffect::Failed(error) => {
                self.report_operation_error(copy::OWNERSHIP_UNAVAILABLE, &error, cx)
            }
        }
        if let Some(inputs) = self.ownership.take_pending() {
            self.start_ownership_gaps(inputs, cx);
        }
    }

    fn retry_ownership_gaps(&mut self, generation: u64, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(theme::OWNERSHIP_RETRY_INTERVAL).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.ownership.admits(generation) && view.path == path {
                        view.read_ownership_gaps(generation, path, None, cx);
                    }
                });
            }
        })
        .detach();
    }
}
