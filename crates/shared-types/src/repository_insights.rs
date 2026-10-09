use serde::{Deserialize, Serialize};
use specta::Type;

pub const CI_INSIGHT_MAX_ATTEMPTS: usize = 512;
pub const CI_INSIGHT_TREND_LIMIT: usize = 30;
pub const CI_INSIGHT_SLOWEST_LIMIT: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CiCheckAttempt {
    pub id: String,
    pub name: String,
    pub head_oid: String,
    pub conclusion: Option<String>,
    pub started_at_seconds: Option<i64>,
    pub completed_at_seconds: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CiDurationPoint {
    pub head_oid: String,
    pub completed_at_seconds: i64,
    pub duration_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CiCheckTrend {
    pub name: String,
    pub observed_heads: u32,
    pub flaky_heads: u32,
    pub flake_rate_percent: Option<u32>,
    pub duration_trend: Vec<CiDurationPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CiSlowJob {
    pub name: String,
    pub head_oid: String,
    pub duration_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CiInsightsReport {
    pub repository_id: String,
    pub branch: String,
    pub observed_attempts: u32,
    pub checks: Vec<CiCheckTrend>,
    pub slowest_jobs: Vec<CiSlowJob>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CiInsightsUnavailableReason {
    RepositoryUnavailable,
    ProviderUnavailable,
    NoCheckHistory,
    HistoryIncomplete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind", content = "data")]
pub enum CiInsights {
    Ready(CiInsightsReport),
    Unavailable { reason: CiInsightsUnavailableReason },
}
