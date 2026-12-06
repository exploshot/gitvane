use std::cmp::Reverse;

use chrono::DateTime;
use shared_types::{
    CiCheckTrend, CiDurationPoint, CiInsights, CiInsightsReport, CiInsightsUnavailableReason,
};

use crate::copy;
use crate::jobs::JobOutcome;
use crate::model::short_oid;
use crate::model::times::local_label;

const AXIS_STEPS: u64 = 3;
const SECONDS_PER_MINUTE: u64 = 60;

#[derive(Debug, Clone, PartialEq)]
pub struct CiRunPoint {
    pub completed: Option<String>,
    pub duration: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CiCheckRow {
    pub name: String,
    pub flaky: Option<String>,
    pub runs: Vec<CiRunPoint>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CiSlowRow {
    pub label: String,
    pub short_oid: String,
    pub attempt: Option<String>,
    pub current: Option<f32>,
    pub previous: Option<f32>,
    pub duration: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CiCard {
    pub head: Option<String>,
    pub runs: String,
    pub checks: Vec<CiCheckRow>,
    pub slow: Vec<CiSlowRow>,
    pub axis: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CiInsightsBody {
    Loading,
    Unavailable,
    Ready(CiCard),
}

pub fn ci_unavailable_line(reason: CiInsightsUnavailableReason) -> &'static str {
    match reason {
        CiInsightsUnavailableReason::RepositoryUnavailable => copy::CI_UNAVAILABLE_REPOSITORY,
        CiInsightsUnavailableReason::RemoteSession => copy::CI_UNAVAILABLE_REMOTE_SESSION,
        CiInsightsUnavailableReason::ProviderUnavailable => copy::CI_UNAVAILABLE_PROVIDER,
        CiInsightsUnavailableReason::NoCheckHistory => copy::CI_UNAVAILABLE_NO_HISTORY,
        CiInsightsUnavailableReason::HistoryIncomplete => copy::CI_UNAVAILABLE_INCOMPLETE,
    }
}

pub fn ci_percent(percent: u32) -> String {
    format!("{percent}{}", copy::CI_PERCENT_SUFFIX)
}

pub fn ci_seconds(seconds: u64) -> String {
    format!("{seconds}{}", copy::CI_SECONDS_SUFFIX)
}

fn fraction(seconds: u64, peak: u64) -> f32 {
    seconds as f32 / peak as f32
}

fn run_point(point: &CiDurationPoint) -> CiRunPoint {
    CiRunPoint {
        completed: DateTime::from_timestamp(point.completed_at_seconds, 0).map(local_label),
        duration: ci_seconds(point.duration_seconds),
    }
}

fn check_row(check: &CiCheckTrend) -> CiCheckRow {
    CiCheckRow {
        name: check.name.clone(),
        flaky: check
            .flake_rate_percent
            .filter(|percent| *percent > 0)
            .map(|percent| format!("{}{}", ci_percent(percent), copy::CI_FLAKY_SUFFIX)),
        runs: check.duration_trend.iter().map(run_point).collect(),
    }
}

fn newest_heads(checks: &[CiCheckTrend]) -> Option<(&str, Option<&str>)> {
    let points = || checks.iter().flat_map(|check| check.duration_trend.iter());
    let current = points().max_by_key(|point| point.completed_at_seconds)?.head_oid.as_str();
    let previous = points()
        .filter(|point| point.head_oid != current)
        .max_by_key(|point| point.completed_at_seconds)
        .map(|point| point.head_oid.as_str());
    Some((current, previous))
}

struct SlowPair<'a> {
    name: &'a str,
    shown_seconds: u64,
    shown_head: &'a str,
    shown_attempt: Option<u32>,
    current: Option<u64>,
    previous: Option<u64>,
}

fn longest_on<'a>(check: &'a CiCheckTrend, head: &'a str) -> Option<&'a CiDurationPoint> {
    check
        .duration_trend
        .iter()
        .filter(|point| point.head_oid == head)
        .max_by_key(|point| point.duration_seconds)
}

fn slow_pair<'a>(
    check: &'a CiCheckTrend,
    current: &'a str,
    previous: Option<&'a str>,
) -> Option<SlowPair<'a>> {
    let current_run = longest_on(check, current);
    let previous_run = previous.and_then(|head| longest_on(check, head));
    let shown = current_run.or(previous_run)?;
    Some(SlowPair {
        name: &check.name,
        shown_seconds: shown.duration_seconds,
        shown_head: &shown.head_oid,
        shown_attempt: shown.attempt,
        current: current_run.map(|run| run.duration_seconds),
        previous: previous_run.map(|run| run.duration_seconds),
    })
}

fn axis_tick(seconds: u64) -> String {
    if seconds >= SECONDS_PER_MINUTE {
        format!("{}{}", seconds / SECONDS_PER_MINUTE, copy::CI_MINUTES_SUFFIX)
    } else {
        ci_seconds(seconds)
    }
}

fn slow_section(
    checks: &[CiCheckTrend],
    current: &str,
    previous: Option<&str>,
) -> (Vec<CiSlowRow>, Vec<String>) {
    let mut pairs: Vec<SlowPair> =
        checks.iter().filter_map(|check| slow_pair(check, current, previous)).collect();
    pairs.sort_by_key(|pair| (Reverse(pair.current.max(pair.previous)), pair.name));
    let longest =
        pairs.iter().flat_map(|pair| [pair.current, pair.previous]).flatten().fold(1, u64::max);
    let peak = longest.div_ceil(AXIS_STEPS) * AXIS_STEPS;
    let rows = pairs
        .iter()
        .map(|pair| CiSlowRow {
            label: pair.name.to_owned(),
            short_oid: short_oid(pair.shown_head),
            attempt: pair
                .shown_attempt
                .map(|attempt| format!("{}{attempt}", copy::CI_ATTEMPT_PREFIX)),
            current: pair.current.map(|seconds| fraction(seconds, peak)),
            previous: pair.previous.map(|seconds| fraction(seconds, peak)),
            duration: ci_seconds(pair.shown_seconds),
        })
        .collect();
    let axis = (0..=AXIS_STEPS).map(|step| axis_tick(peak * step / AXIS_STEPS)).collect();
    (rows, axis)
}

impl CiCard {
    fn build(report: &CiInsightsReport) -> Self {
        let heads = newest_heads(&report.checks);
        let (slow, axis) = heads.map_or((Vec::new(), Vec::new()), |(current, previous)| {
            slow_section(&report.checks, current, previous)
        });
        Self {
            head: heads
                .map(|(current, _)| format!("{}{}", copy::CI_HEAD_PREFIX, short_oid(current))),
            runs: format!("{}{}{}", report.observed_attempts, copy::CI_RUNS_ON, report.branch),
            checks: report.checks.iter().map(check_row).collect(),
            slow,
            axis,
        }
    }
}

impl CiInsightsBody {
    pub fn from_insights(insights: CiInsights) -> Self {
        match insights {
            CiInsights::Ready(report) => Self::Ready(CiCard::build(&report)),
            CiInsights::Unavailable { .. } => Self::Unavailable,
        }
    }
}

pub fn ci_job_outcome(insights: &CiInsights) -> JobOutcome {
    match insights {
        CiInsights::Ready(_) => JobOutcome::Finished,
        CiInsights::Unavailable { reason } => JobOutcome::Unavailable(ci_unavailable_line(*reason)),
    }
}
