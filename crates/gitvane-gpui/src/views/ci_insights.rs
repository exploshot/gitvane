use std::collections::BTreeSet;

use gpui::{AsyncApp, Context, Entity, WeakEntity};
use shared_errors::Result;
use shared_types::CiInsights;

use crate::copy;
use crate::jobs::{BackgroundJobs, track_classified};
use crate::messages::{MessageCentre, deliver_from_task};
use crate::model::ci_job_outcome;

pub fn spawn_ci_insights<V: 'static>(
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    loading: impl Future<Output = Result<CiInsights>> + 'static,
    cx: &mut Context<V>,
    apply: impl FnOnce(&mut V, Result<CiInsights>, &mut Context<V>) + 'static,
) {
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        let outcome = track_classified(
            &jobs,
            &messages,
            copy::JOB_LOADING_CI_INSIGHTS,
            loading,
            ci_job_outcome,
            cx,
        )
        .await;
        if let Ok(CiInsights::Ready(report)) = &outcome {
            let details: BTreeSet<String> = report
                .diagnostics
                .iter()
                .map(|diagnostic| format!("run {}: {}", diagnostic.run_id, diagnostic.message))
                .collect();
            for detail in details {
                deliver_from_task(&messages, copy::CI_RUN_READ_FAILED, Some(detail), cx);
            }
        }
        if let Some(view) = this.upgrade() {
            view.update(cx, |view, cx| {
                apply(view, outcome, cx);
                cx.notify();
            });
        }
    })
    .detach();
}
