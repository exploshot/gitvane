use gpui::{AsyncApp, Context, Entity, FocusHandle, ScrollHandle, WeakEntity, Window, point, px};
use gpui_component::input::InputState;
use shared_errors::{Error, Result};
use shared_types::ci_runs::CiStep;
use shared_types::provider::ProviderJobLog;
use texts::Caption;

use crate::atoms::SearchInput;
use crate::copy;
use crate::jobs::{BackgroundJobs, JobTracking, spawn_tracked_with};
use crate::messages::{MessageCentre, push_failure};
use crate::model::{CheckDetail, CheckLog};
use crate::organisms::ReviewAction;
use crate::runtime::RuntimeFuture;
use crate::theme;
use crate::views::{apply_log_reveal, copy_log_to_clipboard, open_external, toggle_log_wrap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum CheckJump {
    #[default]
    AtTop,
    FirstError,
}

pub(super) struct CheckLogPane<S> {
    pub detail: CheckDetail<S>,
    pub scroll: ScrollHandle,
    pub focus: FocusHandle,
    jump: CheckJump,
    generation: u64,
    ticks: u32,
    failing: bool,
    steps_failing: bool,
    seen: bool,
    find: Option<SearchInput>,
    find_focus_pending: bool,
    focus_pending: bool,
}

impl<S> CheckLogPane<S> {
    pub fn new(focus: FocusHandle) -> Self {
        Self {
            detail: CheckDetail::default(),
            scroll: ScrollHandle::new(),
            focus,
            jump: CheckJump::AtTop,
            generation: 0,
            ticks: 0,
            failing: false,
            steps_failing: false,
            seen: false,
            find: None,
            find_focus_pending: false,
            focus_pending: false,
        }
    }

    pub fn find_state(&self) -> Option<&Entity<InputState>> {
        self.find.as_ref().map(SearchInput::state)
    }

    pub fn close(&mut self) {
        self.generation += 1;
        self.detail = CheckDetail::default();
        self.jump = CheckJump::AtTop;
    }

    pub fn drop_log(&mut self) {
        if let Some((_, log)) = &mut self.detail.0 {
            self.generation += 1;
            *log = None;
        }
    }

    fn with_log(&mut self, change: impl FnOnce(&mut CheckLog)) {
        if let Some(log) = self.detail.log_mut() {
            change(log);
        }
    }
}

pub(super) trait CheckLogHost: Sized + 'static {
    type Subject: 'static;

    fn log_pane(&mut self) -> &mut CheckLogPane<Self::Subject>;

    fn log_tracking(&self) -> (Entity<BackgroundJobs>, Entity<MessageCentre>);

    fn request_check_log(
        &mut self,
        job_id: String,
        searched: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<RuntimeFuture<ProviderJobLog>>;

    fn request_check_steps(
        &mut self,
        _job_id: String,
        _cx: &mut Context<Self>,
    ) -> Option<RuntimeFuture<Vec<CiStep>>> {
        None
    }

    fn load_check_steps(&mut self, cx: &mut Context<Self>) {
        let wanted = self.log_pane().detail.log().filter(|log| log.steps_unsettled());
        let Some(job_id) = wanted.map(|log| log.job_id().to_owned()) else {
            return;
        };
        let Some(loading) = self.request_check_steps(job_id.clone(), cx) else {
            return;
        };
        let (jobs, messages) = self.log_tracking();
        let apply = move |view: &mut Self, outcome: Result<Vec<CiStep>>, cx: &mut Context<Self>| {
            let pane = view.log_pane();
            let Some(log) = pane.detail.log_mut().filter(|log| log.job_id() == job_id) else {
                return;
            };
            match outcome {
                Ok(steps) if !steps.is_empty() => log.set_steps(steps),
                Ok(_) => {}
                Err(error) if !std::mem::replace(&mut pane.steps_failing, true) => {
                    view.report_check_log(copy::CI_STEPS_FAILED, &error, cx)
                }
                Err(_) => {}
            }
            cx.notify();
        };
        spawn_tracked_with(jobs, messages, None, JobTracking::finished(), loading, cx, apply);
    }

    fn report_check_log(&self, summary: impl Into<Caption>, error: &Error, cx: &mut Context<Self>) {
        let summary: Caption = summary.into();
        let (_, messages) = self.log_tracking();
        push_failure(&messages, summary, error, cx);
    }

    fn show_check_log(
        &mut self,
        subject: Self::Subject,
        log: Option<CheckLog>,
        jump: CheckJump,
        cx: &mut Context<Self>,
    ) {
        let loads = log.is_some();
        let pane = self.log_pane();
        pane.generation += 1;
        pane.detail = CheckDetail(Some((subject, log)));
        pane.jump = jump;
        pane.ticks = 0;
        pane.failing = false;
        pane.steps_failing = false;
        pane.scroll.set_offset(point(px(0.0), px(0.0)));
        pane.focus_pending = true;
        if loads {
            self.reload_check_log(None, Some(copy::JOB_LOADING_CHECK_LOG.as_str()), cx);
        }
    }

    fn settle_check_log(&mut self, running: bool, cx: &mut Context<Self>) {
        let pane = self.log_pane();
        let Some(log) = pane.detail.log_mut() else {
            return;
        };
        let changed = log.running != running;
        log.running = running;
        if changed {
            let searched = log.searched().map(str::to_owned);
            self.reload_check_log(searched, None, cx);
        }
    }

    fn reload_check_log(
        &mut self,
        searched: Option<String>,
        label: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        let pane = self.log_pane();
        pane.generation += 1;
        let generation = pane.generation;
        let Some(job_id) = pane.detail.log().map(|log| log.job_id().to_owned()) else {
            return;
        };
        let Some(fetching) = self.request_check_log(job_id, searched.clone(), cx) else {
            let pane = self.log_pane();
            pane.jump = CheckJump::AtTop;
            pane.with_log(CheckLog::fail);
            return;
        };
        let Some(log) = self.log_pane().detail.log_mut() else {
            return;
        };
        log.reload();
        let running = log.running;
        let loading = async move {
            match fetching.await {
                Err(Error::ProviderJobLogUnavailable) if running => Ok(None),
                other => other.map(Some),
            }
        };
        let (jobs, messages) = self.log_tracking();
        let apply = move |view: &mut Self,
                          outcome: Result<Option<ProviderJobLog>>,
                          cx: &mut Context<Self>| {
            view.apply_check_log(generation, searched, outcome, cx)
        };
        spawn_tracked_with(jobs, messages, label, JobTracking::finished(), loading, cx, apply);
        self.load_check_steps(cx);
        cx.notify();
    }

    fn apply_check_log(
        &mut self,
        generation: u64,
        searched: Option<String>,
        outcome: Result<Option<ProviderJobLog>>,
        cx: &mut Context<Self>,
    ) {
        let pane = self.log_pane();
        if pane.generation != generation {
            return;
        }
        let mut failure = None;
        if let Some(log) = pane.detail.log_mut() {
            match outcome {
                Ok(Some(job_log)) => {
                    log.apply(searched, job_log);
                    if pane.jump == CheckJump::FirstError {
                        log.jump_to_first_error();
                        pane.jump = CheckJump::AtTop;
                    }
                    pane.failing = false;
                }
                Ok(None) => log.pend(),
                Err(error) => {
                    pane.jump = CheckJump::AtTop;
                    log.fail();
                    failure = (!pane.failing).then_some(error);
                    pane.failing = true;
                }
            }
        }
        let live = pane.detail.log().is_some_and(|log| log.running);
        if let Some(error) = failure {
            self.report_check_log(copy::REVIEW_CHECK_LOG_FAILED, &error, cx);
        }
        if live {
            self.schedule_check_log_tick(generation, cx);
        }
    }

    fn schedule_check_log_tick(&mut self, generation: u64, cx: &mut Context<Self>) {
        let pane = self.log_pane();
        let doublings = pane.ticks.min(theme::CHECK_LOG_BACKOFF_MAX_DOUBLINGS);
        let delay = theme::CHECK_LOG_REFRESH_INTERVAL * 2u32.pow(doublings);
        pane.ticks = pane.ticks.saturating_add(1);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                let pane = view.log_pane();
                let log = pane.detail.log().filter(|log| log.running);
                if pane.generation == generation
                    && let Some(searched) = log.map(|log| log.searched().map(str::to_owned))
                {
                    if std::mem::take(&mut pane.seen) {
                        view.reload_check_log(searched, None, cx);
                    } else {
                        cx.notify();
                        view.schedule_check_log_tick(generation, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn submit_check_log_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let pane = self.log_pane();
        if !pane.detail.log().is_some_and(CheckLog::query_pending) {
            pane.with_log(|log| log.step(forward));
            return;
        }
        if let Some(reason) = pane.detail.log().and_then(CheckLog::find_refusal) {
            let error = Error::Validation { reason: reason.to_owned() };
            return self.report_check_log(copy::REVIEW_CHECK_LOG_FAILED, &error, cx);
        }
        let query = pane.detail.log().and_then(CheckLog::search_query);
        pane.failing = false;
        self.reload_check_log(query, Some(copy::JOB_LOADING_CHECK_LOG.as_str()), cx);
    }

    fn prepare_check_log(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let pane = self.log_pane();
        pane.seen = true;
        let find = pane.find.get_or_insert_with(|| {
            SearchInput::with_enter(
                copy::REVIEW_CHECK_LOG_FIND_PLACEHOLDER,
                window,
                cx,
                |view: &mut Self, query, _, cx| {
                    view.log_pane().with_log(|log| log.find.set_query(query));
                    cx.notify();
                },
                |view: &mut Self, forward, cx| {
                    view.submit_check_log_find(forward, cx);
                    cx.notify();
                },
            )
        });
        find.relabel(window, cx);
        if let Some(log) = pane.detail.log() {
            find.sync(log.find.query(), window, cx);
        }
        if std::mem::take(&mut pane.focus_pending) {
            window.focus(&pane.focus, cx);
        }
        if std::mem::take(&mut pane.find_focus_pending) {
            find.focus(window, cx);
        }
        let state = find.state().clone();
        let scroll = pane.scroll.clone();
        if let Some(log) = pane.detail.log_mut() {
            apply_log_reveal(log, &scroll, window);
        }
        state
    }

    fn check_log_action(
        &mut self,
        action: ReviewAction,
        cx: &mut Context<Self>,
    ) -> Option<ReviewAction> {
        let (_, messages) = self.log_tracking();
        let pane = self.log_pane();
        match action {
            ReviewAction::CloseCheckLog => pane.close(),
            ReviewAction::CopyCheckLog => {
                if let Err(error) = copy_log_to_clipboard(pane.detail.log(), cx) {
                    self.report_check_log(copy::REVIEW_CHECK_LOG_COPY_FAILED, &error, cx);
                }
            }
            ReviewAction::OpenCheckUrl(url) => {
                open_external(Ok(url), copy::REVIEW_CHECK_OPEN_FAILED.as_str(), &messages, None, cx)
            }
            ReviewAction::OpenCheckLogFind => {
                pane.find_focus_pending = pane.detail.log().is_some();
            }
            ReviewAction::CloseCheckLogFind => {
                pane.with_log(CheckLog::clear_find);
                pane.focus_pending = true;
            }
            ReviewAction::NextCheckLogError => pane.with_log(|log| log.step_error(true)),
            ReviewAction::PreviousCheckLogError => pane.with_log(|log| log.step_error(false)),
            ReviewAction::ToggleCheckLogWrap => {
                let scroll = pane.scroll.clone();
                pane.with_log(|log| toggle_log_wrap(log, &scroll));
            }
            ReviewAction::ToggleCheckLogTimestamps => pane.with_log(CheckLog::toggle_timestamps),
            ReviewAction::CollapseCheckLogGroups(collapsed) => {
                pane.with_log(|log| log.set_all_collapsed(collapsed))
            }
            ReviewAction::ToggleCheckLogGroup(group) => {
                pane.with_log(|log| log.toggle_group(group))
            }
            ReviewAction::ToggleCheckLogStep(step) => pane.with_log(|log| log.toggle_step(step)),
            ReviewAction::SelectCheckLogEntry(entry) => {
                pane.with_log(|log| log.select_entry(entry))
            }
            other => return Some(other),
        }
        None
    }
}
