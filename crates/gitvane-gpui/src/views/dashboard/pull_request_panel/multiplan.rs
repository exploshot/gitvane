use gpui::{AsyncApp, Context, WeakEntity};
use shared_errors::{Error, Result};
use shared_types::multiplan::MultiplanAnalysis;

use super::PullRequestPanel;
use crate::copy;
use crate::jobs::track;
use crate::model::{MultiplanLoad, ensure_build_started};

impl PullRequestPanel {
    pub(super) fn open_multiplan(&mut self, cx: &mut Context<Self>) {
        self.multiplan.selected = true;
        self.multiplan.load = MultiplanLoad::Loading;
        self.multiplan_generation += 1;
        let generation = self.multiplan_generation;
        let loading = self.runtime.multiplans();
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLANS,
            copy::MULTIPLAN_LIST_FAILED,
            generation,
            loading,
            cx,
            |panel, list, cx| {
                panel.multiplan.set_list(list);
                if let Some(id) = panel.multiplan.current().map(str::to_owned) {
                    panel.select_multiplan(&id, cx);
                }
            },
        );
        cx.notify();
    }

    pub(super) fn select_multiplan(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.multiplan.select(id) {
            self.report_multiplan(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
            return;
        }
        self.multiplan_generation += 1;
        let generation = self.multiplan_generation;
        let loading = self.runtime.multiplan_analysis(id.to_owned());
        self.spawn_multiplan(
            copy::JOB_LOADING_MULTIPLAN,
            copy::MULTIPLAN_LOAD_FAILED,
            generation,
            loading,
            cx,
            |panel, analysis, cx| {
                if let Err(error) = panel.multiplan.set_analysis(&analysis) {
                    panel.report_multiplan(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
                }
            },
        );
        cx.notify();
    }

    pub(super) fn toggle_multiplan_guide(&mut self, cx: &mut Context<Self>) {
        self.multiplan.guide_visible = !self.multiplan.guide_visible;
        cx.notify();
    }

    pub(super) fn pick_multiplan_pr(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.multiplan.select_approval_pr(id) {
            self.report_multiplan(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_multiplan_confirm(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.multiplan.toggle_confirmed() {
            self.report_multiplan(copy::MULTIPLAN_LOAD_FAILED, &error, cx);
        }
        cx.notify();
    }

    pub(super) fn approve_multiplan_pr(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.multiplan.approval().and_then(|view| view.target.clone()) else {
            return;
        };
        let runtime = self.runtime.clone();
        let approving = runtime.approve_multiplan(
            target.multiplan_id.clone(),
            target.pr_key,
            target.revision,
            target.content_hash,
        );
        let reloading = runtime.multiplan_analysis(target.multiplan_id);
        self.run_multiplan_action(
            copy::JOB_APPROVING_MULTIPLAN,
            copy::MULTIPLAN_APPROVE_FAILED,
            async move {
                approving.await?;
                reloading.await
            },
            cx,
        );
    }

    pub(super) fn start_multiplan_pr_build(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.multiplan.approval().and_then(|view| view.target.clone()) else {
            return;
        };
        let runtime = self.runtime.clone();
        let starting = runtime.start_multiplan_build(
            target.multiplan_id.clone(),
            target.pr_key,
            target.repository_id,
            target.target_branch,
        );
        let reloading = runtime.multiplan_analysis(target.multiplan_id);
        self.run_multiplan_action(
            copy::JOB_STARTING_MULTIPLAN_BUILD,
            copy::MULTIPLAN_START_FAILED,
            async move {
                ensure_build_started(&starting.await?)?;
                reloading.await
            },
            cx,
        );
    }

    pub(super) fn refresh_multiplan_builds(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.multiplan.current().map(str::to_owned) else {
            return;
        };
        let queued = self.runtime.queued_multiplan_builds(id.clone());
        let reloading = self.runtime.multiplan_analysis(id);
        self.run_multiplan_action(
            copy::JOB_REFRESHING_MULTIPLAN_BUILDS,
            copy::MULTIPLAN_REFRESH_FAILED,
            async move {
                queued.await?;
                reloading.await
            },
            cx,
        );
    }

    fn run_multiplan_action(
        &mut self,
        label: &'static str,
        failure: &'static str,
        work: impl Future<Output = Result<MultiplanAnalysis>> + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.multiplan.set_busy(true) {
            self.report_multiplan(failure, &error, cx);
            return;
        }
        let generation = self.multiplan_generation;
        let jobs = self.jobs.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, label, work, cx).await;
            if let Some(panel) = this.upgrade() {
                panel.update(cx, |panel, cx| {
                    if panel.multiplan_generation == generation {
                        let applied = outcome.and_then(|analysis| {
                            panel.multiplan.set_busy(false)?;
                            panel.multiplan.set_analysis(&analysis)
                        });
                        if let Err(error) = applied {
                            panel.report_multiplan(failure, &error, cx);
                            if let Err(error) = panel.multiplan.set_busy(false) {
                                panel.report_multiplan(failure, &error, cx);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn report_multiplan(&self, summary: &'static str, error: &Error, cx: &mut Context<Self>) {
        self.messages
            .update(cx, |messages, cx| messages.push(summary, Some(error.to_string()), cx));
    }

    fn spawn_multiplan<T: 'static>(
        &self,
        label: &'static str,
        failure: &'static str,
        generation: u64,
        work: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let jobs = self.jobs.clone();
        let messages = self.messages.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = track(&jobs, &messages, label, work, cx).await;
            if let Some(panel) = this.upgrade() {
                panel.update(cx, |panel, cx| {
                    if panel.multiplan_generation == generation {
                        match outcome {
                            Ok(value) => apply(panel, value, cx),
                            Err(error) => {
                                if panel.multiplan.load == MultiplanLoad::Loading {
                                    panel.multiplan.load = MultiplanLoad::Failed;
                                }
                                panel.report_multiplan(failure, &error, cx);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
