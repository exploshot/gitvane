use shared_types::repository_insights::{
    CiCheckTrend, CiInsights, CiInsightsReport, CiInsightsUnavailableReason, CiSlowJob,
};

use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiTarget {
    pub connection_id: String,
    pub remote_id: String,
    pub full_path: String,
    pub number: u64,
}

impl CiTarget {
    pub fn label(&self) -> String {
        format!("{} #{}", self.full_path, self.number)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiAction {
    Refresh,
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CiTrendBar {
    pub fraction: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CiCheckRow {
    pub name: String,
    pub flake_rate: String,
    pub observed_heads: String,
    pub trend: Vec<CiTrendBar>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiSlowRow {
    pub name: String,
    pub duration: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CiReadyView {
    pub attempts: String,
    pub checks: Vec<CiCheckRow>,
    pub slowest: Vec<CiSlowRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CiBody {
    Waiting,
    Notice(&'static str),
    Ready(CiReadyView),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CiPanelView {
    pub subtitle: String,
    pub loading: bool,
    pub body: CiBody,
}

#[derive(Debug, Default)]
pub struct CiInsightsModel {
    target: Option<CiTarget>,
    loaded: Option<CiInsights>,
    generation: u64,
    loading: bool,
}

fn reason_notice(reason: CiInsightsUnavailableReason) -> &'static str {
    match reason {
        CiInsightsUnavailableReason::RepositoryUnavailable => copy::CI_REPOSITORY_UNAVAILABLE,
        CiInsightsUnavailableReason::RemoteSession => copy::CI_REMOTE_SESSION,
        CiInsightsUnavailableReason::ProviderUnavailable => copy::CI_PROVIDER_UNAVAILABLE,
        CiInsightsUnavailableReason::NoCheckHistory => copy::CI_NO_CHECK_HISTORY,
        CiInsightsUnavailableReason::HistoryIncomplete => copy::CI_HISTORY_INCOMPLETE,
    }
}

fn check_row(check: &CiCheckTrend) -> CiCheckRow {
    let longest =
        check.duration_trend.iter().fold(1, |longest, point| longest.max(point.duration_seconds));
    CiCheckRow {
        name: check.name.clone(),
        flake_rate: match check.flake_rate_percent {
            Some(percent) => copy::ci_percent(percent),
            None => copy::CI_NOT_ENOUGH_DATA.to_owned(),
        },
        observed_heads: check.observed_heads.to_string(),
        trend: check
            .duration_trend
            .iter()
            .map(|point| CiTrendBar { fraction: point.duration_seconds as f32 / longest as f32 })
            .collect(),
    }
}

fn slow_row(job: &CiSlowJob) -> CiSlowRow {
    CiSlowRow { name: job.name.clone(), duration: copy::ci_seconds(job.duration_seconds) }
}

fn ready_view(report: &CiInsightsReport) -> CiReadyView {
    CiReadyView {
        attempts: copy::ci_attempts(report.observed_attempts),
        checks: report.checks.iter().map(check_row).collect(),
        slowest: report.slowest_jobs.iter().map(slow_row).collect(),
    }
}

impl CiInsightsModel {
    pub fn open(&mut self, target: CiTarget) -> u64 {
        self.target = Some(target);
        self.loaded = None;
        self.begin_load()
    }

    pub fn refresh(&mut self) -> Option<(u64, CiTarget)> {
        let target = self.target.clone()?;
        Some((self.begin_load(), target))
    }

    fn begin_load(&mut self) -> u64 {
        self.generation += 1;
        self.loading = true;
        self.generation
    }

    pub fn close(&mut self) {
        self.generation += 1;
        self.target = None;
        self.loaded = None;
        self.loading = false;
    }

    pub fn is_open(&self) -> bool {
        self.target.is_some()
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn target(&self) -> Option<&CiTarget> {
        self.target.as_ref()
    }

    pub fn apply(&mut self, generation: u64, insights: CiInsights) -> bool {
        if generation != self.generation {
            return false;
        }
        self.loaded = Some(insights);
        self.loading = false;
        true
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        self.close();
        true
    }

    pub fn view(&self) -> Option<CiPanelView> {
        let target = self.target.as_ref()?;
        let body = match &self.loaded {
            None => CiBody::Waiting,
            Some(CiInsights::Unavailable { reason }) => CiBody::Notice(reason_notice(*reason)),
            Some(CiInsights::Ready(report)) => CiBody::Ready(ready_view(report)),
        };
        Some(CiPanelView { subtitle: target.label(), loading: self.loading, body })
    }
}
