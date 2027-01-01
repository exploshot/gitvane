use std::collections::BTreeSet;

use gitvane_core::notifications::NightBuildTally;
use gpui::{App, AppContext, AsyncApp, Entity};
use shared_errors::Result;
use workspace_runtime::build_window::{
    DueBuildReport, DueBuildStop, DueBuildStopReason, MAX_SCHEDULED_ATTEMPTS,
};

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
    night_builds: Entity<NightBuildTally>,
    cx: &App,
) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let reported = cx.new(|_| BTreeSet::<String>::new());
        loop {
            cx.background_executor().timer(theme::DUE_BUILD_INTERVAL).await;
            let (runtime, jobs, messages) = (runtime.clone(), jobs.clone(), messages.clone());
            let reported = reported.clone();
            let night_builds = night_builds.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                let outcome = track_routine(
                    &jobs,
                    &messages,
                    copy::JOB_RUNNING_DUE_BUILDS,
                    runtime.run_due_builds(),
                    |_| JobOutcome::Finished,
                    cx,
                )
                .await
                .inspect(|report| night_builds.update(cx, |tally, _| tally.add(report)));
                for line in failure_lines(outcome) {
                    if reported.update(cx, |reported, _| reported.insert(line.clone())) {
                        let detail = Some(line);
                        deliver_from_task(&messages, copy::MULTIPLAN_DUE_BUILDS_FAILED, detail, cx);
                    }
                }
            })
            .detach();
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
            let stopped = report.stopped.iter().map(stopped_line);
            report
                .failures
                .iter()
                .map(ToString::to_string)
                .chain(unstarted)
                .chain(stopped)
                .collect()
        }
        Err(error) => BTreeSet::from([error.to_string()]),
    }
}

fn stopped_line(stop: &DueBuildStop) -> String {
    match &stop.reason {
        DueBuildStopReason::Cancelled => copy::due_build_cancelled(&stop.title),
        DueBuildStopReason::Exhausted { opened, cause } => {
            let line = copy::due_build_exhausted(&stop.title, MAX_SCHEDULED_ATTEMPTS, opened);
            match cause {
                Some(cause) => format!("{line} ({cause})"),
                None => line,
            }
        }
    }
}
