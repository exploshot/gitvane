use std::collections::BTreeSet;

use gpui::{App, AsyncApp, Entity};
use shared_errors::Result;
use workspace_runtime::build_window::DueBuildReport;

use crate::copy;
use crate::jobs::{BackgroundJobs, JobOutcome, track_routine};
use crate::messages::{MessageCentre, deliver_from_task};
use crate::model::ensure_build_started;
use crate::runtime::RepositoryRuntime;
use crate::theme;

pub fn follow_due_builds(
    runtime: RepositoryRuntime,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    cx: &App,
) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut reported = BTreeSet::new();
        loop {
            cx.background_executor().timer(theme::DUE_BUILD_INTERVAL).await;
            let outcome = track_routine(
                &jobs,
                &messages,
                copy::JOB_RUNNING_DUE_BUILDS,
                runtime.run_due_builds(),
                |_| JobOutcome::Finished,
                cx,
            )
            .await;
            let failures = failure_lines(outcome);
            for line in failures.difference(&reported) {
                let detail = Some(line.clone());
                deliver_from_task(&messages, copy::MULTIPLAN_DUE_BUILDS_FAILED, detail, cx);
            }
            reported = failures;
        }
    })
    .detach();
}

fn failure_lines(outcome: Result<DueBuildReport>) -> BTreeSet<String> {
    match outcome {
        Ok(report) => {
            let unstarted = report.started.iter().filter_map(|execution| {
                let error = ensure_build_started(execution).err()?;
                Some(format!("{}: {error}", execution.package.title))
            });
            report.failures.iter().map(ToString::to_string).chain(unstarted).collect()
        }
        Err(error) => BTreeSet::from([error.to_string()]),
    }
}
