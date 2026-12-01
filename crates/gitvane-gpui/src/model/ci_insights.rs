use shared_types::{CiCheckTrend, CiInsights, CiInsightsReport, CiInsightsUnavailableReason};

use crate::copy;
use crate::jobs::JobOutcome;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiInsightsBody {
    Loading,
    Unavailable,
    Ready(CiInsightsReport),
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

pub fn ci_attempts(report: &CiInsightsReport) -> String {
    let CiInsightsReport { observed_attempts: count, branch, .. } = report;
    format!("{count}{}{}{branch}", copy::CI_ATTEMPTS_SUFFIX, copy::CI_FIELD_SEPARATOR)
}

pub fn ci_flake_rate(check: &CiCheckTrend) -> String {
    check.flake_rate_percent.map_or(copy::CI_FLAKE_RATE_UNKNOWN.to_owned(), ci_percent)
}

pub fn ci_latest(check: &CiCheckTrend) -> String {
    let latest = check.duration_trend.last();
    latest.map_or(copy::CI_NO_DURATION_CELL.to_owned(), |point| ci_seconds(point.duration_seconds))
}

impl CiInsightsBody {
    pub fn from_insights(insights: CiInsights) -> Self {
        match insights {
            CiInsights::Ready(report) => Self::Ready(report),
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
