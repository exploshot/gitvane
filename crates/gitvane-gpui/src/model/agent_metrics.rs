use std::collections::BTreeMap;

use chrono::{DateTime, Local, NaiveDate};
use shared_types::AgentRun;
use shared_types::repository_insights::{AgentTypeRunStats, RepositoryAgentRunStatsOutcome};

use super::agent_runs::{AgentRunsModel, run_kind_label, sum_reported};
use super::insights::{StatTile, StatTone, group_thousands};
use crate::copy;
use crate::theme;

const MILLIS_PER_SECOND: u64 = 1_000;

#[derive(Debug, Clone, PartialEq)]
pub struct KindRow {
    pub kind: &'static str,
    pub runs: String,
    pub success: String,
    pub duration: String,
    pub tokens: String,
    pub cost: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DayRow {
    pub label: String,
    pub runs: u64,
    pub percent: Option<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricsReady {
    pub tiles: Vec<StatTile>,
    pub kinds: Vec<KindRow>,
    pub days: Vec<DayRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MetricsView {
    Loading,
    Unavailable,
    Ready(MetricsReady),
}

fn percent(part: u64, whole: u64) -> Option<u64> {
    (part * theme::AGENT_METRICS_PERCENT_FULL).checked_div(whole)
}

fn success_text(completed: u64, finished: u64) -> String {
    percent(completed, finished)
        .map_or_else(|| copy::AGENT_RUNS_NOT_REPORTED.to_owned(), copy::agent_metrics_percent)
}

fn finished(stats: &AgentTypeRunStats) -> u64 {
    stats.completed_count + stats.failed_count + stats.cancelled_count
}

fn tokens_of(stats: &AgentTypeRunStats) -> Option<u64> {
    sum_reported([stats.input_tokens, stats.output_tokens].into_iter())
}

fn tokens_text(tokens: Option<u64>) -> String {
    tokens.map_or_else(|| copy::AGENT_RUNS_NOT_REPORTED.to_owned(), group_thousands)
}

fn cost_text(micros: Option<u64>) -> String {
    micros.map_or_else(|| copy::AGENT_RUNS_NOT_REPORTED.to_owned(), copy::agent_runs_cost_usd)
}

fn kind_row(stats: &AgentTypeRunStats) -> KindRow {
    let seconds = stats.total_duration_ms.checked_div(stats.measured_duration_count);
    KindRow {
        kind: run_kind_label(stats.kind),
        runs: stats.run_count.to_string(),
        success: success_text(stats.completed_count, finished(stats)),
        duration: seconds.map_or_else(
            || copy::AGENT_RUNS_NOT_REPORTED.to_owned(),
            |millis| copy::agent_metrics_seconds(millis / MILLIS_PER_SECOND),
        ),
        tokens: tokens_text(tokens_of(stats)),
        cost: cost_text(stats.cost_micros_usd),
    }
}

fn tile(label: &'static str, value: String) -> StatTile {
    StatTile { label, value, tone: StatTone::Neutral, spark: Vec::new() }
}

fn day_of(run: &AgentRun) -> Option<NaiveDate> {
    DateTime::from_timestamp_millis(run.created_at_ms)
        .map(|started| started.with_timezone(&Local).date_naive())
}

fn days(runs: &[AgentRun]) -> Vec<DayRow> {
    let mut counts: BTreeMap<NaiveDate, u64> = BTreeMap::new();
    for day in runs.iter().filter_map(day_of) {
        *counts.entry(day).or_default() += 1;
    }
    let recent: Vec<(NaiveDate, u64)> = counts
        .into_iter()
        .rev()
        .take(theme::AGENT_METRICS_THROUGHPUT_DAYS)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let peak = recent.iter().map(|(_, runs)| *runs).fold(0, u64::max);
    recent
        .into_iter()
        .map(|(day, runs)| DayRow {
            label: day.format(copy::AGENT_METRICS_DAY_FORMAT).to_string(),
            runs,
            percent: percent(runs, peak).and_then(|value| u8::try_from(value).ok()),
        })
        .collect()
}

pub fn metrics_view(model: &AgentRunsModel) -> MetricsView {
    match model.stats() {
        None => MetricsView::Loading,
        Some(RepositoryAgentRunStatsOutcome::RepositoryUnavailable) => MetricsView::Unavailable,
        Some(RepositoryAgentRunStatsOutcome::Ready(stats)) => {
            let rows = &stats.by_agent_type;
            let runs: u64 = rows.iter().map(|row| row.run_count).sum();
            let completed: u64 = rows.iter().map(|row| row.completed_count).sum();
            let finished_runs: u64 = rows.iter().map(finished).sum();
            let tokens = sum_reported(rows.iter().map(tokens_of));
            let cost = sum_reported(rows.iter().map(|row| row.cost_micros_usd));
            MetricsView::Ready(MetricsReady {
                tiles: vec![
                    tile(copy::AGENT_METRICS_RUNS, runs.to_string()),
                    tile(copy::AGENT_METRICS_SUCCESS, success_text(completed, finished_runs)),
                    tile(copy::AGENT_METRICS_TOKENS, tokens_text(tokens)),
                    tile(copy::AGENT_METRICS_COST, cost_text(cost)),
                ],
                kinds: rows.iter().map(kind_row).collect(),
                days: days(model.runs()),
            })
        }
    }
}
