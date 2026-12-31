use crate::symbols;
use std::cmp::Reverse;

use chrono::DateTime;
use shared_errors::{Error, Result};
use shared_types::{
    CiCheckTrend, CiDurationPoint, CiInsights, CiInsightsReport, CiInsightsUnavailableReason,
};

use crate::atoms::BadgeTone;
use crate::copy;
use crate::jobs::JobOutcome;
use crate::model::pull_requests::ci_tone;
use crate::model::short_oid;
use crate::model::times::local_label;

const AXIS_STEPS: u64 = 3;
const SECONDS_PER_MINUTE: u64 = 60;

#[derive(Debug, Clone, PartialEq)]
pub struct CiRunPoint {
    pub completed: String,
    pub duration: String,
    pub tone: BadgeTone,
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
    format!("{percent}{}", symbols::CI_PERCENT_SUFFIX)
}

pub fn ci_seconds(seconds: u64) -> String {
    format!("{seconds}{}", copy::CI_SECONDS_SUFFIX)
}

fn fraction(seconds: u64, peak: u64) -> f32 {
    seconds as f32 / peak as f32
}

fn run_point(point: &CiDurationPoint) -> Result<CiRunPoint> {
    let completed = DateTime::from_timestamp(point.completed_at_seconds, 0)
        .map(local_label)
        .ok_or_else(|| Error::Validation { reason: copy::CI_RUN_TIME_INVALID.to_owned() })?;
    Ok(CiRunPoint {
        completed,
        duration: ci_seconds(point.duration_seconds),
        tone: point.conclusion.as_deref().map_or(BadgeTone::Neutral, ci_tone),
    })
}

fn check_row(check: &CiCheckTrend) -> Result<CiCheckRow> {
    Ok(CiCheckRow {
        name: check.name.clone(),
        flaky: check
            .flake_rate_percent
            .filter(|percent| *percent > 0)
            .map(|percent| format!("{}{}", ci_percent(percent), copy::CI_FLAKY_SUFFIX)),
        runs: check.duration_trend.iter().map(run_point).collect::<Result<_>>()?,
    })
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

fn head_seconds(check: &CiCheckTrend, head: &str) -> Option<u64> {
    check
        .head_durations
        .iter()
        .find(|duration| duration.head_oid == head)
        .map(|duration| duration.duration_seconds)
}

fn slow_pairs<'a>(
    check: &'a CiCheckTrend,
    current: &'a str,
    previous: Option<&'a str>,
) -> Vec<SlowPair<'a>> {
    let previous_seconds = previous.and_then(|head| head_seconds(check, head));
    let pairs: Vec<SlowPair> = check
        .duration_trend
        .iter()
        .filter(|point| point.head_oid == current)
        .map(|point| SlowPair {
            name: &check.name,
            shown_seconds: point.duration_seconds,
            shown_head: current,
            shown_attempt: point.attempt,
            current: Some(point.duration_seconds),
            previous: previous_seconds,
        })
        .collect();
    match (pairs.is_empty(), previous.zip(previous_seconds)) {
        (true, Some((head, seconds))) => vec![SlowPair {
            name: &check.name,
            shown_seconds: seconds,
            shown_head: head,
            shown_attempt: None,
            current: None,
            previous: Some(seconds),
        }],
        _ => pairs,
    }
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
        checks.iter().flat_map(|check| slow_pairs(check, current, previous)).collect();
    pairs.sort_by_key(|pair| {
        (Reverse(pair.current.max(pair.previous)), pair.name, pair.shown_attempt)
    });
    let longest =
        pairs.iter().flat_map(|pair| [pair.current, pair.previous]).flatten().fold(1, u64::max);
    let peak = longest.div_ceil(AXIS_STEPS) * AXIS_STEPS;
    let rows = pairs
        .iter()
        .map(|pair| CiSlowRow {
            label: pair.name.to_owned(),
            short_oid: short_oid(pair.shown_head),
            attempt: pair.shown_attempt.map(copy::attempt_label),
            current: pair.current.map(|seconds| fraction(seconds, peak)),
            previous: pair.previous.map(|seconds| fraction(seconds, peak)),
            duration: ci_seconds(pair.shown_seconds),
        })
        .collect();
    let axis = (0..=AXIS_STEPS).map(|step| axis_tick(peak * step / AXIS_STEPS)).collect();
    (rows, axis)
}

impl CiCard {
    fn build(report: &CiInsightsReport) -> Result<Self> {
        let heads = newest_heads(&report.checks);
        let (slow, axis) = heads.map_or((Vec::new(), Vec::new()), |(current, previous)| {
            slow_section(&report.checks, current, previous)
        });
        Ok(Self {
            head: heads
                .map(|(current, _)| format!("{}{}", copy::CI_HEAD_PREFIX, short_oid(current))),
            runs: format!("{}{}{}", report.observed_attempts, copy::CI_RUNS_ON, report.branch),
            checks: report.checks.iter().map(check_row).collect::<Result<_>>()?,
            slow,
            axis,
        })
    }
}

impl CiInsightsBody {
    pub fn from_insights(insights: &CiInsights) -> Result<Self> {
        match insights {
            CiInsights::Ready(report) => CiCard::build(report).map(Self::Ready),
            CiInsights::Unavailable { .. } => Ok(Self::Unavailable),
        }
    }
}

pub fn ci_job_outcome(insights: &CiInsights) -> JobOutcome {
    match insights {
        CiInsights::Ready(_) => JobOutcome::Finished,
        CiInsights::Unavailable { reason } => {
            JobOutcome::Unavailable(ci_unavailable_line(*reason).into())
        }
    }
}
