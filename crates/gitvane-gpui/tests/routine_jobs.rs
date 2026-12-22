use std::thread::sleep;

use gitvane_gpui::jobs::{BackgroundJobs, JobOutcome};
use gitvane_gpui::theme;
use gpui::{AppContext, TestAppContext};

const LABEL: &str = "Loading working tree";

#[gpui::test]
fn a_routine_job_shows_only_once_it_outlasts_the_threshold(cx: &mut TestAppContext) {
    let jobs = cx.new(|_| BackgroundJobs::new());
    let quick = jobs.update(cx, |jobs, cx| jobs.start_routine(LABEL, cx));
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.running().count()), 0);
    let finished = jobs.update(cx, |jobs, cx| jobs.finish(quick, JobOutcome::Finished, cx));
    assert!(finished.is_ok());
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.finished().len()), 0);
    assert!(!jobs.read_with(cx, |jobs, _| jobs.visible()));

    let slow = jobs.update(cx, |jobs, cx| jobs.start_routine(LABEL, cx));
    sleep(theme::JOB_ROUTINE_VISIBLE_AFTER);
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.running().count()), 1);
    let finished = jobs.update(cx, |jobs, cx| jobs.finish(slow, JobOutcome::Finished, cx));
    assert!(finished.is_ok());
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.finished().len()), 1);
}

#[gpui::test]
fn a_failed_routine_job_stays_listed_even_when_quick(cx: &mut TestAppContext) {
    let jobs = cx.new(|_| BackgroundJobs::new());
    let quick = jobs.update(cx, |jobs, cx| jobs.start_routine(LABEL, cx));
    let finished = jobs.update(cx, |jobs, cx| jobs.finish(quick, JobOutcome::Failed, cx));
    assert!(finished.is_ok());
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.finished().len()), 1);
}
