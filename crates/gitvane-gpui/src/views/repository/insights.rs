use std::time::SystemTime;

use gpui::{Context, Div, Window, px};
use shared_errors::Result;
use shared_types::repository_insights::RepositoryActivity;

use super::operations::push_note;
use super::{DiffSlot, RepositoryView};
use crate::copy;
use crate::element_ids::{INSIGHTS_FROM_ID, INSIGHTS_THROUGH_ID};
use crate::model::{InsightsAction, RepositorySubview, epoch_day};
use crate::molecules::InsightsHandler;
use crate::organisms::{InsightsDashboard, insights_panel};
use crate::theme;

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
        let filter = self.graph.seed_filter();
        let (updates, mut partial) = tokio::sync::mpsc::unbounded_channel();
        let (subscription, mut reading) =
            self.runtime.activity(self.path.clone(), query, filter, updates);
        let reading = cx.spawn(async move |view, cx| {
            loop {
                tokio::select! {
                    biased;
                    Some(activity) = partial.recv() => {
                        view.update(cx, |view, cx| {
                            view.apply_insights(generation, Ok(activity), cx);
                        }).map_err(|_| shared_errors::Error::HistoryIndexCancelled)?;
                    }
                    outcome = &mut reading => return outcome,
                }
            }
        });
        self.insights_subscription = Some(subscription);
        self.spawn_tracked(copy::JOB_LOADING_INSIGHTS, reading, cx, move |view, outcome, cx| {
            view.apply_insights(generation, outcome, cx)
        });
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
                }
            }
            Err(error) => {
                if self.insights.fail(generation) {
                    self.report_operation_error(copy::INSIGHTS_FAILED, &error, cx);
                }
            }
        }
        cx.notify();
    }

    fn report_insights_unavailable(&mut self, cx: &mut Context<Self>) {
        if let Some(line) = self.insights.changed_unavailable_line() {
            push_note(&self.messages, line, None, cx);
        }
    }

    pub(super) fn insights_panel(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let handler = self.insights_handler(cx);
        let fields = (self.search_field(INSIGHTS_FROM_ID), self.search_field(INSIGHTS_THROUGH_ID));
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

    pub(super) fn insights_draft_edited(&mut self, cx: &mut Context<Self>) {
        if self.insights.preset().is_none() {
            self.load_insights(cx);
        }
        cx.notify();
    }

    fn insights_handler(&self, cx: &mut Context<Self>) -> InsightsHandler {
        Self::bind(&cx.entity(), Self::insights_action)
    }
}
