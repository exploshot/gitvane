use crate::molecules::content_layout as layout;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Div, FocusHandle, Pixels, SharedString, Stateful, Svg,
    Window, div, rgb,
};
use texts::{Caption, Label};

use crate::atoms::{
    IconName, icon, press, pressable, progress_bar, progress_bar_indeterminate, text_action,
};
use crate::copy;
use crate::element_ids::{
    FOOTER_JOBS_ID, JOBS_PANEL_SELECTOR, job_action_id, job_action_selector, job_cancel_id,
    job_cancel_selector, job_open_id, job_open_selector, job_row_selector,
};
use crate::jobs::{
    ActiveJob, BackgroundJobs, FinishedJob, JobCanceller, JobOpener, JobOutcome, JobStage,
};
use crate::molecules::popover_host;
use crate::theme::{self, ThemeStyle};

fn stage_icon(stage: JobStage) -> IconName {
    match stage {
        JobStage::Queued => IconName::Ellipsis,
        JobStage::Running => IconName::LoaderCircle,
        JobStage::Waiting => IconName::Clock,
    }
}

fn outcome_mark(outcome: JobOutcome) -> (IconName, u32, Caption) {
    let palette = theme::palette();
    match outcome {
        JobOutcome::Finished => {
            (IconName::CircleCheck, palette.success, copy::COMMON_FINISHED.as_str().into())
        }
        JobOutcome::Failed => (IconName::CircleX, palette.danger, copy::COMMON_FAILED.into()),
        JobOutcome::Cancelled => (IconName::X, palette.text_muted, copy::COMMON_CANCELLED.into()),
        JobOutcome::Unavailable(reason) => (IconName::Info, palette.text_muted, reason),
        JobOutcome::Warning(reason) => (IconName::TriangleAlert, palette.warning, reason),
    }
}

fn job_bar(job: &ActiveJob) -> Option<Div> {
    (job.stage != JobStage::Waiting).then(|| match job.percent() {
        Some(percent) => progress_bar(percent),
        None => progress_bar_indeterminate(),
    })
}

pub struct JobsTrigger {
    pub open: bool,
    pub focus: FocusHandle,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub panel: Option<AnyElement>,
}

pub fn jobs_trigger(
    jobs: &BackgroundJobs,
    props: JobsTrigger,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<Div> {
    if !jobs.visible() && !props.open {
        return None;
    }
    let content = match jobs.current() {
        Some(job) => layout::inline(layout::COMPACT)
            .child(icon(stage_icon(job.stage), theme::palette().text_muted))
            .child(div().truncate().child(job.label.clone()))
            .children(job_bar(job))
            .children((jobs.others() > 0).then(|| div().child(copy::more_jobs(jobs.others())))),
        None => layout::inline(layout::COMPACT)
            .child(icon(IconName::Check, theme::palette().success))
            .child(copy::JOBS_DONE_MARK),
    };
    let trigger = pressable(
        div().debug_selector(|| FOOTER_JOBS_ID.to_owned()).min_w_0().flex_shrink_1(),
        FOOTER_JOBS_ID,
        press(toggle),
    )
    .track_focus(&props.focus)
    .child(content);
    Some(
        popover_host(trigger, props.panel, props.bounds, theme::JOBS_PANEL_WIDTH_PX)
            .min_w_0()
            .flex_shrink_1(),
    )
}

fn row_label(label: &Label, subject: Option<&SharedString>) -> SharedString {
    match subject {
        Some(subject) => copy::job_on_subject(label, subject).into(),
        None => label.clone().into(),
    }
}

fn job_row(
    id: u64,
    mark: Svg,
    label: SharedString,
    bar: Option<Div>,
    status: Option<SharedString>,
    elapsed: Option<Duration>,
    actions: Vec<Stateful<Div>>,
) -> Div {
    let selector = job_row_selector(id);
    layout::inline(layout::NORMAL)
        .debug_selector(move || selector)
        .py_1()
        .child(mark)
        .child(layout::flexible().truncate().child(label))
        .children(bar)
        .children(status.map(|status| {
            div()
                .whitespace_nowrap()
                .flex_shrink_0()
                .text_color(rgb(theme::palette().text_muted))
                .child(status)
        }))
        .children(elapsed.map(|elapsed| {
            div()
                .flex_shrink_0()
                .font_family(theme::MONO_FONT_FAMILY)
                .text_color(rgb(theme::palette().text_muted))
                .child(copy::elapsed_label(elapsed))
        }))
        .children(actions)
}

fn cancel_control(
    job: &ActiveJob,
    jobs: &BackgroundJobs,
    on_cancel: &JobCanceller,
) -> Option<Stateful<Div>> {
    let id = job.id;
    let handler = Rc::clone(on_cancel);
    let selector = job_cancel_selector(id);
    jobs.cancellable(id).then(|| {
        text_action(
            job_cancel_id(id),
            copy::COMMON_CANCEL.as_str(),
            press(move |_, _, cx| handler(id, cx)),
        )
        .debug_selector(move || selector)
    })
}

fn action_controls(job: &ActiveJob, jobs: &BackgroundJobs) -> Vec<Stateful<Div>> {
    let id = job.id;
    jobs.actions_of(id)
        .iter()
        .enumerate()
        .map(|(index, action)| {
            let run = Rc::clone(&action.run);
            let selector = job_action_selector(id, index);
            text_action(job_action_id(id, index), action.label, press(move |_, _, cx| run(cx)))
                .debug_selector(move || selector)
        })
        .collect()
}

fn active_row(job: &ActiveJob, jobs: &BackgroundJobs, on_cancel: &JobCanceller) -> Div {
    let status = job
        .bytes
        .map(|(done, total)| copy::job_bytes_label(done, total))
        .or_else(|| job.percent().map(copy::percent_label))
        .or_else(|| (job.completed > 0).then(|| copy::count_label(job.completed)))
        .map(SharedString::from);
    job_row(
        job.id,
        icon(stage_icon(job.stage), theme::palette().text_muted),
        row_label(&job.label, job.subject.as_ref()),
        job_bar(job),
        status,
        (job.stage == JobStage::Running).then(|| job.elapsed(Instant::now())),
        cancel_control(job, jobs, on_cancel)
            .into_iter()
            .chain(action_controls(job, jobs))
            .collect(),
    )
}

fn open_control(job: &FinishedJob, on_open: &JobOpener) -> Option<Stateful<Div>> {
    let id = job.id;
    let selector = job_open_selector(id);
    job.openable.clone().map(|destination| {
        let handler = Rc::clone(on_open);
        text_action(
            job_open_id(id),
            copy::COMMON_OPEN_OEFFNEN.as_str(),
            press(move |_, _, cx| handler(destination.clone(), cx)),
        )
        .debug_selector(move || selector)
    })
}

fn finished_row(job: &FinishedJob, on_open: &JobOpener) -> Div {
    let (mark, color, text) = outcome_mark(job.outcome);
    job_row(
        job.id,
        icon(mark, color),
        row_label(&job.label, job.subject.as_ref()),
        None,
        Some(SharedString::from(text)),
        Some(job.elapsed),
        open_control(job, on_open).into_iter().collect(),
    )
}

fn section(title: &'static str) -> Div {
    div().type_secondary().text_color(rgb(theme::palette().text_muted)).pt_2().child(title)
}

pub fn jobs_panel(jobs: &BackgroundJobs, on_cancel: &JobCanceller, on_open: &JobOpener) -> Div {
    let idle = !jobs.visible();
    let running = jobs.running().collect::<Vec<_>>();
    let queued = jobs.queued().collect::<Vec<_>>();
    let waiting = jobs.waiting().collect::<Vec<_>>();
    gpui_base::v_flex()
        .debug_selector(|| JOBS_PANEL_SELECTOR.to_owned())
        .p_3()
        .child(
            div()
                .type_secondary()
                .text_color(rgb(theme::palette().text_muted))
                .child(copy::JOBS_HEADING),
        )
        .children(idle.then(|| div().child(copy::JOBS_IDLE)))
        .children((!running.is_empty()).then(|| section(copy::COMMON_RUNNING.as_str())))
        .children(running.into_iter().map(|job| active_row(job, jobs, on_cancel)))
        .children((!queued.is_empty()).then(|| section(copy::COMMON_QUEUED.as_str())))
        .children(queued.into_iter().map(|job| active_row(job, jobs, on_cancel)))
        .children((!waiting.is_empty()).then(|| section(copy::COMMON_WAITING_FOR_YOU.as_str())))
        .children(waiting.into_iter().map(|job| active_row(job, jobs, on_cancel)))
        .children((!jobs.finished().is_empty()).then(|| section(copy::JOBS_RECENT.as_str())))
        .children(jobs.finished().iter().rev().map(|job| finished_row(job, on_open)))
}
