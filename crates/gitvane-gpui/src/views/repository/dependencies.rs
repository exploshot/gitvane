use gpui::{AsyncApp, Context, Div, WeakEntity};
use shared_errors::Result;

use crate::copy;
use crate::jobs::track;
use crate::organisms::dependency_banner;

use gitvane_core::dependency_local::DependencyDiffSummary;

use super::RepositoryView;

impl RepositoryView {
    pub(super) fn load_dependencies(&mut self, cx: &mut Context<Self>) {
        let Some(load) = self.dependencies.begin(&self.diff.new_paths()) else {
            return;
        };
        let reading =
            self.runtime.dependency_summary(self.path.clone(), load.head, load.base, load.paths);
        let generation = load.generation;
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track(&jobs, &messages, copy::JOB_LOADING_DEPENDENCIES, reading, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_dependencies(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn apply_dependencies(
        &mut self,
        generation: u64,
        outcome: Result<DependencyDiffSummary>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(summary) => {
                self.dependencies.apply(generation, summary);
            }
            Err(error) => {
                if self.dependencies.fail(generation) {
                    self.messages.update(cx, |messages, cx| {
                        messages.push(copy::DEPENDENCY_FAILED, Some(error.to_string()), cx)
                    });
                }
            }
        }
        cx.notify();
    }

    pub(super) fn dependency_banner(&self) -> Option<Div> {
        self.dependencies.view().map(|view| dependency_banner(&view))
    }
}
