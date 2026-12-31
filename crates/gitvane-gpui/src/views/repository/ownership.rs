use std::path::PathBuf;

use gpui::Context;
use shared_errors::Result;
use shared_types::repository_insights::OwnershipGaps;

use super::RepositoryView;
use crate::copy;
use crate::model::{OwnershipEffect, OwnershipInputs, ownership_window_start};

impl RepositoryView {
    pub(super) fn load_ownership_gaps(&mut self, cx: &mut Context<Self>) {
        if self.kind().history_only() {
            return;
        }
        let inputs = OwnershipInputs::new(self.working.head_sha(), self.working.row_paths());
        self.start_ownership_gaps(inputs, cx);
    }

    fn start_ownership_gaps(&mut self, inputs: OwnershipInputs, cx: &mut Context<Self>) {
        if let Some(generation) = self.ownership.request(inputs) {
            let path = self.path.clone();
            let (subscription, reading) =
                self.runtime.ownership_gaps(path.clone(), ownership_window_start());
            self.ownership_subscription = Some(subscription);
            self.spawn_loading(
                copy::JOB_LOADING_OWNERSHIP,
                reading,
                cx,
                move |view, outcome, cx| view.apply_ownership_gaps(generation, path, outcome, cx),
            );
        }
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
            OwnershipEffect::Building => return,
            OwnershipEffect::Unavailable(reason) => self.messages.update(cx, |messages, cx| {
                messages.report_ownership_unavailable(&self.path, reason, cx);
            }),
        }
        if let Some(inputs) = self.ownership.take_pending() {
            self.start_ownership_gaps(inputs, cx);
        }
    }
}
