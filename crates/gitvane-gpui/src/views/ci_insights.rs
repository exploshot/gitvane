use std::collections::BTreeSet;
use std::future::Future;

use gpui::{
    App, AsyncApp, ClipboardItem, Context, Entity, ScrollHandle, Task, WeakEntity, Window, px,
};
use shared_errors::{Error, Result};
use shared_types::CiInsights;

use crate::atoms::{flow_width_px, jump_to_row, keep_top};
use crate::copy;
use crate::jobs::{BackgroundJobs, track_classified};
use crate::messages::{MessageCentre, MessageSeverity, deliver_from_task};
use crate::model::{CheckLog, CiInsightsBody, ci_job_outcome};
use crate::theme;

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
    let body = CiInsightsBody::from_insights(&insights)?;
    Ok((insights, body))
}

pub fn load_when_settled<V: 'static>(
    view: &mut V,
    slot: fn(&mut V) -> &mut Option<Task<()>>,
    load: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) {
    let moving = slot(view).is_some();
    if !moving {
        load(view, cx);
    }
    let settling = cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        cx.background_executor().timer(theme::PR_SELECTION_SETTLE).await;
        if let Some(view) = this.upgrade() {
            view.update(cx, |view, cx| {
                *slot(view) = None;
                if moving {
                    load(view, cx);
                    cx.notify();
                }
            });
        }
    });
    *slot(view) = Some(settling);
}

pub fn copy_log_to_clipboard(
    log: Option<&CheckLog>,
    messages: &Entity<MessageCentre>,
    cx: &mut App,
) -> Result<()> {
    let log = log.ok_or_else(|| Error::Validation {
        reason: copy::REVIEW_CHECK_LOG_COPY_UNAVAILABLE.to_owned(),
    })?;
    let text = log.copyable_text()?;
    let announcement = if log.truncated() {
        copy::REVIEW_CHECK_LOG_COPIED_TRUNCATED
    } else {
        copy::REVIEW_CHECK_LOG_COPIED
    };
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    messages.update(cx, |messages, cx| {
        messages.push_severity(MessageSeverity::Info, announcement, None, None, cx)
    });
    Ok(())
}

pub fn toggle_log_wrap(log: &mut CheckLog, scroll: &ScrollHandle) {
    let width = flow_width_px(scroll);
    let before = log.row_heights(width);
    log.toggle_wrap();
    let after = log.row_heights(width);
    keep_top(scroll, &before, &after);
}

pub fn apply_log_reveal(log: &mut CheckLog, scroll: &ScrollHandle, window: &mut Window) {
    let Some(position) = log.take_reveal() else {
        return;
    };
    let heights = log.row_heights(flow_width_px(scroll));
    if scroll.bounds().size.height <= px(0.0) {
        window.request_animation_frame();
    }
    jump_to_row(scroll, &heights, position);
}
