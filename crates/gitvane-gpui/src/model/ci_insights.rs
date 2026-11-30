use shared_types::{
    CiCheckTrend, CiInsights, CiInsightsReport, CiInsightsUnavailableReason, CiSlowJob,
};

use crate::copy;
use crate::jobs::JobOutcome;
use crate::model::times::fetched_label;

const MILLIS_PER_SECOND: i64 = 1_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiTrendPoint {
    pub completed_at: String,
    pub duration: String,
    pub seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiCheckRow {
    pub name: String,
    pub flake_rate: String,
    pub observed_heads: String,
    pub trend: Vec<CiTrendPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiSlowRow {
    pub name: String,
    pub duration: String,
    pub seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiReadyView {
    pub sample: String,
    pub checks: Vec<CiCheckRow>,
    pub slowest: Vec<CiSlowRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiInsightsBody {
    Loading,
    Unavailable,
    Ready(CiReadyView),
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

pub fn ci_attempts(count: u32, branch: &str) -> String {
    format!("{count}{}{}{branch}", copy::CI_ATTEMPTS_SUFFIX, copy::CI_FIELD_SEPARATOR)
}

fn check_row(check: &CiCheckTrend) -> CiCheckRow {
    CiCheckRow {
        name: check.name.clone(),
        flake_rate: match check.flake_rate_percent {
            Some(percent) => ci_percent(percent),
            None => copy::CI_FLAKE_RATE_UNKNOWN.to_owned(),
        },
        observed_heads: check.observed_heads.to_string(),
        trend: check
            .duration_trend
            .iter()
            .map(|point| CiTrendPoint {
                completed_at: fetched_label(
                    point.completed_at_seconds.checked_mul(MILLIS_PER_SECOND),
                ),
                duration: ci_seconds(point.duration_seconds),
                seconds: point.duration_seconds,
            })
            .collect(),
    }
}

fn slow_row(job: &CiSlowJob) -> CiSlowRow {
    CiSlowRow {
        name: job.name.clone(),
        duration: ci_seconds(job.duration_seconds),
        seconds: job.duration_seconds,
    }
}

fn ready_view(report: &CiInsightsReport) -> CiReadyView {
    CiReadyView {
        sample: ci_attempts(report.observed_attempts, &report.branch),
        checks: report.checks.iter().map(check_row).collect(),
        slowest: report.slowest_jobs.iter().map(slow_row).collect(),
    }
}

impl CiInsightsBody {
    pub fn from_insights(insights: &CiInsights) -> Self {
        match insights {
            CiInsights::Ready(report) => Self::Ready(ready_view(report)),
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
