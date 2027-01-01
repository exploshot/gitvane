use crate::messages::push_note;
use crate::views::bind;
use std::ops::RangeInclusive;
use std::time::SystemTime;

use gitvane_core::dependency_local::DependencyDiffSummary;

use gpui::{Context, Div, Window, px};
use shared_errors::Result;
use shared_types::repository_insights::RepositoryActivity;

use super::{LoadKind, RepositoryView};
use crate::copy;
use crate::element_ids::{INSIGHTS_FROM_ID, INSIGHTS_THROUGH_ID};
use crate::model::{InsightsAction, RepositorySubview, epoch_day, failure_report, summary_rows};
use crate::molecules::InsightsHandler;
use crate::organisms::{InsightsDashboard, insights_panel};
use crate::theme;

impl RepositoryView {
    pub(super) fn insights_action(&mut self, action: InsightsAction, cx: &mut Context<Self>) {
        match action {
            InsightsAction::Refresh => {
                self.insights.forget_dependencies();
                self.load_insights(cx);
                self.load_branch_ci(cx);
            }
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
        let (updates, partial) = tokio::sync::mpsc::unbounded_channel();
        let (subscription, reading) =
            self.runtime.activity(self.path.clone(), query, filter, updates);
        let reading = cx.spawn(async move |view, cx| {
            crate::runtime::index_ready::forward_updates(reading, partial, |activity| {
                view.update(cx, |view, cx| {
                    view.apply_insights(generation, Ok(activity), cx);
                })
                .map_err(|_| shared_errors::Error::HistoryIndexCancelled)
            })
            .await
        });
        self.insights_subscription = Some(subscription);
        self.spawn_loading(copy::JOB_LOADING_INSIGHTS, reading, cx, move |view, outcome, cx| {
            view.apply_insights(generation, outcome, cx)
        });
        self.load_period_dependencies(today, cx);
    }

    fn load_period_dependencies(&mut self, today: i64, cx: &mut Context<Self>) {
        if self.kind().history_only() {
            return;
        }
        let running = self.flights.contains_key(&LoadKind::PeriodDependencies);
        let Some(period) = self.insights.begin_dependencies(today, running) else {
            return;
        };
        let reading = self.runtime.period_dependency_summary(self.path.clone(), period.clone());
        self.spawn_single_flight(
            LoadKind::PeriodDependencies,
            copy::JOB_LOADING_DEPENDENCIES,
            reading,
            cx,
            move |view, outcome, cx| view.apply_period_dependencies(&period, outcome, cx),
        );
    }

    fn apply_period_dependencies(
        &mut self,
        period: &RangeInclusive<i64>,
        outcome: Result<Option<DependencyDiffSummary>>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(summary) => {
                let rows = summary.iter().flat_map(summary_rows).collect();
                if self.insights.settle_dependencies(period, Some(rows)) {
                    let reasons = summary.as_ref().and_then(failure_report);
                    self.report_dependency_failure(reasons, cx);
                }
            }
            Err(error) => {
                if self.insights.settle_dependencies(period, None) {
                    self.report_operation_error(copy::DEPENDENCY_FAILED, &error, cx);
                }
            }
        }
        cx.notify();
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
        let handler: InsightsHandler = bind(&cx.entity(), Self::insights_action);
        let fields = (self.search_field(INSIGHTS_FROM_ID), self.search_field(INSIGHTS_THROUGH_ID));
        let body = self.insights.body(epoch_day(SystemTime::now()));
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
            ci: self.repository_pull_requests.ci().or(self.ci.branch_insights.as_ref()),
            dependencies: self.insights.dependencies(),
        };
        insights_panel(props, &handler)
    }

    pub(super) fn insights_draft_edited(&mut self, cx: &mut Context<Self>) {
        if self.insights.preset().is_none() {
            self.load_insights(cx);
        }
        cx.notify();
    }
}
