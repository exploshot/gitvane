use std::collections::BTreeMap;

use chrono::{DateTime, Days, Local, NaiveDate};
use shared_errors::{AgentHistoryRejection, Error, Result};
use shared_types::repository_insights::{AgentTypeRunStats, RepositoryAgentRunStatsOutcome};
use shared_types::{AgentRun, RunStepState};

use super::agent_runs::{
    AgentRunsModel, run_kind_label, run_state_label, run_title, sum_reported, usage_totals,
};
use super::flow_runs::{MILLIS_PER_SECOND, elapsed_label};
use super::insights::{StatTile, StatTone, group_thousands};
use crate::copy;
use crate::theme;

const PERCENT_FULL: u64 = 100;
const MIDNIGHT_GAP_HOURS: u32 = 1;

pub const TILE_LABELS: [&str; 4] = [
    copy::AGENT_METRICS_RUNS,
    copy::AGENT_METRICS_SUCCESS,
    copy::AGENT_METRICS_TOKENS,
    copy::AGENT_METRICS_COST,
];

pub type KindRow = [String; 6];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Share {
    Unmeasured,
    Percent(u8),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShareRow {
    pub label: String,
    pub runs: u64,
    pub share: Share,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunInspection {
    pub title: String,
    pub facts: Vec<(&'static str, String)>,
    pub partial: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricsReady {
    pub selected: Option<RunInspection>,
    pub tiles: Vec<StatTile>,
    pub kinds: Vec<KindRow>,
    pub days: Vec<ShareRow>,
    pub isolation: Vec<ShareRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MetricsView {
    NoRepository,
    Loading,
    Unavailable,
    Ready(MetricsReady),
}

fn share(part: u64, whole: u64) -> Share {
    match part.saturating_mul(PERCENT_FULL).checked_div(whole) {
        None => Share::Unmeasured,
        Some(value) => Share::Percent(value.min(PERCENT_FULL) as u8),
    }
}

fn success_text(completed: u64, finished: u64) -> String {
    match share(completed, finished) {
        Share::Percent(percent) => copy::percent_label(percent),
        Share::Unmeasured => copy::AGENT_RUNS_NOT_REPORTED.to_owned(),
    }
}

fn duration_text(stats: &AgentTypeRunStats) -> String {
    match stats.total_duration_ms.checked_div(stats.measured_duration_count) {
        None => copy::AGENT_RUNS_NOT_REPORTED.to_owned(),
        Some(millis) => match i64::try_from(millis) {
            Ok(millis) => elapsed_label(millis / MILLIS_PER_SECOND),
            Err(_) => copy::AGENT_METRICS_OUT_OF_RANGE.to_owned(),
        },
    }
}

fn finished(stats: &AgentTypeRunStats) -> u64 {
    stats.completed_count + stats.failed_count + stats.cancelled_count
}

fn tokens_text(tokens: Option<u64>) -> String {
    copy::or_not_reported(tokens, group_thousands)
}

fn cost_text(micros: Option<u64>) -> String {
    copy::or_not_reported(micros, copy::agent_runs_cost_usd)
}

fn kind_row(stats: &AgentTypeRunStats) -> KindRow {
    [
        run_kind_label(stats.kind).to_owned(),
        stats.run_count.to_string(),
        success_text(stats.completed_count, finished(stats)),
        duration_text(stats),
        tokens_text(sum_reported([stats.input_tokens, stats.output_tokens].into_iter())),
        cost_text(stats.cost_micros_usd),
    ]
}

fn tile(label: &'static str, value: String) -> StatTile {
    StatTile { label, value, tone: StatTone::Neutral, spark: Vec::new() }
}

fn day_of(run: &AgentRun) -> Option<NaiveDate> {
    DateTime::from_timestamp_millis(run.created_at_ms)
        .map(|started| started.with_timezone(&Local).date_naive())
}

pub fn throughput_window_start_ms() -> Result<i64> {
    let invalid_window = || Error::AgentHistory { reason: AgentHistoryRejection::InvalidWindow };
    let first = Local::now()
        .date_naive()
        .checked_sub_days(Days::new(theme::AGENT_METRICS_THROUGHPUT_DAYS as u64 - 1))
        .ok_or_else(invalid_window)?;
    (0..=MIDNIGHT_GAP_HOURS)
        .filter_map(|hour| first.and_hms_opt(hour, 0, 0))
        .find_map(|start| start.and_local_timezone(Local).earliest())
        .map(|start| start.timestamp_millis())
        .ok_or_else(invalid_window)
}

fn days(runs: &[AgentRun], today: NaiveDate) -> Vec<ShareRow> {
    if runs.is_empty() {
        return Vec::new();
    }
    let mut counts: BTreeMap<NaiveDate, u64> =
        std::iter::successors(Some(today), NaiveDate::pred_opt)
            .take(theme::AGENT_METRICS_THROUGHPUT_DAYS)
            .map(|day| (day, 0))
            .collect();
    let mut undated = 0;
    for run in runs {
        match day_of(run) {
            None => undated += 1,
            Some(day) => {
                if let Some(count) = counts.get_mut(&day) {
                    *count += 1;
                }
            }
        }
    }
    let peak = counts.values().copied().fold(0, u64::max);
    let dated = counts.into_iter().map(|(day, runs)| ShareRow {
        label: day.format(copy::AGENT_METRICS_DAY_FORMAT).to_string(),
        runs,
        share: share(runs, peak),
    });
    let unknown = (undated > 0).then(|| ShareRow {
        label: copy::AGENT_METRICS_UNDATED.to_owned(),
        runs: undated,
        share: Share::Unmeasured,
    });
    dated.chain(unknown).collect()
}

fn isolation(runs: &[AgentRun]) -> Vec<ShareRow> {
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    for run in runs {
        let class = copy::or_not_reported(run.actual_isolation, |class| class.to_string());
        *counts.entry(class).or_insert(0) += 1;
    }
    let total = counts.values().sum();
    counts
        .into_iter()
        .map(|(label, runs)| ShareRow { label, runs, share: share(runs, total) })
        .collect()
}

fn inspection(model: &AgentRunsModel) -> Option<RunInspection> {
    let detail = model.selected_detail()?;
    let run = &detail.run;
    let succeeded = detail.steps.iter().filter(|step| step.state == RunStepState::Succeeded);
    let bytes: u64 = detail.artifacts.iter().map(|artifact| artifact.size_bytes).sum();
    let span = run.updated_at_ms.saturating_sub(run.created_at_ms).max(0);
    let facts = vec![
        (copy::AGENT_METRICS_LIFECYCLE, run_state_label(run.state).to_owned()),
        (copy::AGENT_RUNS_STEPS_TITLE, detail.steps.len().to_string()),
        (copy::AGENT_METRICS_STEPS_SUCCEEDED, succeeded.count().to_string()),
        (copy::AGENT_RUN_TAB_ARTIFACTS, detail.artifacts.len().to_string()),
        (copy::AGENT_METRICS_ARTIFACT_BYTES, group_thousands(bytes)),
        (copy::AGENT_METRICS_SPAN, elapsed_label(span / MILLIS_PER_SECOND)),
    ];
    Some(RunInspection { title: run_title(run), facts, partial: model.history_notices() })
}

pub fn metrics_view(model: &AgentRunsModel) -> MetricsView {
    if model.unavailable() {
        return MetricsView::NoRepository;
    }
    match model.stats() {
        None => MetricsView::Loading,
        Some(RepositoryAgentRunStatsOutcome::RepositoryUnavailable) => MetricsView::Unavailable,
        Some(RepositoryAgentRunStatsOutcome::Ready(stats)) => {
            let rows = &stats.by_agent_type;
            let runs: u64 = rows.iter().map(|row| row.run_count).sum();
            let completed: u64 = rows.iter().map(|row| row.completed_count).sum();
            let finished_runs: u64 = rows.iter().map(finished).sum();
            let (tokens, cost) = usage_totals(rows);
            let values = [
                runs.to_string(),
                success_text(completed, finished_runs),
                tokens_text(tokens),
                cost_text(cost),
            ];
            MetricsView::Ready(MetricsReady {
                selected: inspection(model),
                tiles: TILE_LABELS
                    .into_iter()
                    .zip(values)
                    .map(|(label, value)| tile(label, value))
                    .collect(),
                kinds: rows.iter().map(kind_row).collect(),
                days: days(model.runs(), Local::now().date_naive()),
                isolation: isolation(model.runs()),
            })
        }
    }
}
