use std::collections::BTreeSet;
use std::future::Future;

use gpui::{AsyncApp, Context, Entity, WeakEntity};
use shared_errors::Result;
use shared_types::CiInsights;

use crate::copy;
use crate::jobs::{BackgroundJobs, track_classified};
use crate::messages::{MessageCentre, deliver_from_task};
use crate::model::{CiInsightsBody, ci_job_outcome};

pub fn spawn_ci_insights<V: 'static>(
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    loading: impl Future<Output = Result<CiInsights>> + 'static,
    cx: &mut Context<V>,
    apply: impl FnOnce(&mut V, Result<CiInsightsBody>, &mut Context<V>) + 'static,
) {
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        let outcome = track_classified(
            &jobs,
            &messages,
            copy::JOB_LOADING_CI_INSIGHTS,
            convert(loading),
            |(insights, _)| ci_job_outcome(insights),
            cx,
        )
        .await;
        if let Ok((CiInsights::Ready(report), _)) = &outcome {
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
                apply(view, outcome.map(|(_, body)| body), cx);
                cx.notify();
            });
        }
    })
    .detach();
}

async fn convert(
    loading: impl Future<Output = Result<CiInsights>>,
) -> Result<(CiInsights, CiInsightsBody)> {
    let insights = loading.await?;
    let body = CiInsightsBody::from_insights(insights.clone())?;
    Ok((insights, body))
}
