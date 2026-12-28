use std::rc::Rc;

use gitvane_gpui::element_ids::{
    REVIEW_CHECK_LOG_LIST_ID, REVIEW_CHECK_LOG_OUTLINE_ID, review_check_log_entry_id,
    review_check_log_step_id,
};
use gitvane_gpui::model::{
    CheckLog, LogSubject, ParsedCheckLog, ReviewCheckState, assign_log_steps,
};
use gitvane_gpui::organisms::{
    CheckLogModal, RerunUi, ReviewAction, ReviewHandler, check_log_modal,
};
use gitvane_gpui::theme;
use gitvane_gpui::views::apply_log_reveal;
use gpui::prelude::*;
use gpui::{App, Context, Entity, FocusHandle, ScrollHandle, TestAppContext, Window, div};
use gpui_component::input::InputState;
use shared_types::ci_runs::{CiRunState, CiStep};
use shared_types::provider::{ProviderJobLog, ProviderJobLogLine};

use crate::click_support::click;
use crate::support;

const LONG_STEP_LINES: usize = 200;

fn step(name: &str, state: CiRunState, started_at: i64, finished_at: i64) -> CiStep {
    CiStep {
        name: name.to_owned(),
        state,
        started_at: Some(started_at),
        finished_at: Some(finished_at),
    }
}

fn steps() -> Vec<CiStep> {
    vec![
        step("Set up job", CiRunState::Success, 100, 101),
        step("Test", CiRunState::Failure, 101, 103),
        step("Upload", CiRunState::Success, 103, 104),
    ]
}

fn lines(source: &[(u32, &str)]) -> Vec<ProviderJobLogLine> {
    source
        .iter()
        .zip(1..)
        .map(|((second, text), number)| ProviderJobLogLine {
            number,
            text: format!("1970-01-01T00:{:02}:{:02}Z {text}", second / 60, second % 60),
        })
        .collect()
}

#[test]
fn lines_sharing_a_second_follow_the_step_openers_in_order() {
    let parsed = ParsedCheckLog::parse(&lines(&[
        (99, "before the job"),
        (100, "setting up"),
        (101, "still setting up"),
        (101, "##[group]Run cargo test"),
        (101, "cargo test"),
        (101, "##[endgroup]"),
        (103, "failed"),
        (103, "##[group]Run actions/upload"),
        (103, "##[endgroup]"),
        (104, "uploaded"),
        (109, "after the job"),
    ]));
    let assigned = assign_log_steps(parsed.lines(), &steps());
    assert_eq!(
        assigned,
        [None, Some(0), Some(0), Some(1), Some(1), Some(1), Some(2), Some(2), None]
    );
}

struct LogHost {
    log: CheckLog,
    subject: LogSubject,
    focus: FocusHandle,
    find: Entity<InputState>,
    scroll: ScrollHandle,
}

impl Render for LogHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        apply_log_reveal(&mut self.log, &self.scroll, window);
        let host = cx.entity();
        let on_action: ReviewHandler = Rc::new(move |action, cx: &mut App| {
            host.update(cx, |host, cx| {
                match action {
                    ReviewAction::SelectCheckLogEntry(entry) => host.log.select_entry(entry),
                    ReviewAction::ToggleCheckLogStep(step) => host.log.toggle_step(step),
                    _ => {}
                }
                cx.notify();
            })
        });
        let modal = check_log_modal(
            &CheckLogModal {
                subject: &self.subject,
                log: Some(&self.log),
                rerun: RerunUi { in_flight: false, confirming: None },
                focus: &self.focus,
                find: &self.find,
                scroll: &self.scroll,
            },
            &on_action,
        );
        div().size_full().child(modal)
    }
}

fn job_log() -> ProviderJobLog {
    let mut source = vec![(100, "setting up"), (101, "##[group]Run cargo test")];
    source.push((101, "##[endgroup]"));
    source.extend(std::iter::repeat_n((102, "compiling"), LONG_STEP_LINES));
    source.push((102, "##[error]boom"));
    source.push((103, "##[group]Run actions/upload"));
    ProviderJobLog {
        check_id: "1".to_owned(),
        lines: lines(&source),
        truncated: false,
        byte_length: 0,
        ansi_stripped: false,
        search_hits: Vec::new(),
        search_hits_truncated: false,
    }
}

#[test]
fn the_step_list_folds_passed_steps_and_a_click_jumps_to_one() {
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(|window, cx| {
        let mut log = CheckLog::new("1".to_owned(), false);
        log.apply(None, job_log());
        log.set_steps(steps());
        LogHost {
            log,
            subject: LogSubject {
                job_id: None,
                name: "unit".into(),
                state: ReviewCheckState::Failed,
                workflow: None,
                url: None,
                attempt: None,
                duration: None,
                excerpt: None,
                rerunnable: false,
            },
            focus: cx.focus_handle(),
            find: cx.new(|cx| InputState::new(window, cx)),
            scroll: ScrollHandle::new(),
        }
    });
    support::redraw(window);
    support::redraw(window);

    let folded = |host: &LogHost| [0, 1, 2].map(|step| host.log.step_collapsed(step));
    assert_eq!(host.read_with(window, |host, _| folded(host)), [true, false, true]);
    let outline = support::bounds(window, REVIEW_CHECK_LOG_OUTLINE_ID.to_owned());
    let list = support::bounds(window, REVIEW_CHECK_LOG_LIST_ID.to_owned());
    assert!(outline.zip(list).is_some_and(|(outline, list)| {
        outline.right() <= list.left()
            && f32::from(outline.size.width) <= theme::CHECK_LOG_OUTLINE_WIDTH_PX
    }));
    let last = review_check_log_step_id(2).to_string();
    assert_eq!(support::bounds(window, last.clone()), None);

    click(window, review_check_log_entry_id(2).to_string());
    support::redraw(window);
    support::redraw(window);

    assert_eq!(host.read_with(window, |host, _| folded(host)), [true, false, false]);
    assert!(support::bounds(window, last).is_some());
}
