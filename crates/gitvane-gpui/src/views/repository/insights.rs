use std::rc::Rc;
use std::time::SystemTime;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, Stateful,
    WeakEntity, Window, px,
};
use shared_errors::Result;
use shared_types::repository_insights::RepositoryActivity;

use super::{DiffSlot, RepositoryView, finish_orphaned_history_job};
use crate::atoms::{edited_query, search_field};
use crate::copy;
use crate::element_ids::{INSIGHTS_FROM_ID, INSIGHTS_THROUGH_ID};
use crate::jobs::JobOutcome;
use crate::model::{InsightsAction, InsightsModel, POLL_INTERVAL, RepositorySubview, epoch_day};
use crate::molecules::InsightsHandler;
use crate::organisms::{InsightsDashboard, insights_panel};
use crate::theme;

struct FieldSpec {
    id: &'static str,
    placeholder: &'static str,
    read: fn(&InsightsModel) -> &str,
    write: fn(&mut InsightsModel, String),
}

static FROM_FIELD: FieldSpec = FieldSpec {
    id: INSIGHTS_FROM_ID,
    placeholder: copy::INSIGHTS_FROM_PLACEHOLDER,
    read: InsightsModel::from_draft,
    write: InsightsModel::set_from_draft,
};

static THROUGH_FIELD: FieldSpec = FieldSpec {
    id: INSIGHTS_THROUGH_ID,
    placeholder: copy::INSIGHTS_THROUGH_PLACEHOLDER,
    read: InsightsModel::through_draft,
    write: InsightsModel::set_through_draft,
};

impl RepositoryView {
    pub(super) fn insights_action(&mut self, action: InsightsAction, cx: &mut Context<Self>) {
        match action {
            InsightsAction::Refresh => self.load_insights(cx),
            InsightsAction::Preset(preset) => {
                self.insights.set_preset(preset);
                self.load_insights(cx);
            }
            InsightsAction::Group(grouping) => {
                self.insights.set_grouping(grouping);
                self.load_insights(cx);
            }
            InsightsAction::Pick(pick) => {
                self.insights.pick(pick);
                self.load_insights(cx);
            }
            InsightsAction::ClearPick => {
                self.insights.clear_pick();
                self.load_insights(cx);
            }
            InsightsAction::ShowMoreLargest => self.insights.show_more_largest(),
            InsightsAction::OpenCommit(oid) => {
                self.show_subview(RepositorySubview::History, cx);
                self.reveal_commit(&oid, cx);
            }
            InsightsAction::LoadMoreMatches => {
                self.insights.load_more_matches();
                self.load_insights(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn load_insights(&mut self, cx: &mut Context<Self>) {
        let today = epoch_day(SystemTime::now());
        let generation = self.insights.begin_load(today);
        let query = self.insights.query(today);
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let filter = self.graph.seed_filter();
        let reading = runtime.activity(path, query, filter);
        self.start_insights_job(cx);
        let job = self.insights.job_cell();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = reading.await;
            match this.upgrade() {
                Some(view) => {
                    view.update(cx, |view, cx| view.apply_insights(generation, outcome, cx));
                }
                None => finish_orphaned_history_job(&job, &jobs, &messages, cx),
            }
        })
        .detach();
    }

    fn start_insights_job(&mut self, cx: &mut Context<Self>) {
        if self.insights.job().is_none() {
            let id = self.jobs.update(cx, |jobs, cx| jobs.start(copy::JOB_LOADING_INSIGHTS, cx));
            self.insights.set_job(id);
        }
    }

    fn settle_insights_job(&mut self, outcome: JobOutcome, cx: &mut Context<Self>) {
        let Some(id) = self.insights.take_job() else {
            return;
        };
        if let Err(error) = self.jobs.update(cx, |jobs, cx| jobs.finish(id, outcome, cx)) {
            self.messages.update(cx, |messages, cx| {
                messages.push(copy::JOB_UNTRACKED, Some(error.to_string()), cx)
            });
        }
    }

    fn release_closed_insights_job(&mut self, cx: &mut Context<Self>) {
        if !self.insights.is_open() {
            self.settle_insights_job(JobOutcome::Cancelled, cx);
        }
    }

    fn apply_insights(
        &mut self,
        generation: u64,
        outcome: Result<RepositoryActivity>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(activity) => {
                if self.insights.apply(generation, activity) {
                    self.report_insights_unavailable(cx);
                    if self.insights.needs_poll() {
                        self.schedule_insights_poll(generation, cx);
                    } else {
                        self.settle_insights_job(JobOutcome::Finished, cx);
                    }
                } else {
                    self.release_closed_insights_job(cx);
                }
            }
            Err(error) => {
                if self.insights.fail(generation) {
                    self.settle_insights_job(JobOutcome::Failed, cx);
                } else {
                    self.release_closed_insights_job(cx);
                }
                self.report_operation_error(copy::INSIGHTS_FAILED, &error, cx);
            }
        }
        cx.notify();
    }

    fn report_insights_unavailable(&mut self, cx: &mut Context<Self>) {
        if let Some(line) = self.insights.changed_unavailable_line() {
            self.messages.update(cx, |messages, cx| messages.push(line, None, cx));
        }
    }

    fn schedule_insights_poll(&mut self, generation: u64, cx: &mut Context<Self>) {
        let job = self.insights.job_cell();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(POLL_INTERVAL).await;
            match this.upgrade() {
                Some(view) => {
                    view.update(cx, |view, cx| {
                        if view.insights.is_current(generation) {
                            view.load_insights(cx);
                        } else {
                            view.release_closed_insights_job(cx);
                        }
                    });
                }
                None => finish_orphaned_history_job(&job, &jobs, &messages, cx),
            }
        })
        .detach();
    }

    pub(super) fn insights_panel(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let handler = self.insights_handler(cx);
        let fields = (
            self.insights_field(&FROM_FIELD, &self.insights_from_focus, window, cx),
            self.insights_field(&THROUGH_FIELD, &self.insights_through_focus, window, cx),
        );
        let body = self.insights.body(epoch_day(SystemTime::now()));
        let dependency_model = self.dependencies_in(DiffSlot::History);
        let dependencies = dependency_model.changed_rows();
        let dependencies_loading = dependency_model.is_loading();
        let width = window.viewport_size().width;
        let props = InsightsDashboard {
            preset: self.insights.preset(),
            grouping: self.insights.grouping(),
            body: &body,
            fields,
            stacked: width < px(theme::INSIGHTS_STACK_BELOW_PX),
            paired: width < px(theme::INSIGHTS_PAIR_TILES_BELOW_PX),
            range: self.insights.range_label(),
            updated: self.insights.updated_label(),
            ci: self.repository_pull_requests.ci(),
            dependencies: &dependencies,
            dependencies_loading,
        };
        insights_panel(props, &handler)
    }

    fn insights_field(
        &self,
        spec: &'static FieldSpec,
        focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let FieldSpec { id, placeholder, read, write } = *spec;
        let text = read(&self.insights);
        draft_field(id, text, placeholder, focus, window, cx, move |this, event, cx| {
            if let Some(draft) = edited_query(read(&this.insights), &event.keystroke, cx) {
                write(&mut this.insights, draft);
                if this.insights.preset().is_none() {
                    this.load_insights(cx);
                }
                cx.notify();
            }
        })
    }

    fn insights_handler(&self, cx: &mut Context<Self>) -> InsightsHandler {
        let entity = cx.entity();
        Rc::new(move |action: InsightsAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.insights_action(action, cx))
        })
    }
}

pub(super) fn draft_field(
    id: &'static str,
    text: &str,
    placeholder: &'static str,
    focus: &FocusHandle,
    window: &Window,
    cx: &mut Context<RepositoryView>,
    on_key: impl Fn(&mut RepositoryView, &KeyDownEvent, &mut Context<RepositoryView>) + 'static,
) -> Stateful<Div> {
    let target = focus.clone();
    search_field(id, text, placeholder, focus.is_focused(window))
        .debug_selector(move || id.to_owned())
        .track_focus(focus)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _: &MouseDownEvent, window, cx| window.focus(&target, cx)),
        )
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| on_key(this, event, cx)))
}
