use std::cmp::Reverse;
use std::collections::BTreeSet;

use shared_types::{
    CiCheckTrend, CiDurationPoint, CiInsights, CiInsightsReport, CiInsightsUnavailableReason,
    CiSlowJob,
};

use crate::copy;
use crate::jobs::JobOutcome;

const SPARK_RUNS: usize = 8;
const AXIS_STEPS: u64 = 3;
const SHORT_OID_CHARS: usize = 7;

#[derive(Debug, Clone, PartialEq)]
pub struct CiRuns {
    pub bars: Vec<f32>,
    pub latest: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CiCheckRow {
    pub name: String,
    pub flaky: Option<String>,
    pub runs: Option<CiRuns>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CiSlowRow {
    pub label: String,
    pub short_oid: String,
    pub current: f32,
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
pub struct CiInsightsReady {
    pub report: CiInsightsReport,
    pub card: CiCard,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CiInsightsBody {
    Loading,
    Unavailable,
    Ready(CiInsightsReady),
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

fn short_oid(oid: &str) -> String {
    oid.chars().take(SHORT_OID_CHARS).collect()
}

fn fraction(seconds: u64, peak: u64) -> f32 {
    seconds as f32 / peak as f32
}

fn recent_points(check: &CiCheckTrend) -> &[CiDurationPoint] {
    let start = check.duration_trend.len().saturating_sub(SPARK_RUNS);
    &check.duration_trend[start..]
}

fn check_row(check: &CiCheckTrend, peak: u64) -> CiCheckRow {
    let recent = recent_points(check);
    CiCheckRow {
        name: check.name.clone(),
        flaky: check
            .flake_rate_percent
            .filter(|percent| *percent > 0)
            .map(|percent| format!("{}{}", ci_percent(percent), copy::CI_FLAKY_SUFFIX)),
        runs: recent.last().map(|last| CiRuns {
            bars: recent.iter().map(|point| fraction(point.duration_seconds, peak)).collect(),
            latest: ci_seconds(last.duration_seconds),
        }),
    }
}

fn newest_heads(checks: &[CiCheckTrend]) -> Option<(&str, Option<&str>)> {
    let mut points: Vec<&CiDurationPoint> =
        checks.iter().flat_map(|check| check.duration_trend.iter()).collect();
    points.sort_by_key(|point| Reverse(point.completed_at_seconds));
    let current = points.first()?.head_oid.as_str();
    let previous =
        points.iter().find(|point| point.head_oid != current).map(|point| point.head_oid.as_str());
    Some((current, previous))
}

struct SlowPair<'a> {
    name: &'a str,
    current: Option<u64>,
    previous: Option<u64>,
}

fn longest(jobs: &[CiSlowJob], name: &str, head: Option<&str>) -> Option<u64> {
    let head = head?;
    jobs.iter()
        .filter(|job| job.name == name && job.head_oid == head)
        .map(|job| job.duration_seconds)
        .max()
}

fn slow_pairs<'a>(
    jobs: &'a [CiSlowJob],
    current: &str,
    previous: Option<&str>,
) -> Vec<SlowPair<'a>> {
    let names: BTreeSet<&str> = jobs
        .iter()
        .filter(|job| job.head_oid == current || Some(job.head_oid.as_str()) == previous)
        .map(|job| job.name.as_str())
        .collect();
    let mut pairs: Vec<SlowPair<'a>> = names
        .into_iter()
        .map(|name| SlowPair {
            name,
            current: longest(jobs, name, Some(current)),
            previous: longest(jobs, name, previous),
        })
        .collect();
    pairs.sort_by_key(|pair| Reverse(pair.current.max(pair.previous)));
    pairs
}

fn slow_section(
    jobs: &[CiSlowJob],
    current: &str,
    previous: Option<&str>,
) -> (Vec<CiSlowRow>, Vec<String>) {
    let pairs = slow_pairs(jobs, current, previous);
    let peak =
        pairs.iter().flat_map(|pair| [pair.current, pair.previous]).flatten().fold(1, u64::max);
    let rows = pairs
        .iter()
        .filter_map(|pair| {
            let (seconds, head) =
                pair.current.map(|seconds| (seconds, current)).or(pair.previous.zip(previous))?;
            Some(CiSlowRow {
                label: pair.name.to_owned(),
                short_oid: short_oid(head),
                current: pair.current.map_or(0.0, |seconds| fraction(seconds, peak)),
                previous: pair.previous.map(|seconds| fraction(seconds, peak)),
                duration: ci_seconds(seconds),
            })
        })
        .collect();
    let axis = (0..=AXIS_STEPS).map(|step| ci_seconds(peak * step / AXIS_STEPS)).collect();
    (rows, axis)
}

impl CiCard {
    fn build(report: &CiInsightsReport) -> Self {
        let peak = report
            .checks
            .iter()
            .flat_map(recent_points)
            .map(|point| point.duration_seconds)
            .fold(1, u64::max);
        let heads = newest_heads(&report.checks);
        let (slow, axis) = heads.map_or((Vec::new(), Vec::new()), |(current, previous)| {
            slow_section(&report.slowest_jobs, current, previous)
        });
        Self {
            head: heads
                .map(|(current, _)| format!("{}{}", copy::CI_HEAD_PREFIX, short_oid(current))),
            runs: format!("{}{}{}", report.observed_attempts, copy::CI_RUNS_ON, report.branch),
            checks: report.checks.iter().map(|check| check_row(check, peak)).collect(),
            slow,
            axis,
        }
    }
}

impl CiInsightsBody {
    pub fn from_insights(insights: CiInsights) -> Self {
        match insights {
            CiInsights::Ready(report) => {
                Self::Ready(CiInsightsReady { card: CiCard::build(&report), report })
            }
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
