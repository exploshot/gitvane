use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{pressable, progress_bar};
use crate::copy;
use crate::element_ids::{
    FOOTER_JOBS_ID, FOOTER_JOBS_SELECTOR, JOBS_PANEL_SELECTOR, job_row_selector,
};
use crate::jobs::{ActiveJob, BackgroundJobs, FinishedJob, JobOutcome, JobStage};
use crate::theme;

fn stage_mark(stage: JobStage) -> &'static str {
    match stage {
        JobStage::Queued => copy::JOB_QUEUED_MARK,
        JobStage::Running => copy::JOB_RUNNING_MARK,
    }
}

fn outcome_text(outcome: JobOutcome) -> &'static str {
    match outcome {
        JobOutcome::Finished => copy::JOB_FINISHED,
        JobOutcome::Failed => copy::JOB_FAILED,
        JobOutcome::Cancelled => copy::JOB_CANCELLED,
    }
}

pub fn jobs_trigger(
    jobs: &BackgroundJobs,
    open: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<Stateful<Div>> {
    if !jobs.visible() && !open {
        return None;
    }
    let content = match jobs.current() {
        Some(job) => div()
            .flex()
            .items_center()
            .gap_1()
            .child(stage_mark(job.stage))
            .child(div().truncate().child(job.label.clone()))
            .children(job.percent().map(progress_bar))
            .children((jobs.others() > 0).then(|| div().child(copy::more_jobs(jobs.others())))),
        None => div().child(copy::JOBS_DONE_MARK),
    };
    Some(
        pressable(
            div().debug_selector(|| FOOTER_JOBS_SELECTOR.to_owned()).min_w_0().flex_shrink(),
            FOOTER_JOBS_ID,
            true,
            toggle,
        )
        .child(content),
    )
}

fn job_row(id: u64, label: SharedString, status: Option<SharedString>) -> Div {
    let selector = job_row_selector(id);
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .py_1()
        .child(div().truncate().child(label))
        .children(status.map(|status| div().text_color(rgb(theme::TEXT_MUTED)).child(status)))
}

fn active_row(job: &ActiveJob) -> Div {
    let status = job.percent().map(copy::percent_label).map(SharedString::from);
    job_row(job.id, job.label.clone(), status)
}

fn finished_row(job: &FinishedJob) -> Div {
    job_row(job.id, job.label.clone(), Some(SharedString::from(outcome_text(job.outcome))))
}

fn section(title: &'static str) -> Div {
    div().text_xs().text_color(rgb(theme::TEXT_MUTED)).pt_2().child(title)
}

pub fn jobs_panel(jobs: &BackgroundJobs) -> Div {
    let idle = !jobs.visible();
    let running = jobs.running().collect::<Vec<_>>();
    let queued = jobs.queued().collect::<Vec<_>>();
    div()
        .debug_selector(|| JOBS_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .w(px(theme::JOBS_PANEL_WIDTH_PX))
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::SURFACE_RAISED))
        .child(div().text_xs().text_color(rgb(theme::TEXT_MUTED)).child(copy::JOBS_HEADING))
        .children(idle.then(|| div().child(copy::JOBS_IDLE)))
        .children((!running.is_empty()).then(|| section(copy::JOBS_RUNNING)))
        .children(running.into_iter().map(active_row))
        .children((!queued.is_empty()).then(|| section(copy::JOBS_QUEUED)))
        .children(queued.into_iter().map(active_row))
        .children((!jobs.finished().is_empty()).then(|| section(copy::JOBS_RECENT)))
        .children(jobs.finished().iter().rev().map(finished_row))
}
