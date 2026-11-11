use std::rc::Rc;
use std::time::SystemTime;

use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Context, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, Stateful,
    WeakEntity, Window,
};
use shared_errors::Result;
use shared_types::repository_insights::RepositoryActivity;

use super::{RepositoryState, RepositoryView};
use crate::atoms::{edited_query, search_field};
use crate::copy;
use crate::element_ids::{INSIGHTS_FROM_ID, INSIGHTS_THROUGH_ID};
use crate::jobs::track;
use crate::model::{InsightsAction, InsightsModel, POLL_INTERVAL, epoch_day};
use crate::molecules::InsightsHandler;
use crate::organisms::{insights_panel, insights_toolbar};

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
            InsightsAction::Open => {
                self.insights.open();
                self.load_insights(true, cx);
            }
            InsightsAction::Close => self.insights.close(),
            InsightsAction::Refresh => self.load_insights(true, cx),
            InsightsAction::Preset(preset) => {
                self.insights.set_preset(preset);
                self.load_insights(true, cx);
            }
            InsightsAction::Group(grouping) => {
                self.insights.set_grouping(grouping);
                self.load_insights(true, cx);
            }
            InsightsAction::Pick(pick) => {
                self.insights.pick(pick);
                self.load_insights(true, cx);
            }
            InsightsAction::ClearPick => {
                self.insights.clear_pick();
                self.load_insights(true, cx);
            }
            InsightsAction::ShowMoreLargest => self.insights.show_more_largest(),
            InsightsAction::LoadMoreMatches => {
                self.insights.load_more_matches();
                self.load_insights(true, cx);
            }
        }
        cx.notify();
    }

    fn load_insights(&mut self, tracked: bool, cx: &mut Context<Self>) {
        let generation = self.insights.begin_load();
        let query = self.insights.query(epoch_day(SystemTime::now()));
        let reading = self.runtime.activity(self.path.clone(), query);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = if tracked {
                track(&jobs, &messages, copy::JOB_LOADING_INSIGHTS, reading, cx).await
            } else {
                reading.await
            };
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| view.apply_insights(generation, outcome, cx));
            }
        })
        .detach();
    }

    fn apply_insights(
        &mut self,
        generation: u64,
        outcome: Result<RepositoryActivity>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(activity) => {
                if self.insights.apply(generation, Some(activity)) && self.insights.needs_poll() {
                    self.schedule_insights_poll(generation, cx);
                }
            }
            Err(error) => {
                self.insights.apply(generation, None);
                self.report_operation_error(copy::INSIGHTS_FAILED, &error, cx);
            }
        }
        cx.notify();
    }

    fn schedule_insights_poll(&mut self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(POLL_INTERVAL).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if view.insights.is_current(generation) {
                        view.load_insights(false, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn insights_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let enabled = matches!(self.state, RepositoryState::Ready(_));
        insights_toolbar(self.insights.is_open(), enabled, &self.insights_handler(cx))
    }

    pub(super) fn insights_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.insights.is_open() || !matches!(self.state, RepositoryState::Ready(_)) {
            return None;
        }
        let handler = self.insights_handler(cx);
        let fields = (
            self.insights_field(&FROM_FIELD, &self.insights_from_focus, window, cx),
            self.insights_field(&THROUGH_FIELD, &self.insights_through_focus, window, cx),
        );
        let body = self.insights.body(epoch_day(SystemTime::now()));
        Some(insights_panel(
            self.insights.preset(),
            self.insights.grouping(),
            &body,
            fields,
            &handler,
        ))
    }

    fn insights_field(
        &self,
        spec: &'static FieldSpec,
        focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let FieldSpec { id, placeholder, read, write } = *spec;
        let target = focus.clone();
        search_field(id, read(&self.insights), placeholder, focus.is_focused(window))
            .track_focus(focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _: &MouseDownEvent, window, cx| window.focus(&target, cx)),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if let Some(draft) = edited_query(read(&this.insights), &event.keystroke) {
                    write(&mut this.insights, draft);
                    if this.insights.preset().is_none() {
                        this.load_insights(true, cx);
                    }
                    cx.notify();
                }
            }))
    }

    fn insights_handler(&self, cx: &mut Context<Self>) -> InsightsHandler {
        let entity = cx.entity();
        Rc::new(move |action: InsightsAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.insights_action(action, cx))
        })
    }
}
