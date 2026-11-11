use git_engine::{LocalPullRequest, LocalPullRequestState};
use gitvane_core::repository_pull_requests::{
    LinkedPullRequests, NotLinkedReason, RepositoryPullRequests,
};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrSyncStatus, PrSyncSummary};
use shared_types::{
    CiCheckTrend, CiInsights, CiInsightsReport, CiInsightsUnavailableReason, StaleRemoteUrl,
};

use super::pull_requests::{PillView, PullRequestRowView, decision_pill, updated_ago};
use super::repository::LoadGate;
use crate::atoms::BadgeTone;
use crate::copy;
use crate::element_ids::REPO_PR_ROW_PREFIX;

pub fn not_linked_line(reason: NotLinkedReason) -> &'static str {
    match reason {
        NotLinkedReason::Unavailable => copy::REPO_PR_NOT_LINKED_UNAVAILABLE,
        NotLinkedReason::Superseded => copy::REPO_PR_NOT_LINKED_SUPERSEDED,
        NotLinkedReason::RemoteSession => copy::REPO_PR_NOT_LINKED_REMOTE_SESSION,
        NotLinkedReason::UnrecognizedRemotes => copy::REPO_PR_NOT_LINKED_UNRECOGNIZED,
        NotLinkedReason::UnconnectedHost => copy::REPO_PR_NOT_LINKED_HOST,
        NotLinkedReason::UnconnectedAccount => copy::REPO_PR_NOT_LINKED_ACCOUNT,
        NotLinkedReason::UnverifiedCandidate => copy::REPO_PR_NOT_LINKED_UNVERIFIED,
    }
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

fn stale_remote_line(stale: &StaleRemoteUrl) -> String {
    format!(
        "{}{}{}{}{}",
        copy::REPO_PR_STALE_REMOTE_PREFIX,
        stale.remote_full_path,
        copy::REPO_PR_STALE_REMOTE_TO,
        stale.current_full_path,
        copy::REPO_PR_STALE_REMOTE_SUFFIX
    )
}

fn linked_row(
    pull_request: &NormalizedPullRequest,
    repository: &ProviderRepository,
    now_seconds: i64,
) -> Result<PullRequestRowView> {
    let number = u64::try_from(pull_request.number)
        .ok()
        .filter(|number| *number > 0)
        .ok_or_else(|| Error::Validation { reason: copy::REPO_PR_NUMBER_INVALID.to_owned() })?;
    let draft = (pull_request.display.draft == Some(true))
        .then(|| PillView { label: copy::PR_DRAFT.to_owned(), tone: BadgeTone::Neutral });
    let decision = pull_request.review_decision.map(decision_pill);
    let ci = pull_request
        .display
        .ci_rollup
        .clone()
        .map(|label| PillView { label, tone: BadgeTone::Neutral });
    Ok(PullRequestRowView {
        key: format!("{REPO_PR_ROW_PREFIX}{number}"),
        title: pull_request.title.clone(),
        repository: repository.full_path.clone(),
        number,
        reference: format!("{} #{number}", repository.full_path),
        pills: [draft, decision, ci].into_iter().flatten().collect(),
        account: pull_request.author.clone(),
        account_unavailable: false,
        updated: pull_request.provider_updated_at.map(|updated| updated_ago(now_seconds, updated)),
        web_url: None,
    })
}

fn local_row(record: &LocalPullRequest) -> LocalRowView {
    let state = match record.state {
        LocalPullRequestState::Open => copy::REPO_PR_LOCAL_OPEN,
        LocalPullRequestState::Merged => copy::REPO_PR_LOCAL_MERGED,
    };
    LocalRowView {
        key: format!("{REPO_PR_ROW_PREFIX}{}", record.id.as_str()),
        title: record.title.clone(),
        reference: format!("{}{}{}", record.id.as_str(), copy::REPO_PR_LOCAL_SEPARATOR, state),
        revision: record.revision,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalRowView {
    pub key: String,
    pub title: String,
    pub reference: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedView {
    pub rows: Vec<PullRequestRowView>,
    pub stale_remote: Option<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryPullRequestsBody {
    Loading,
    Notice { line: &'static str, detail: Option<String> },
    Local(Vec<LocalRowView>),
    Linked(LinkedView),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiCheckView {
    pub name: String,
    pub flake_rate: String,
    pub heads: String,
    pub trend: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiSlowJobView {
    pub name: String,
    pub duration: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiReportView {
    pub sample: String,
    pub checks: Vec<CiCheckView>,
    pub slowest: Vec<CiSlowJobView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiInsightsBody {
    Loading,
    Notice(&'static str),
    Ready(CiReportView),
}

fn seconds_label(seconds: u64) -> String {
    format!("{seconds}{}", copy::CI_SECONDS_SUFFIX)
}

fn check_view(check: &CiCheckTrend, now_seconds: i64) -> CiCheckView {
    CiCheckView {
        name: check.name.clone(),
        flake_rate: match check.flake_rate_percent {
            Some(percent) => format!("{percent}{}", copy::CI_PERCENT_SUFFIX),
            None => copy::CI_FLAKE_RATE_UNKNOWN.to_owned(),
        },
        heads: format!("{}{}", check.observed_heads, copy::CI_HEADS_SUFFIX),
        trend: check
            .duration_trend
            .iter()
            .map(|point| {
                format!(
                    "{}{}{}",
                    updated_ago(now_seconds, point.completed_at_seconds),
                    copy::CI_FIELD_SEPARATOR,
                    seconds_label(point.duration_seconds)
                )
            })
            .collect(),
    }
}

fn report_view(report: &CiInsightsReport, now_seconds: i64) -> CiReportView {
    CiReportView {
        sample: format!(
            "{}{}{}{}",
            report.observed_attempts,
            copy::CI_ATTEMPTS_SUFFIX,
            copy::CI_FIELD_SEPARATOR,
            report.branch
        ),
        checks: report.checks.iter().map(|check| check_view(check, now_seconds)).collect(),
        slowest: report
            .slowest_jobs
            .iter()
            .map(|job| CiSlowJobView {
                name: job.name.clone(),
                duration: seconds_label(job.duration_seconds),
            })
            .collect(),
    }
}

impl CiInsightsBody {
    pub fn from_insights(insights: &CiInsights, now_seconds: i64) -> Self {
        match insights {
            CiInsights::Ready(report) => Self::Ready(report_view(report, now_seconds)),
            CiInsights::Unavailable { reason } => Self::Notice(ci_unavailable_line(*reason)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryPullRequestsAction {
    Open,
    Close,
    Refresh,
    Sync,
    Select(u64),
    RefreshCi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncOutcome {
    pub notice: Option<&'static str>,
    pub reload: bool,
}

pub fn sync_outcome(summary: &PrSyncSummary) -> SyncOutcome {
    match summary {
        PrSyncSummary::Synced { status: PrSyncStatus::Complete, .. } => {
            SyncOutcome { notice: None, reload: true }
        }
        PrSyncSummary::Synced { status: PrSyncStatus::Partial, .. } => {
            SyncOutcome { notice: Some(copy::REPO_PR_SYNC_PARTIAL), reload: true }
        }
        PrSyncSummary::Synced { status: PrSyncStatus::Failed, .. } => {
            SyncOutcome { notice: Some(copy::REPO_PR_SYNC_FAILED_STATUS), reload: true }
        }
        PrSyncSummary::Unsupported => {
            SyncOutcome { notice: Some(copy::REPO_PR_SYNC_UNSUPPORTED), reload: false }
        }
    }
}

#[derive(Default)]
pub struct RepositoryPullRequestsModel {
    gate: LoadGate,
    open: bool,
    body: Option<RepositoryPullRequestsBody>,
    repository: Option<ProviderRepository>,
    syncing: bool,
    selected: Option<u64>,
    ci: Option<CiInsightsBody>,
}

impl RepositoryPullRequestsModel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn body(&self) -> Option<&RepositoryPullRequestsBody> {
        self.body.as_ref()
    }

    pub fn ci(&self) -> Option<&CiInsightsBody> {
        self.ci.as_ref()
    }

    pub fn selected(&self) -> Option<u64> {
        self.selected
    }

    pub fn syncing(&self) -> bool {
        self.syncing
    }

    pub fn begin_load(&mut self) -> u64 {
        self.body = Some(RepositoryPullRequestsBody::Loading);
        self.selected = None;
        self.ci = None;
        self.gate.begin()
    }

    pub fn begin_sync(&mut self) -> Option<ProviderRepository> {
        if self.syncing {
            return None;
        }
        let repository = self.repository.clone()?;
        self.syncing = true;
        Some(repository)
    }

    pub fn finish_sync(&mut self) {
        self.syncing = false;
    }

    pub fn fail_load(&mut self, generation: u64) {
        if self.gate.admits(generation) {
            self.body = None;
        }
    }

    pub fn apply_loaded(
        &mut self,
        generation: u64,
        loaded: &RepositoryPullRequests,
        now_seconds: i64,
    ) -> Result<()> {
        if !self.gate.admits(generation) {
            return Ok(());
        }
        self.repository = None;
        self.body = Some(match loaded {
            RepositoryPullRequests::NotLinked(reason) => RepositoryPullRequestsBody::Notice {
                line: copy::REPO_PR_NOT_LINKED,
                detail: Some(not_linked_line(*reason).to_owned()),
            },
            RepositoryPullRequests::Ambiguous(candidates) => RepositoryPullRequestsBody::Notice {
                line: copy::REPO_PR_AMBIGUOUS,
                detail: Some(format!(
                    "{}{}",
                    copy::REPO_PR_AMBIGUOUS_PREFIX,
                    candidates.join(copy::REPO_PR_AMBIGUOUS_SEPARATOR)
                )),
            },
            RepositoryPullRequests::Local(records) => {
                RepositoryPullRequestsBody::Local(records.iter().map(local_row).collect())
            }
            RepositoryPullRequests::Linked(linked) => self.apply_linked(linked, now_seconds)?,
        });
        Ok(())
    }

    fn apply_linked(
        &mut self,
        linked: &LinkedPullRequests,
        now_seconds: i64,
    ) -> Result<RepositoryPullRequestsBody> {
        let rows = linked
            .page
            .items
            .iter()
            .map(|item| linked_row(item, &linked.repository, now_seconds))
            .collect::<Result<Vec<_>>>()?;
        self.repository = Some(linked.repository.clone());
        Ok(RepositoryPullRequestsBody::Linked(LinkedView {
            rows,
            stale_remote: linked.stale_remote_url.as_ref().map(stale_remote_line),
            truncated: linked.page.truncated,
        }))
    }

    pub fn select(&mut self, number: u64) -> Option<(ProviderRepository, u64)> {
        let repository = self.repository.clone()?;
        self.selected = Some(number);
        self.ci = Some(CiInsightsBody::Loading);
        Some((repository, number))
    }

    pub fn refresh_ci(&mut self) -> Option<(ProviderRepository, u64)> {
        let number = self.selected?;
        self.select(number)
    }

    pub fn apply_ci(&mut self, number: u64, insights: &CiInsights, now_seconds: i64) {
        if self.selected == Some(number) {
            self.ci = Some(CiInsightsBody::from_insights(insights, now_seconds));
        }
    }

    pub fn fail_ci(&mut self, number: u64) {
        if self.selected == Some(number) {
            self.ci = None;
        }
    }
}
