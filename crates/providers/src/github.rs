use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde_json::{Value, json};
use shared_errors::{DispatchPhase, Error, Result};
use shared_types::forge_repository::{ForgeRepositoryQuery, ForgeVisibility};
use shared_types::preview::DeployedPreview;
use shared_types::provider::{ProviderIssue, ProviderMergeMethod, ProviderPullRequestAction};
use shared_types::{
    MAX_VIEWER_TEAMS, PrInboxBucket, PrInboxStateScope, PrTeamMembershipUnavailableReason,
    PullRequestReviewerDisplay, PullRequestReviewerDisplayKind, ViewerTeam, ViewerTeams,
    ViewerTeamsOutcome,
};
use tokio::sync::Mutex;

use crate::contract::{
    account::verify_account as verify_account_value,
    capability::{
        Capability, CapabilityOutcome, CapabilitySet, GITHUB_REVIEW_COMMENT_CAPABILITIES,
        ServerVersion,
    },
    description::{confirm_title, validate_outgoing_description},
    dto::*,
    identity::*,
    inbox::PullRequestInboxPage,
    sync::{PullRequestReviewerState, PullRequestSyncPage},
    time::Timestamp,
};
use crate::deployment;
use crate::gitlab_sync::{parse_actor_display, parse_people};
use crate::probe_cache::ProbeCache;
use crate::provider_issues::{
    IssueReport, checked_issue_url, comments_of, github_comment, report_comments,
};
use crate::transport::{
    ApiClient, GuardedPage,
    conditional::ConditionalFetch,
    diagnostics::ConnectionFailure,
    origin::GHES_REST_SUFFIX,
    pagination::{DEFAULT_PAGE_SIZE, Page, PageCursor},
};
use crate::{transport::is_cloud_github_api, wire};

const SORT_PARAMETER: &str = "sort";
const PUSHED_SORT: &str = "pushed";
const SEARCH_QUERY_PARAMETER: &str = "q";
const OWNER_QUALIFIER: &str = "user:";
pub(crate) const PUBLIC_VISIBILITY: &str = "public";
pub(crate) const PRIVATE_VISIBILITY: &str = "private";
pub(crate) const INTERNAL_VISIBILITY: &str = "internal";

pub const MINIMUM_GHES_VERSION: [u32; 2] = [3, 21];
pub const NEXT_UNVERIFIED_GHES_VERSION: [u32; 2] = [3, 22];
const REVIEW_NODE_ID_FIELD: &str = "review node id";
const NO_MIN_PROBE_INTERVAL_SECONDS: i64 = 0;
const INBOX_MIN_PROBE_INTERVAL_SECONDS: i64 = 300;
const INVALID_GHES_ORIGINS: &str =
    "GitHub Enterprise API origin must match the web origin with /api/v3";
pub const MAX_VIEWER_TEAM_PAGES: usize = 10;
pub const MAX_OBSERVED_NATIVE_STACK_PAGES: usize = 100;
const GITHUB_REASON_COMPLETED: &str = "completed";
const GITHUB_REASON_NOT_PLANNED: &str = "not_planned";
const GITHUB_ISSUE_STATE_OPEN: &str = "open";
const GITHUB_ISSUE_STATE_CLOSED: &str = "closed";
const GITHUB_PULL_STATE_ALL: &str = "all";
const GITHUB_CHECK_RUN_FILTER_ALL: &str = "all";
const GITHUB_COMMENTS_SEGMENT: &str = "comments";
const GITHUB_TIMELINE_SEGMENT: &str = "timeline";
const REVIEW_REQUEST_ROW: &str = "REQUEST_REVIEW";
const GITHUB_NOTHING_TO_RERUN: &str =
    "the newest run of every workflow on the pull request head neither failed nor was cancelled";
pub(crate) const MAX_REQUESTED_REVIEWERS: usize = 15;
pub(crate) const MAX_PULL_REQUEST_LABELS: usize = 100;
const MAX_GITHUB_LOGIN_BYTES: usize = 39;
const MAX_GITHUB_LABEL_BYTES: usize = 50;
const MERGE_STATE_CLOSED: &str = "closed";
const MERGE_STATE_OPEN: &str = "open";
const GITHUB_ACTIONS_SEGMENT: &str = "actions";
const GITHUB_JOBS_SEGMENT: &str = "jobs";
const GITHUB_RERUN_SEGMENT: &str = "rerun";
const RERUNNABLE_CONCLUSIONS: [(&str, &str); 4] = [
    ("failure", "rerun-failed-jobs"),
    ("cancelled", GITHUB_RERUN_SEGMENT),
    ("timed_out", GITHUB_RERUN_SEGMENT),
    ("startup_failure", GITHUB_RERUN_SEGMENT),
];
const COMPLETED_RUN_STATUS: &str = "completed";
const RUNNING_RUN_STATUS: &str = "in_progress";
const PASSING_CONCLUSIONS: [&str; 3] = ["success", "neutral", "skipped"];
const GITHUB_ACTIONS_SLUG: &str = "github-actions";
const FIRST_RUN_ATTEMPT: u32 = 1;
const MAX_RUN_JOB_PAGES: usize = 5;
const MAX_HEAD_RUN_PAGES: usize = 5;
const MAX_RUN_ENRICHMENTS: usize = 2048;
const CHECK_OUTPUT_FIELDS: [&str; 2] = ["title", "summary"];
const ACTIONS_RUN_FORBIDDEN_STATUS: u16 = 403;
const DEPLOYMENT_CANDIDATES: usize = 5;
const DEPLOYMENT_SUCCEEDED: &str = "success";
const ACTIONS_RUN_MISSING_STATUS: u16 = 404;

pub struct GithubAdapter {
    client: ApiClient,
    pub(crate) sync_pages: ProbeCache<SyncPageKey, PullRequestSyncPage>,
    pub(crate) inbox_pages: ProbeCache<InboxPageKey, PullRequestInboxPage>,
    repository_paths: Mutex<HashMap<RepositoryIdentity, Vec<String>>>,
    run_enrichment: Mutex<HashMap<RunEnrichmentKey, RunEnrichment>>,
}

type RunEnrichmentKey = (String, String, String);

#[derive(Clone)]
struct RunEnrichment {
    workflow: String,
    number: Option<u64>,
    attempt: Option<u32>,
}

pub(crate) type SyncPageKey = (String, String, Option<String>);
pub(crate) type InboxPageKey = (PrInboxBucket, PrInboxStateScope, Option<String>);

struct HeadRun {
    id: u64,
    completed: bool,
    conclusion: Option<String>,
    raw: Value,
}

impl HeadRun {
    fn passed(&self) -> bool {
        self.completed
            && self
                .conclusion
                .as_deref()
                .is_some_and(|conclusion| PASSING_CONCLUSIONS.contains(&conclusion))
    }

    fn check(&self, head_oid: &str) -> Result<CheckRun> {
        let status = match wire::text(&self.raw, "status")?.as_str() {
            COMPLETED_RUN_STATUS => CheckStatus::Completed,
            RUNNING_RUN_STATUS => CheckStatus::Running,
            _ => CheckStatus::Queued,
        };
        let conclusion = match self.conclusion.as_deref() {
            Some("success") => Some(CheckConclusion::Success),
            Some("failure" | "startup_failure") => Some(CheckConclusion::Failure),
            Some("cancelled") => Some(CheckConclusion::Cancelled),
            Some("skipped") => Some(CheckConclusion::Skipped),
            Some("timed_out") => Some(CheckConclusion::TimedOut),
            Some("action_required") => Some(CheckConclusion::ActionRequired),
            Some("neutral") => Some(CheckConclusion::Neutral),
            Some("stale") => Some(CheckConclusion::Stale),
            Some(_) | None => None,
        };
        let completed_at = match status {
            CheckStatus::Completed => Timestamp::optional_from_field(&self.raw, "updated_at")?,
            CheckStatus::Queued | CheckStatus::Running | CheckStatus::Manual => None,
        };
        let name = wire::ci_name(&self.raw, "name")?;
        Ok(CheckRun {
            id: self.id.to_string(),
            name: name.clone(),
            workflow: Some(name),
            job_id: None,
            status,
            conclusion,
            head_oid: head_oid.to_owned(),
            web_url: wire::optional_https_url(&self.raw, "html_url")?,
            started_at: Timestamp::optional_from_field(&self.raw, "run_started_at")?,
            completed_at,
            run_id: Some(self.id.to_string()),
            run_number: None,
            attempt: None,
            failure_excerpt: None,
        })
    }
}

struct WorkflowRun {
    name: String,
    number: Option<u64>,
    attempt: Option<u32>,
}

impl WorkflowRun {
    fn parse(value: &Value) -> Result<Self> {
        let name = wire::ci_name(value, "name")?;
        let number = match wire::optional_count(value, "run_number")? {
            Some(0) => return Err(wire::rejected("run_number")),
            other => other,
        };
        let attempt = match value.get("run_attempt").filter(|attempt| !attempt.is_null()) {
            Some(_) => Some(parse_run_attempt(value)?),
            None => None,
        };
        Ok(Self { name, number, attempt })
    }
}

fn parse_run_attempt(value: &Value) -> Result<u32> {
    match u32::try_from(wire::count(value, "run_attempt")?) {
        Ok(attempt) if attempt > 0 => Ok(attempt),
        _ => Err(wire::rejected("run_attempt")),
    }
}

fn is_absent_actions_resource(error: &Error) -> bool {
    matches!(error, Error::ProviderAppBlocked { .. })
        || matches!(
            error,
            Error::ProviderResponse { status_code, .. }
                if *status_code == ACTIONS_RUN_FORBIDDEN_STATUS
                    || *status_code == ACTIONS_RUN_MISSING_STATUS
        )
}

fn record_parse<T>(
    parsed: Result<T>,
    run_id: &str,
    errors: &mut Vec<(String, Error)>,
) -> Option<T> {
    match parsed {
        Ok(value) => Some(value),
        Err(error) => {
            errors.push((run_id.to_owned(), error));
            None
        }
    }
}

pub struct GithubCheckRunPage {
    pub page: Page<CheckRun>,
    pub errors: Vec<(String, Error)>,
}

enum StackReadback {
    Available(ProviderStack),
    Absent,
    Unavailable,
}

const STACK_READBACK_HTTP_PREFIX: &str = "HTTP";
const STACK_READBACK_RATE_LIMITED: &str = "provider rate limit exceeded";
const STACK_READBACK_INVALID_RESPONSE: &str = "invalid read-back response";
const STACK_READBACK_TRANSPORT_FAILED: &str = "provider transport failed";
const STACK_READBACK_FAILED: &str = "stack read-back failed";

fn uncertain_stack_readback<T>(error: &Error) -> WriteOutcome<T> {
    let cause = match error {
        Error::ProviderResponse { status_code, .. } => {
            format!("{STACK_READBACK_HTTP_PREFIX} {status_code}")
        }
        Error::ProviderNativeStackMissing { .. } => {
            format!("{STACK_READBACK_HTTP_PREFIX} {}", shared_errors::PROVIDER_NOT_FOUND_STATUS)
        }
        Error::ProviderAppBlocked { .. } => error.to_string(),
        Error::RateLimited { .. } => STACK_READBACK_RATE_LIMITED.to_owned(),
        Error::Validation { .. } => STACK_READBACK_INVALID_RESPONSE.to_owned(),
        Error::Provider { .. }
        | Error::ProviderReconnectRequired { .. }
        | Error::Transport { .. } => STACK_READBACK_TRANSPORT_FAILED.to_owned(),
        _ => STACK_READBACK_FAILED.to_owned(),
    };
    WriteOutcome::Uncertain { detail: format!("{UNCERTAIN_WRITE}: {cause}") }
}

impl GithubAdapter {
    pub(crate) fn cloud_change_request_sync_available(
        &self,
        unsupported_origin_reason: &str,
    ) -> Result<bool> {
        let instance = self.scope().instance();
        if instance.kind() != ProviderKind::GitHub {
            return Err(wire::rejected("provider kind"));
        }
        if instance.deployment() != Deployment::Cloud {
            return Ok(false);
        }
        if !is_cloud_github_api(instance.origin()) {
            return Err(Error::Validation { reason: unsupported_origin_reason.to_owned() });
        }
        Ok(true)
    }

    pub fn new(client: ApiClient) -> Result<Self> {
        if client.scope().instance().kind() != ProviderKind::GitHub {
            return Err(wire::rejected("provider kind"));
        }
        let instance = client.scope().instance();
        if instance.deployment() == Deployment::SelfHosted
            && instance.origin().canonical()
                != format!("{}{GHES_REST_SUFFIX}", instance.web_origin().canonical())
        {
            return Err(wire::rejected(INVALID_GHES_ORIGINS));
        }
        Ok(Self::with_client(client))
    }

    pub(crate) fn with_client(client: ApiClient) -> Self {
        Self {
            sync_pages: ProbeCache::new(
                Arc::clone(&client.clock),
                NO_MIN_PROBE_INTERVAL_SECONDS,
                |page| page,
            ),
            inbox_pages: ProbeCache::new(
                Arc::clone(&client.clock),
                INBOX_MIN_PROBE_INTERVAL_SECONDS,
                PullRequestInboxPage::without_rate_limit,
            ),
            repository_paths: Mutex::new(HashMap::new()),
            run_enrichment: Mutex::new(HashMap::new()),
            client,
        }
    }

    pub fn save_credential(
        &self,
        store: &dyn crate::contract::auth::ApiCredentialStore,
    ) -> Result<()> {
        self.client.save_credential(store)
    }

    pub fn scope(&self) -> &AccountScope {
        self.client.scope()
    }

    pub(crate) fn client(&self) -> &ApiClient {
        &self.client
    }

    pub fn capabilities(&self) -> CapabilitySet {
        let mut supported = vec![
            Capability::RepositoryDiscovery,
            Capability::ChangeRequestList,
            Capability::ChangeRequestDetail,
            Capability::ChangeRequestDiff,
            Capability::ForkRelationship,
            Capability::DraftChangeRequest,
            Capability::ReviewSummaries,
            Capability::ReviewThreads,
            Capability::ReviewSubmission,
            Capability::InlineComment,
            Capability::CheckRuns,
            Capability::CommitStatuses,
            Capability::CommitPullRequests,
            Capability::ServerVersionReport,
            Capability::JobLogs,
            Capability::TeamMembership,
        ];
        if self.scope().instance().deployment() == Deployment::Cloud
            && crate::transport::is_cloud_github_api(self.scope().instance().origin())
        {
            supported.push(Capability::ChangeRequestSync);
            // Stacks is a cloud preview; probe_native_stacks confirms it per repo.
            supported.push(Capability::NativeStacks);
        }
        supported.extend(GITHUB_REVIEW_COMMENT_CAPABILITIES);
        CapabilitySet::from_supported(&supported)
    }

    pub fn capabilities_for_version(&self, version: &ServerVersion) -> Result<CapabilitySet> {
        match (self.scope().instance().deployment(), version) {
            (Deployment::Cloud, ServerVersion::Cloud) => Ok(self.capabilities()),
            (Deployment::SelfHosted, ServerVersion::SelfHosted { .. }) => {
                if version.at_least(&MINIMUM_GHES_VERSION)?
                    && !version.at_least(&NEXT_UNVERIFIED_GHES_VERSION)?
                {
                    Ok(self.capabilities())
                } else {
                    Err(Error::Provider {
                        provider: self.scope().instance().kind().label().to_owned(),
                        detail: ConnectionFailure::UnsupportedVersion.detail().to_owned(),
                    })
                }
            }
            _ => Err(Error::Provider {
                provider: self.scope().instance().kind().label().to_owned(),
                detail: ConnectionFailure::UnsupportedVersion.detail().to_owned(),
            }),
        }
    }

    pub async fn verify_connection(&self) -> Result<crate::contract::capability::ServerVersion> {
        self.verify_account().await?;
        if self.scope().instance().deployment() == Deployment::Cloud {
            return Ok(crate::contract::capability::ServerVersion::Cloud);
        }
        let value = self.client.get(&["meta"]).await?;
        let release = wire::text(&value, "installed_version")?;
        let version = ServerVersion::SelfHosted { release };
        self.capabilities_for_version(&version)?;
        Ok(version)
    }

    pub async fn verify_account(&self) -> Result<AccountId> {
        let value = self.client.get(&["user"]).await?;
        verify_account_value(&value, self.scope())
    }

    // Refusals are typed outcomes, transport failures are errors.
    pub async fn viewer_teams(&self) -> Result<ViewerTeamsOutcome> {
        let mut teams = Vec::new();
        let mut cursor = PageCursor::First;
        for _ in 0..MAX_VIEWER_TEAM_PAGES {
            let page =
                match self.client.guarded_page(&["user", "teams"], &page_query(), cursor).await? {
                    GuardedPage::Available(page) => page,
                    GuardedPage::EndpointUnavailable => {
                        return Ok(unavailable_teams(
                            PrTeamMembershipUnavailableReason::EndpointUnavailable,
                        ));
                    }
                    GuardedPage::Unauthorized => {
                        return Ok(unavailable_teams(
                            PrTeamMembershipUnavailableReason::CredentialNotAuthorized,
                        ));
                    }
                };
            for item in &page.items {
                let Ok(team) = parse_viewer_team(item) else {
                    return Ok(unavailable_teams(
                        PrTeamMembershipUnavailableReason::InvalidTeamResponse,
                    ));
                };
                teams.push(team);
            }
            if teams.len() > MAX_VIEWER_TEAMS {
                return Ok(unavailable_teams(PrTeamMembershipUnavailableReason::TeamLimitExceeded));
            }
            match page.cursor() {
                Some(following) => cursor = following,
                None => return Ok(ViewerTeamsOutcome::Available(ViewerTeams::new(teams)?)),
            }
        }
        Ok(unavailable_teams(PrTeamMembershipUnavailableReason::TeamLimitExceeded))
    }

    pub async fn repositories(&self, cursor: PageCursor) -> Result<Page<RepositorySummary>> {
        let page = self.client.page(&["user", "repos"], &page_query(), cursor).await?;
        map_page(page, |value| parse_repository(value, self.scope().instance()))
    }

    pub async fn forge_repositories(
        &self,
        query: &ForgeRepositoryQuery,
    ) -> Result<ForgeRepositoryListing> {
        let mut parameters = page_query();
        let page = match (query.search(), query.owner()) {
            (None, None) => {
                parameters.push((SORT_PARAMETER, PUSHED_SORT.to_owned()));
                self.client.numbered_page(&["user", "repos"], &parameters, query.page()).await?
            }
            (search, owner) => {
                let owner = match owner {
                    Some(owner) => owner.to_owned(),
                    None => wire::text(&self.client.get(&["user"]).await?, "login")?,
                };
                let terms = match search {
                    Some(text) => format!("{text} "),
                    None => String::new(),
                };
                parameters
                    .push((SEARCH_QUERY_PARAMETER, format!("{terms}{OWNER_QUALIFIER}{owner}")));
                self.client
                    .numbered_page(&["search", "repositories"], &parameters, query.page())
                    .await?
            }
        };
        let has_more = page.next.is_some();
        let items = page
            .items
            .iter()
            .map(|value| parse_forge_repository(value, self.scope().instance()))
            .collect::<Result<Vec<_>>>()?;
        Ok(ForgeRepositoryListing { items, has_more })
    }

    pub async fn branch_protected(
        &self,
        repository: &RepositoryIdentity,
        branch: &str,
    ) -> Result<bool> {
        let mut path = self.repository_path(repository).await?;
        path.extend(["branches".to_owned(), branch.to_owned()]);
        let value = self.client.get(&borrow_path(&path)).await?;
        wire::flag(&value, "protected")
    }

    pub async fn repository(&self, locator: &RepositoryLocator) -> Result<RepositorySummary> {
        let (owner, name) = locator.require_flat()?;
        parse_repository(&self.client.get(&["repos", owner, name]).await?, self.scope().instance())
    }

    pub async fn repository_by_remote_id(
        &self,
        remote_id: &RemoteRepositoryId,
    ) -> Result<RepositorySummary> {
        let summary = parse_repository(
            &self.client.get(&["repositories", remote_id.as_str()]).await?,
            self.scope().instance(),
        )?;
        if summary.remote_id != *remote_id {
            return Err(wire::rejected("repository identity changed"));
        }
        Ok(summary)
    }

    pub(crate) async fn repository_path(
        &self,
        repository: &RepositoryIdentity,
    ) -> Result<Vec<String>> {
        if repository.scope() != self.scope() {
            return Err(wire::rejected("repository account scope"));
        }
        let cacheable = self.addresses_repositories_by_id();
        if cacheable && let Some(path) = self.repository_paths.lock().await.get(repository) {
            return Ok(path.clone());
        }
        let resolved = self.repository(repository.locator()).await?;
        if resolved.remote_id != *repository.remote_id() {
            return Err(wire::rejected("repository identity changed"));
        }
        let path = self.resolved_repository_path(repository, &resolved)?;
        if cacheable {
            self.repository_paths.lock().await.insert(repository.clone(), path.clone());
        }
        Ok(path)
    }

    fn addresses_repositories_by_id(&self) -> bool {
        let instance = self.scope().instance();
        instance.kind() == ProviderKind::GitHub && instance.deployment() == Deployment::Cloud
    }

    async fn repository_path_once(&self, repository: &RepositoryIdentity) -> Result<Vec<String>> {
        if repository.scope() != self.scope() {
            return Err(wire::rejected("repository account scope"));
        }
        let (owner, name) = repository.locator().require_flat()?;
        let resolved = parse_repository(
            &self.client.get_once(&["repos", owner, name]).await?,
            self.scope().instance(),
        )?;
        if resolved.remote_id != *repository.remote_id() {
            return Err(wire::rejected("repository identity changed"));
        }
        self.resolved_repository_path(repository, &resolved)
    }

    fn resolved_repository_path(
        &self,
        repository: &RepositoryIdentity,
        resolved: &RepositorySummary,
    ) -> Result<Vec<String>> {
        if self.addresses_repositories_by_id() {
            return Ok(vec!["repositories".into(), repository.remote_id().as_str().into()]);
        }
        let locator = RepositoryLocator::parse(&resolved.full_path)?;
        let (owner, name) = locator.require_flat()?;
        Ok(vec!["repos".into(), owner.into(), name.into()])
    }

    pub async fn list_change_requests(
        &self,
        repository: &RepositoryIdentity,
        cursor: PageCursor,
    ) -> Result<Page<ChangeRequest>> {
        self.list_change_requests_with_state(repository, cursor, false).await
    }

    pub async fn list_change_requests_from(
        &self,
        repository: &RepositoryIdentity,
        (head_path, branch): (&str, &str),
        cursor: PageCursor,
    ) -> Result<Page<ChangeRequest>> {
        let owner = RepositoryLocator::parse(head_path)?;
        let mut path = self.repository_path(repository).await?;
        path.push("pulls".into());
        let mut query = self.client.page_query();
        query.push(("head", format!("{}:{branch}", owner.require_flat()?.0)));
        let page = self.client.page(&borrow_path(&path), &query, cursor).await?;
        map_page(page, |value| {
            parse_change_request(value, self.scope().instance(), repository.remote_id())
        })
    }

    pub async fn list_all_change_requests(
        &self,
        repository: &RepositoryIdentity,
        cursor: PageCursor,
    ) -> Result<Page<ChangeRequest>> {
        self.list_change_requests_with_state(repository, cursor, true).await
    }

    async fn list_change_requests_with_state(
        &self,
        repository: &RepositoryIdentity,
        cursor: PageCursor,
        all_states: bool,
    ) -> Result<Page<ChangeRequest>> {
        let mut path = self.repository_path(repository).await?;
        path.push("pulls".into());
        let mut query = self.client.page_query();
        if all_states {
            query.push(("state", GITHUB_PULL_STATE_ALL.to_owned()));
        }
        let page = self.client.page(&borrow_path(&path), &query, cursor).await?;
        map_page(page, |value| {
            parse_change_request(value, self.scope().instance(), repository.remote_id())
        })
    }

    pub async fn reference_issue(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<Option<ProviderIssue>> {
        self.read_issue(repository, number, None).await
    }

    async fn read_issue(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        details: Option<&IssueReport>,
    ) -> Result<Option<ProviderIssue>> {
        let mut path = self.repository_path(repository).await?;
        let (owner, name) = repository.locator().require_flat()?;
        let issue_number = positive_number(number)?;
        path.extend(["issues".into(), issue_number.clone()]);
        let value = self.client.get(&borrow_path(&path)).await?;
        let issue = crate::provider_issues::github_issue(
            &value,
            self.scope().instance(),
            repository.locator(),
        )?;
        match issue {
            Some(issue) if issue.number == number => match details {
                Some(report) => self.issue_with_details(&path, issue, report).await.map(Some),
                None => Ok(Some(issue)),
            },
            Some(_) => Err(wire::rejected("issue number")),
            None => {
                if wire::count(&value, "number")? != number {
                    return Err(wire::rejected("pull request number"));
                }
                let origin = self.scope().instance().web_origin();
                let raw_url = wire::text(&value, "html_url")?;
                let pull_path = [
                    owner,
                    name,
                    self.scope().instance().kind().pull_request_segment(),
                    &issue_number,
                ];
                if web_url_within(&raw_url, origin, "html_url", &pull_path).is_err() {
                    checked_issue_url(
                        self.scope().instance(),
                        repository.locator(),
                        number,
                        &raw_url,
                        "html_url",
                    )?;
                }
                let marker = wire::object(&value, "pull_request")?;
                if marker.get("html_url").is_some() {
                    web_url_within(
                        &wire::text(marker, "html_url")?,
                        origin,
                        "pull_request.html_url",
                        &pull_path,
                    )?;
                }
                Ok(None)
            }
        }
    }

    pub async fn issue(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        report: &IssueReport,
    ) -> Result<ProviderIssue> {
        self.read_issue(repository, number, Some(report))
            .await?
            .ok_or(Error::ProviderIssueIsPullRequest { number })
    }

    pub async fn transition_issue(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        transition: shared_types::provider::ProviderIssueTransition,
    ) -> Result<ProviderIssue> {
        use shared_types::provider::ProviderIssueTransition as Transition;
        let mut path = pre_send(self.repository_path(repository).await)?;
        path.extend(["issues".into(), pre_send(positive_number(number))?]);
        let parse = |value: &Value| {
            crate::provider_issues::github_issue(
                value,
                self.scope().instance(),
                repository.locator(),
            )?
            .ok_or(Error::ProviderIssueIsPullRequest { number })
        };
        pre_send(parse(&pre_send(self.client.get(&borrow_path(&path)).await)?))?;
        let body = match transition {
            Transition::Reopen => json!({ "state": GITHUB_ISSUE_STATE_OPEN }),
            Transition::Close => {
                json!({ "state": GITHUB_ISSUE_STATE_CLOSED, "state_reason": GITHUB_REASON_COMPLETED })
            }
            Transition::CloseNotPlanned => {
                json!({ "state": GITHUB_ISSUE_STATE_CLOSED, "state_reason": GITHUB_REASON_NOT_PLANNED })
            }
        };
        let outcome = self.client.patch(&borrow_path(&path), body).await?;
        crate::provider_issues::settled_transition(
            outcome,
            parse,
            number,
            transition,
            self.scope().instance().kind(),
        )
    }

    async fn issue_with_details(
        &self,
        issue_path: &[String],
        mut issue: ProviderIssue,
        report: &IssueReport,
    ) -> Result<ProviderIssue> {
        let mut comments_path = borrow_path(issue_path);
        comments_path.push(GITHUB_COMMENTS_SEGMENT);
        let mut timeline_path = borrow_path(issue_path);
        timeline_path.push(GITHUB_TIMELINE_SEGMENT);
        let arrived = |rows: &[Value]| report_comments(&issue, rows, github_comment, report);
        let (comments, timeline) = tokio::try_join!(
            crate::provider_issues::comment_rows(&self.client, &comments_path, &arrived),
            crate::provider_issues::issue_rows(&self.client, &timeline_path),
        )?;
        let complete = comments.complete && timeline.complete;
        let comments = comments_of(&comments.items, github_comment)?;
        let mut linked_issues = Vec::new();
        let mut linked_pull_requests = Vec::new();
        for event in &timeline.items {
            if let Some((relation, is_pull)) =
                crate::provider_issues::linked_reference(event, self.scope().instance())?
            {
                let linked = if is_pull { &mut linked_pull_requests } else { &mut linked_issues };
                if !linked.contains(&relation) {
                    linked.push(relation);
                }
            }
        }
        crate::provider_issues::attach_details(
            &mut issue,
            comments,
            linked_issues,
            linked_pull_requests,
            complete,
        );
        Ok(issue)
    }

    pub async fn change_request(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ChangeRequest> {
        Ok(self.pull_request_value(repository, number).await?.1)
    }

    pub async fn change_standing(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ChangeStanding> {
        let (value, change) = self.pull_request_value(repository, number).await?;
        Ok(ChangeStanding {
            change,
            labels: named(&value, "labels", "name")?,
            reviewers: named(&value, "requested_reviewers", "login")?,
            merge_methods: None,
            auto_merge: wire::optional_object(&value, "auto_merge")?.is_some(),
        })
    }

    pub(crate) async fn pull_request_value(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<(Value, ChangeRequest)> {
        let mut path = self.repository_path(repository).await?;
        path.extend(["pulls".to_string(), positive_number(number)?]);
        let value = self.client.get(&borrow_path(&path)).await?;
        let change = self.checked_change_request(&value, repository, number)?;
        Ok((value, change))
    }

    pub async fn change_request_if_changed(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<ChangeRequest>> {
        let mut path = self.repository_path(repository).await?;
        path.extend(["pulls".to_string(), positive_number(number)?]);
        self.client
            .conditional_fetch(&borrow_path(&path), &[], validator)
            .await?
            .try_map(|value| self.checked_change_request(&value, repository, number))
    }

    fn checked_change_request(
        &self,
        value: &Value,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ChangeRequest> {
        let change = parse_change_request(value, self.scope().instance(), repository.remote_id())?;
        if change.number != number {
            return Err(wire::rejected("pull request number"));
        }
        Ok(change)
    }

    pub async fn branch_tip(
        &self,
        repository: &RepositoryIdentity,
        branch_name: &str,
    ) -> Result<String> {
        let branch_name = wire::ref_name(branch_name, "branch_name")?;
        let mut path = self.repository_path(repository).await?;
        path.extend(["branches".into(), branch_name]);
        let response = self.client.get(&borrow_path(&path)).await?;
        wire::commit_oid_field(wire::object(&response, "commit")?, "sha")
    }

    pub async fn close_change_request(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        expected_base: &str,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let expected_head = pre_send(wire::commit_oid(expected_head, "expected_head"))?;
        let expected_base = pre_send(wire::ref_name(expected_base, "expected_base"))?;
        let current = pre_send(self.change_request(repository, number).await)?;
        if current.head_oid != expected_head || current.target.ref_name != expected_base {
            return pre_send(Err(wire::rejected("review head or base changed")));
        }
        if current.state == ChangeRequestState::Closed
            || current.state == ChangeRequestState::Merged
        {
            return Ok(WriteOutcome::Confirmed(current));
        }
        let mut path = pre_send(self.repository_path(repository).await)?;
        path.extend(["pulls".into(), pre_send(positive_number(number))?]);
        let outcome = self.client.patch(&borrow_path(&path), json!({ "state": "closed" })).await?;
        let (_written, fault) = match outcome.into_parts() {
            Ok(parts) => parts,
            Err(uncertain) => return Ok(uncertain),
        };
        let verified = match self.change_request_once(repository, number).await {
            Ok(verified) => verified,
            Err(_) => return Ok(WriteOutcome::uncertain()),
        };
        if verified.head_oid != expected_head
            || verified.target.ref_name != expected_base
            || verified.state != ChangeRequestState::Closed
        {
            return Ok(WriteOutcome::uncertain());
        }
        Ok(WriteOutcome::confirmed(verified, fault))
    }

    async fn change_request_once(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ChangeRequest> {
        let mut path = self.repository_path_once(repository).await?;
        path.extend(["pulls".to_string(), positive_number(number)?]);
        let change = parse_change_request(
            &self.client.get_once(&borrow_path(&path)).await?,
            self.scope().instance(),
            repository.remote_id(),
        )?;
        if change.number != number {
            return Err(wire::rejected("pull request number"));
        }
        Ok(change)
    }

    async fn stack_path_once(
        &self,
        repository: &RepositoryIdentity,
        stack_number: u64,
    ) -> Result<Vec<String>> {
        let mut path = self.stack_repository_path_once(repository).await?;
        path.extend(["stacks".into(), positive_stack_number(stack_number)?]);
        Ok(path)
    }

    async fn stack_repository_path(&self, repository: &RepositoryIdentity) -> Result<Vec<String>> {
        self.repository_path(repository).await?;
        let (owner, name) = repository.locator().require_flat()?;
        Ok(vec!["repos".into(), owner.into(), name.into()])
    }

    async fn stack_repository_path_once(
        &self,
        repository: &RepositoryIdentity,
    ) -> Result<Vec<String>> {
        self.repository_path_once(repository).await?;
        let (owner, name) = repository.locator().require_flat()?;
        Ok(vec!["repos".into(), owner.into(), name.into()])
    }

    async fn get_stack_once(&self, path: &[String]) -> Result<StackReadback> {
        match self.client.get_once(&borrow_path(path)).await {
            Ok(value) => Ok(StackReadback::Available(parse_provider_stack(&value)?)),
            Err(Error::ProviderNativeStackMissing { .. }) => Ok(StackReadback::Absent),
            Err(Error::ProviderResponse { status_code: 422, .. }) => Ok(StackReadback::Unavailable),
            Err(error) => Err(error),
        }
    }

    pub async fn changed_files(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> Result<Page<ChangedFile>> {
        let mut path = self.repository_path(repository).await?;
        path.extend(["pulls".into(), positive_number(number)?, "files".into()]);
        map_page(
            self.client.page(&borrow_path(&path), &page_query(), cursor).await?,
            parse_changed_file,
        )
    }

    pub async fn reviews(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> Result<Page<ReviewSummary>> {
        let mut path = self.repository_path(repository).await?;
        path.extend(["pulls".into(), positive_number(number)?, "reviews".into()]);
        let mut page =
            self.client.page(&borrow_path(&path), &self.client.page_query(), cursor).await?;
        page.items.retain(|row| !carries_no_review(row));
        map_page(page, parse_review)
    }

    pub async fn deployed_preview(
        &self,
        repository: &RepositoryIdentity,
        head_oid: &str,
    ) -> Result<Option<DeployedPreview>> {
        let mut path = self.repository_path(repository).await?;
        path.push("deployments".into());
        let query = [
            ("sha", wire::commit_oid(head_oid, "head_oid")?),
            ("per_page", DEPLOYMENT_CANDIDATES.to_string()),
        ];
        let deployments = self.client.get_with_query(&borrow_path(&path), &query).await?;
        for deployment in
            wire::root_list(&deployments, "deployments")?.iter().take(DEPLOYMENT_CANDIDATES)
        {
            let mut statuses = path.clone();
            statuses.extend([wire::count(deployment, "id")?.to_string(), "statuses".into()]);
            let latest = [("per_page", "1".to_owned())];
            let statuses = self.client.get_with_query(&borrow_path(&statuses), &latest).await?;
            let Some(status) = wire::root_list(&statuses, "deployment statuses")?.first() else {
                continue;
            };
            if wire::text(status, "state")? != DEPLOYMENT_SUCCEEDED {
                continue;
            }
            let address = wire::optional_text(status, "environment_url")?;
            if let Some(preview) = address.as_deref().and_then(deployment::deployed_preview) {
                return Ok(Some(preview));
            }
        }
        Ok(None)
    }

    pub async fn check_runs(
        &self,
        repository: &RepositoryIdentity,
        head_oid: &str,
        cursor: PageCursor,
    ) -> Result<GithubCheckRunPage> {
        self.check_runs_with_history(repository, head_oid, cursor, false).await
    }

    pub async fn check_run_attempts(
        &self,
        repository: &RepositoryIdentity,
        head_oid: &str,
        cursor: PageCursor,
    ) -> Result<GithubCheckRunPage> {
        self.check_runs_with_history(repository, head_oid, cursor, true).await
    }

    async fn check_runs_with_history(
        &self,
        repository: &RepositoryIdentity,
        head_oid: &str,
        cursor: PageCursor,
        all_attempts: bool,
    ) -> Result<GithubCheckRunPage> {
        let (repository_path, path) = self.check_runs_path(repository, head_oid).await?;
        let mut query = self.client.page_query();
        if all_attempts {
            query.push(("filter", GITHUB_CHECK_RUN_FILTER_ALL.to_owned()));
        }
        let page = self.client.page(&borrow_path(&path), &query, cursor).await?;
        self.enriched_check_runs(&repository_path, head_oid, page).await
    }

    pub async fn check_runs_if_changed(
        &self,
        repository: &RepositoryIdentity,
        head_oid: &str,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<GithubCheckRunPage>> {
        let (repository_path, path) = self.check_runs_path(repository, head_oid).await?;
        match self
            .client
            .conditional_page(
                &borrow_path(&path),
                &self.client.page_query(),
                PageCursor::First,
                validator,
            )
            .await?
        {
            ConditionalFetch::NotModified { server_at } => {
                Ok(ConditionalFetch::NotModified { server_at })
            }
            ConditionalFetch::Fresh { value, validator, server_at } => {
                Ok(ConditionalFetch::Fresh {
                    value: self.enriched_check_runs(&repository_path, head_oid, value).await?,
                    validator,
                    server_at,
                })
            }
        }
    }

    pub async fn commit_statuses_if_changed(
        &self,
        repository: &RepositoryIdentity,
        head_oid: &str,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<Page<CheckRun>>> {
        let path = self.commit_statuses_path(repository, head_oid).await?;
        self.client
            .conditional_page(
                &borrow_path(&path),
                &self.client.page_query(),
                PageCursor::First,
                validator,
            )
            .await?
            .try_map(|page| map_page(page, |value| self.head_status(value, head_oid)))
    }

    async fn check_runs_path(
        &self,
        repository: &RepositoryIdentity,
        head_oid: &str,
    ) -> Result<(Vec<String>, Vec<String>)> {
        let repository_path = self.repository_path(repository).await?;
        let mut path = repository_path.clone();
        path.extend([
            "commits".into(),
            wire::commit_oid(head_oid, "head_oid")?,
            "check-runs".into(),
        ]);
        Ok((repository_path, path))
    }

    async fn commit_statuses_path(
        &self,
        repository: &RepositoryIdentity,
        head_oid: &str,
    ) -> Result<Vec<String>> {
        let mut path = self.repository_path(repository).await?;
        path.extend(["commits".into(), wire::commit_oid(head_oid, "head_oid")?, "statuses".into()]);
        Ok(path)
    }

    async fn enriched_check_runs(
        &self,
        repository_path: &[String],
        head_oid: &str,
        page: Page<Value>,
    ) -> Result<GithubCheckRunPage> {
        let mut checks = Page {
            items: page
                .items
                .iter()
                .map(|value| parse_check(value, head_oid))
                .collect::<Result<Vec<_>>>()?,
            next: page.next,
            rate_limit: page.rate_limit,
            visited_pages: page.visited_pages,
        };
        let mut runs: HashMap<String, Option<WorkflowRun>> = HashMap::new();
        let mut run_jobs: HashMap<String, Option<HashMap<String, u32>>> = HashMap::new();
        let mut errors = Vec::new();
        for (index, value) in page.items.iter().enumerate() {
            let check = checks.items.get_mut(index).ok_or_else(|| wire::rejected("check count"))?;
            let Some((run_id, job_id)) = github_actions_run_job(value)? else {
                continue;
            };
            let cache_key = (repository_path.join("/"), run_id.clone(), job_id.clone());
            let cached = self.run_enrichment.lock().await.get(&cache_key).cloned();
            if let Some(enrichment) = cached {
                if wire::optional_ci_name(value, "workflow_name")?.is_none() {
                    check.workflow = Some(enrichment.workflow);
                }
                check.run_number = enrichment.number;
                check.attempt = enrichment.attempt;
                continue;
            }
            if !runs.contains_key(&run_id) {
                let mut run_path = repository_path.to_vec();
                run_path.extend(["actions".into(), "runs".into(), run_id.clone()]);
                let run = match self.client.get(&borrow_path(&run_path)).await {
                    Ok(resource) => {
                        record_parse(WorkflowRun::parse(&resource), &run_id, &mut errors)
                    }
                    Err(error) if is_absent_actions_resource(&error) => None,
                    Err(error) => {
                        errors.push((run_id.clone(), error));
                        None
                    }
                };
                runs.insert(run_id.clone(), run);
            }
            let Some(run) = runs.get(&run_id).ok_or_else(|| wire::rejected("workflow"))? else {
                continue;
            };
            if wire::optional_ci_name(value, "workflow_name")?.is_none() {
                check.workflow = Some(run.name.clone());
            }
            check.run_number = run.number;
            check.attempt = match run.attempt {
                None | Some(FIRST_RUN_ATTEMPT) => run.attempt,
                Some(run_attempt) => {
                    if !run_jobs.contains_key(&run_id) {
                        let jobs = match self
                            .run_job_attempts(repository_path, &run_id, run_attempt)
                            .await
                        {
                            Ok(jobs) => jobs,
                            Err(error) => {
                                errors.push((run_id.clone(), error));
                                None
                            }
                        };
                        run_jobs.insert(run_id.clone(), jobs);
                    }
                    run_jobs
                        .get(&run_id)
                        .ok_or_else(|| wire::rejected("run jobs"))?
                        .as_ref()
                        .and_then(|jobs| jobs.get(&job_id))
                        .copied()
                }
            };
            if errors.iter().all(|(failed, _)| *failed != run_id) {
                let mut cache = self.run_enrichment.lock().await;
                if cache.len() >= MAX_RUN_ENRICHMENTS {
                    cache.clear();
                }
                cache.insert(
                    cache_key,
                    RunEnrichment {
                        workflow: run.name.clone(),
                        number: run.number,
                        attempt: check.attempt,
                    },
                );
            }
        }
        Ok(GithubCheckRunPage { page: checks, errors })
    }

    async fn run_job_attempts(
        &self,
        repository_path: &[String],
        run_id: &str,
        run_attempt: u32,
    ) -> Result<Option<HashMap<String, u32>>> {
        let mut path = repository_path.to_vec();
        path.extend(["actions".into(), "runs".into(), run_id.to_owned(), "jobs".into()]);
        let mut query = self.client.page_query();
        query.push(("filter", GITHUB_CHECK_RUN_FILTER_ALL.to_owned()));
        let mut attempts = HashMap::new();
        let mut cursor = PageCursor::First;
        for _ in 0..MAX_RUN_JOB_PAGES {
            let page = match self.client.page(&borrow_path(&path), &query, cursor).await {
                Ok(page) => page,
                Err(error) if is_absent_actions_resource(&error) => return Ok(None),
                Err(error) => return Err(error),
            };
            for job in &page.items {
                if wire::count(job, "run_id")?.to_string() != run_id {
                    return Err(wire::rejected("job run_id"));
                }
                let attempt = parse_run_attempt(job)?;
                if attempt > run_attempt {
                    return Err(wire::rejected("job run_attempt"));
                }
                attempts.insert(wire::count(job, "id")?.to_string(), attempt);
            }
            match page.cursor() {
                Some(next) => cursor = next,
                None => return Ok(Some(attempts)),
            }
        }
        Err(wire::rejected("run jobs page limit"))
    }

    pub async fn change_request_commit_oids(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> Result<Page<String>> {
        let mut path = self.repository_path(repository).await?;
        path.extend(["pulls".into(), positive_number(number)?, "commits".into()]);
        map_page(
            self.client.page(&borrow_path(&path), &self.client.page_query(), cursor).await?,
            |value| wire::commit_oid_field(value, "sha"),
        )
    }

    pub async fn commit_statuses(
        &self,
        repository: &RepositoryIdentity,
        head_oid: &str,
        cursor: PageCursor,
    ) -> Result<Page<CheckRun>> {
        let path = self.commit_statuses_path(repository, head_oid).await?;
        map_page(
            self.client.page(&borrow_path(&path), &self.client.page_query(), cursor).await?,
            |value| self.head_status(value, head_oid),
        )
    }

    fn head_status(&self, value: &Value, head_oid: &str) -> Result<CheckRun> {
        let instance = self.scope().instance();
        match instance.kind() {
            ProviderKind::Forgejo => crate::forgejo::parse_status(value, instance, head_oid),
            ProviderKind::GitHub | ProviderKind::GitLab => parse_status(value, head_oid),
        }
    }

    pub async fn job_log(
        &self,
        repository: &RepositoryIdentity,
        job_id: &str,
        search_query: Option<&str>,
    ) -> Result<CapabilityOutcome<JobLog>> {
        let job_id = wire::positive_number_field(job_id, "job_id")?;
        let mut path = self.repository_path(repository).await?;
        path.extend(["actions".into(), "jobs".into(), job_id.clone(), "logs".into()]);
        match self.client.job_log(&borrow_path(&path), Capability::JobLogs).await? {
            CapabilityOutcome::Available(body) => {
                Ok(CapabilityOutcome::Available(JobLog::build(job_id, body, search_query)?))
            }
            CapabilityOutcome::Unavailable { capability, detail } => {
                Ok(CapabilityOutcome::Unavailable { capability, detail })
            }
        }
    }

    pub async fn submit_review(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        draft: ReviewDraft,
    ) -> Result<WriteOutcome<ReviewSummary>> {
        let draft = draft.validated()?;
        let expected_head = wire::commit_oid(expected_head, "expected_head")?;
        let current = pre_send(self.change_request(repository, number).await)?;
        if current.head_oid != expected_head
            || draft.commit_oid.as_ref().is_some_and(|oid| oid != &expected_head)
        {
            return Err(wire::review_head_changed());
        }
        let event = crate::github_mutations::review_event(draft.verdict)?;
        let comments = draft
            .comments
            .iter()
            .map(|comment| {
                if comment.line == 0 {
                    return Err(wire::rejected("comment line"));
                }
                let path = wire::repository_relative_path(&comment.path, "comment path")?;
                let side = match comment.side {
                    DiffSide::Original => DIFF_SIDE_LEFT,
                    DiffSide::Modified => DIFF_SIDE_RIGHT,
                };
                let mut payload =
                    json!({"path":path, "body":comment.body, "line":comment.line, "side":side});
                if let Some(start_line) = comment.start_line {
                    if start_line == 0 || start_line >= comment.line {
                        return Err(wire::rejected("comment range"));
                    }
                    payload["start_line"] = json!(start_line);
                    payload["start_side"] = json!(side);
                }
                Ok(payload)
            })
            .collect::<Result<Vec<_>>>()?;
        let mut path = pre_send(self.repository_path(repository).await)?;
        path.extend(["pulls".into(), positive_number(number)?, "reviews".into()]);
        let outcome = self.client.post(&borrow_path(&path),
            json!({"body":draft.body,"event":event,"commit_id":expected_head,"comments":comments})).await?;
        map_write(outcome, parse_review)
    }

    // PATCH base; re-read the PR and compare rather than retry.
    pub async fn retarget_base(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        target_branch: &str,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let expected_head = pre_send(wire::commit_oid(expected_head, "expected_head"))?;
        let target_branch = pre_send(wire::ref_name(target_branch, "target_branch"))?;
        let current = pre_send(self.change_request(repository, number).await)?;
        if current.head_oid != expected_head {
            return pre_send(Err(wire::review_head_changed()));
        }
        let mut path = pre_send(self.repository_path(repository).await)?;
        path.extend(["pulls".into(), pre_send(positive_number(number))?]);
        let outcome =
            self.client.patch(&borrow_path(&path), json!({ "base": target_branch })).await?;
        settle_retarget(
            outcome,
            self.change_request_once(repository, number),
            &expected_head,
            &target_branch,
            number,
            self.scope().instance().kind().label(),
        )
        .await
    }

    pub async fn pull_request_action(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        action: &ProviderPullRequestAction,
    ) -> Result<WriteOutcome<()>> {
        if action.is_scheduled_merge() {
            return self.merge_action(repository, number, expected_head, action).await;
        }
        let expected_head = pre_send(wire::commit_oid(expected_head, "expected_head"))?;
        let number_path = pre_send(positive_number(number))?;
        let payload = pre_send(action_payload(action, &expected_head))?;
        let current = pre_send(self.change_request(repository, number).await)?;
        if current.head_oid != expected_head {
            return pre_send(Err(wire::review_head_changed()));
        }
        let mut path = pre_send(self.repository_path(repository).await)?;
        match action {
            ProviderPullRequestAction::Merge { .. } => {
                path.extend(["pulls".into(), number_path, "merge".into()]);
                let outcome = self.client.put(&borrow_path(&path), payload).await?;
                map_write(outcome, parse_merge_receipt)
            }
            ProviderPullRequestAction::Close | ProviderPullRequestAction::Reopen => {
                let wanted = if matches!(action, ProviderPullRequestAction::Close) {
                    MERGE_STATE_CLOSED
                } else {
                    MERGE_STATE_OPEN
                };
                path.extend(["pulls".into(), number_path]);
                let outcome = self.client.patch(&borrow_path(&path), payload).await?;
                map_write(outcome, |value| parse_pull_state(value, wanted))
            }
            ProviderPullRequestAction::RequestReviewers { .. } => {
                path.extend(["pulls".into(), number_path, "requested_reviewers".into()]);
                let outcome = self.client.post(&borrow_path(&path), payload).await?;
                map_write(outcome, |_| Ok(()))
            }
            ProviderPullRequestAction::RemoveReviewers { reviewers } => {
                path.extend(["pulls".into(), number_path, "requested_reviewers".into()]);
                let outcome = self.client.delete_with_payload(&borrow_path(&path), payload).await?;
                map_write(outcome, |value| parse_reviewers_removed(value, reviewers))
            }
            ProviderPullRequestAction::SetLabels { .. } => {
                path.extend(["issues".into(), number_path, "labels".into()]);
                let outcome = self.client.put(&borrow_path(&path), payload).await?;
                map_write(outcome, |_| Ok(()))
            }
            ProviderPullRequestAction::SetText { title, .. } => {
                path.extend(["pulls".into(), number_path]);
                let outcome = self.client.patch(&borrow_path(&path), payload).await?;
                map_write(outcome, |value| confirm_title(value, title))
            }
            ProviderPullRequestAction::RerunFailedChecks => {
                self.rerun_failed_workflow_runs(path, &expected_head).await
            }
            ProviderPullRequestAction::RerunJob { job_id } => {
                self.rerun_job(path, job_id, &expected_head).await
            }
            ProviderPullRequestAction::EnableAutoMerge { .. }
            | ProviderPullRequestAction::DisableAutoMerge
            | ProviderPullRequestAction::Enqueue
            | ProviderPullRequestAction::Dequeue => {
                self.merge_action(repository, number, &expected_head, action).await
            }
            ProviderPullRequestAction::MarkReady => {
                path.extend(["pulls".into(), number_path]);
                let pull_request = pre_send(self.client.get(&borrow_path(&path)).await)?;
                let node_id = pre_send(wire::text(&pull_request, "node_id"))?;
                self.mark_pull_request_ready(&node_id).await
            }
            ProviderPullRequestAction::ConvertToDraft => {
                path.extend(["pulls".into(), number_path]);
                let pull_request = pre_send(self.client.get(&borrow_path(&path)).await)?;
                let node_id = pre_send(wire::text(&pull_request, "node_id"))?;
                self.convert_pull_request_to_draft(&node_id).await
            }
        }
    }

    async fn rerun_job(
        &self,
        mut path: Vec<String>,
        job_id: &str,
        expected_head: &str,
    ) -> Result<WriteOutcome<()>> {
        let job_id = pre_send(wire::positive_number_field(job_id, "job_id"))?;
        path.extend([GITHUB_ACTIONS_SEGMENT.into(), GITHUB_JOBS_SEGMENT.into(), job_id]);
        let job = pre_send(self.client.get(&borrow_path(&path)).await)?;
        if pre_send(wire::commit_oid_field(&job, "head_sha"))? != expected_head {
            return pre_send(Err(wire::rejected("job head SHA")));
        }
        path.push(GITHUB_RERUN_SEGMENT.into());
        let outcome = self.client.post_empty(&borrow_path(&path)).await?;
        map_write(outcome, |_| Ok(()))
    }

    async fn newest_head_runs(
        &self,
        runs_path: &[String],
        expected_head: &str,
    ) -> Result<BTreeMap<(u64, String), HeadRun>> {
        let mut query = page_query();
        query.push(("head_sha", expected_head.to_owned()));
        let mut newest: BTreeMap<(u64, String), HeadRun> = BTreeMap::new();
        let mut cursor = PageCursor::First;
        for _ in 0..MAX_HEAD_RUN_PAGES {
            let page = self.client.page(&borrow_path(runs_path), &query, cursor).await?;
            for value in &page.items {
                let run = parse_head_run(value, expected_head)?;
                let workflow = (wire::count(value, "workflow_id")?, wire::text(value, "event")?);
                if newest.get(&workflow).is_none_or(|known| known.id < run.id) {
                    newest.insert(workflow, run);
                }
            }
            match page.cursor() {
                Some(next) => cursor = next,
                None => return Ok(newest),
            }
        }
        Err(wire::rejected("workflow runs page limit"))
    }

    pub async fn unpassed_head_runs(
        &self,
        repository: &RepositoryIdentity,
        expected_head: &str,
    ) -> Result<Vec<CheckRun>> {
        let mut runs_path = self.repository_path(repository).await?;
        runs_path.extend(["actions".into(), "runs".into()]);
        let newest = self.newest_head_runs(&runs_path, expected_head).await?;
        newest.values().filter(|run| !run.passed()).map(|run| run.check(expected_head)).collect()
    }

    async fn rerun_failed_workflow_runs(
        &self,
        repository_path: Vec<String>,
        expected_head: &str,
    ) -> Result<WriteOutcome<()>> {
        let mut runs_path = repository_path.clone();
        runs_path.extend(["actions".into(), "runs".into()]);
        let newest = pre_send(self.newest_head_runs(&runs_path, expected_head).await)?;
        let mut runs = Vec::new();
        for (conclusion, endpoint) in RERUNNABLE_CONCLUSIONS {
            let ended = newest.values().filter(|run| run.conclusion.as_deref() == Some(conclusion));
            runs.extend(ended.map(|run| (run.id, endpoint)));
        }
        if runs.is_empty() {
            return pre_send(Err(Error::Validation { reason: GITHUB_NOTHING_TO_RERUN.to_owned() }));
        }
        let mut fault = None;
        for (run_id, endpoint) in runs {
            let mut path = repository_path.clone();
            path.extend(["actions".into(), "runs".into(), run_id.to_string(), endpoint.into()]);
            match self.client.post_empty(&borrow_path(&path)).await?.into_parts() {
                Ok((_, run_fault)) => fault = fault.or(run_fault),
                Err(uncertain) => return Ok(uncertain),
            }
        }
        Ok(WriteOutcome::confirmed((), fault))
    }

    pub async fn create_change_request(
        &self,
        repository: &RepositoryIdentity,
        source_branch: &str,
        target_branch: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let request = pre_send(wire::OutgoingChangeRequest::new(
            source_branch,
            target_branch,
            title,
            body,
            "body",
        ))?;
        let head = request.source_branch.clone();
        self.post_change_request(repository, head, request, draft).await
    }

    pub async fn create_fork_change_request(
        &self,
        repository: &RepositoryIdentity,
        (fork, source_branch): (&RepositoryIdentity, &str),
        target_branch: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let request = pre_send(wire::OutgoingChangeRequest::new(
            source_branch,
            target_branch,
            title,
            body,
            "body",
        ))?;
        let owner = fork.locator().namespace().join("/");
        let head = format!("{owner}:{}", request.source_branch);
        self.post_change_request(repository, head, request, draft).await
    }

    async fn post_change_request(
        &self,
        repository: &RepositoryIdentity,
        head: String,
        request: wire::OutgoingChangeRequest,
        draft: bool,
    ) -> Result<WriteOutcome<ChangeRequest>> {
        let mut path = pre_send(self.repository_path(repository).await)?;
        path.push("pulls".into());
        let outcome = self
            .client
            .post(
                &borrow_path(&path),
                json!({"title": request.title, "head": head, "base": request.target_branch, "body": request.body, "draft": draft}),
            )
            .await?;
        map_write(outcome, |value| {
            parse_change_request(value, self.scope().instance(), repository.remote_id())
        })
    }

    pub async fn repository_labels(&self, repository: &RepositoryIdentity) -> Result<Vec<String>> {
        let mut path = self.repository_path(repository).await?;
        path.push("labels".into());
        let rows = crate::provider_issues::issue_rows(&self.client, &borrow_path(&path)).await?;
        rows.items.iter().map(|label| wire::text(label, "name")).collect()
    }

    // Capability probe (404/422 on GET /stacks means unavailable).
    pub async fn list_stacks(
        &self,
        repository: &RepositoryIdentity,
        cursor: PageCursor,
    ) -> Result<CapabilityOutcome<Page<ProviderStack>>> {
        if !self.capabilities().supports(Capability::NativeStacks) {
            return Ok(CapabilityOutcome::unavailable(Capability::NativeStacks));
        }
        let mut path = self.stack_repository_path(repository).await?;
        path.push("stacks".into());
        let outcome = self
            .client
            .stacks_page(
                &borrow_path(&path),
                &self.client.page_query(),
                cursor,
                Capability::NativeStacks,
                repository.remote_id(),
            )
            .await?;
        match outcome {
            CapabilityOutcome::Unavailable { capability, detail } => {
                Ok(CapabilityOutcome::Unavailable { capability, detail })
            }
            CapabilityOutcome::Available(page) => {
                Ok(CapabilityOutcome::Available(map_page(page, parse_provider_stack)?))
            }
        }
    }

    pub async fn list_all_stacks(
        &self,
        repository: &RepositoryIdentity,
    ) -> Result<CapabilityOutcome<Vec<ProviderStack>>> {
        let mut cursor = PageCursor::First;
        let mut stacks = Vec::new();
        for page_number in 0..MAX_OBSERVED_NATIVE_STACK_PAGES {
            match self.list_stacks(repository, cursor).await? {
                CapabilityOutcome::Unavailable { capability, detail } => {
                    return Ok(CapabilityOutcome::Unavailable { capability, detail });
                }
                CapabilityOutcome::Available(page) => {
                    let next = page.cursor();
                    stacks.extend(page.items);
                    match next {
                        Some(_) if page_number + 1 == MAX_OBSERVED_NATIVE_STACK_PAGES => {
                            return Err(native_stack_page_limit_exceeded());
                        }
                        Some(next) => cursor = next,
                        None => return Ok(CapabilityOutcome::Available(stacks)),
                    }
                }
            }
        }
        Err(native_stack_page_limit_exceeded())
    }

    // GitHub Stacks has no cross-fork support; reject up front.
    pub async fn create_stack(
        &self,
        repository: &RepositoryIdentity,
        pull_requests_bottom_to_top: &[u64],
    ) -> Result<WriteOutcome<ProviderStack>> {
        pre_send(self.capabilities().require(Capability::NativeStacks))?;
        if pull_requests_bottom_to_top.is_empty()
            || pull_requests_bottom_to_top.len() > MAX_NATIVE_STACK_PULL_REQUESTS
        {
            return pre_send(Err(wire::rejected("pull_requests")));
        }
        for &number in pull_requests_bottom_to_top {
            pre_send(self.reject_cross_fork(repository, number).await)?;
        }
        let mut path = pre_send(self.stack_repository_path(repository).await)?;
        path.push("stacks".into());
        let outcome = self
            .client
            .post(&borrow_path(&path), json!({ "pull_requests": pull_requests_bottom_to_top }))
            .await?;
        let outcome = map_write(outcome, parse_provider_stack)?;
        let (written, fault) = match outcome.into_parts() {
            Ok(parts) => parts,
            Err(uncertain) => return Ok(uncertain),
        };
        let readback_path = match self.stack_path_once(repository, written.number).await {
            Ok(path) => path,
            Err(error) => return Ok(uncertain_stack_readback(&error)),
        };
        let verified = match self.get_stack_once(&readback_path).await {
            Ok(StackReadback::Available(stack)) => stack,
            Ok(StackReadback::Absent | StackReadback::Unavailable) => {
                return Ok(WriteOutcome::uncertain());
            }
            Err(error) => return Ok(uncertain_stack_readback(&error)),
        };
        post_send(confirm_native_stack(
            verified,
            pull_requests_bottom_to_top,
            fault,
            self.scope().instance().kind().label(),
        ))
    }

    pub async fn add_to_stack(
        &self,
        repository: &RepositoryIdentity,
        stack_number: u64,
        pull_request_number: u64,
    ) -> Result<WriteOutcome<ProviderStack>> {
        pre_send(self.capabilities().require(Capability::NativeStacks))?;
        pre_send(positive(pull_request_number, "pull request number"))?;
        pre_send(self.reject_cross_fork(repository, pull_request_number).await)?;
        let mut path = pre_send(self.stack_repository_path(repository).await)?;
        path.extend([
            "stacks".into(),
            pre_send(positive_stack_number(stack_number))?,
            "add".into(),
        ]);
        let outcome = self
            .client
            .post(&borrow_path(&path), json!({ "pull_request_number": pull_request_number }))
            .await?;
        let outcome = map_write(outcome, parse_provider_stack)?;
        let (_written, fault) = match outcome.into_parts() {
            Ok(parts) => parts,
            Err(uncertain) => return Ok(uncertain),
        };
        let readback_path = match self.stack_path_once(repository, stack_number).await {
            Ok(path) => path,
            Err(error) => return Ok(uncertain_stack_readback(&error)),
        };
        let verified = match self.get_stack_once(&readback_path).await {
            Ok(StackReadback::Available(stack)) => stack,
            Ok(StackReadback::Absent | StackReadback::Unavailable) => {
                return Ok(WriteOutcome::uncertain());
            }
            Err(error) => return Ok(uncertain_stack_readback(&error)),
        };
        post_send(confirm_native_stack_member_at_top(
            verified,
            pull_request_number,
            fault,
            self.scope().instance().kind().label(),
        ))
    }

    pub async fn unstack(
        &self,
        repository: &RepositoryIdentity,
        stack_number: u64,
        pull_request_number: u64,
    ) -> Result<WriteOutcome<ProviderStack>> {
        pre_send(self.capabilities().require(Capability::NativeStacks))?;
        pre_send(positive(pull_request_number, "pull request number"))?;
        let mut path = pre_send(self.stack_repository_path(repository).await)?;
        path.extend([
            "stacks".into(),
            pre_send(positive_stack_number(stack_number))?,
            "unstack".into(),
        ]);
        let outcome = self
            .client
            .post(&borrow_path(&path), json!({ "pull_request_number": pull_request_number }))
            .await?;
        let outcome = map_write(outcome, parse_provider_stack)?;
        let (written, fault) = match outcome.into_parts() {
            Ok(parts) => parts,
            Err(uncertain) => return Ok(uncertain),
        };
        let readback_path = match self.stack_path_once(repository, stack_number).await {
            Ok(path) => path,
            Err(error) => return Ok(uncertain_stack_readback(&error)),
        };
        let readback = self.get_stack_once(&readback_path).await;
        match readback {
            Ok(StackReadback::Absent) => {
                let mut absent = written;
                absent.pull_requests.retain(|item| item.number != pull_request_number);
                post_send(confirm_unstacked(
                    absent,
                    pull_request_number,
                    fault,
                    self.scope().instance().kind().label(),
                ))
            }
            Ok(StackReadback::Available(verified)) => post_send(confirm_unstacked(
                verified,
                pull_request_number,
                fault,
                self.scope().instance().kind().label(),
            )),
            Ok(StackReadback::Unavailable) => Ok(WriteOutcome::uncertain()),
            Err(error) => Ok(uncertain_stack_readback(&error)),
        }
    }

    async fn reject_cross_fork(&self, repository: &RepositoryIdentity, number: u64) -> Result<()> {
        let change_request = self.change_request(repository, number).await?;
        if change_request.from_fork {
            return Err(cross_fork_native_stack_rejected(number));
        }
        Ok(())
    }
}

fn action_payload(action: &ProviderPullRequestAction, expected_head: &str) -> Result<Value> {
    match action {
        ProviderPullRequestAction::Merge { method } => {
            let merge_method = match method {
                ProviderMergeMethod::Merge => "merge",
                ProviderMergeMethod::Squash => "squash",
                ProviderMergeMethod::Rebase => "rebase",
            };
            Ok(json!({ "merge_method": merge_method, "sha": expected_head }))
        }
        ProviderPullRequestAction::Close => Ok(json!({ "state": MERGE_STATE_CLOSED })),
        ProviderPullRequestAction::Reopen => Ok(json!({ "state": MERGE_STATE_OPEN })),
        ProviderPullRequestAction::RequestReviewers { reviewers }
        | ProviderPullRequestAction::RemoveReviewers { reviewers } => {
            if reviewers.is_empty() || reviewers.len() > MAX_REQUESTED_REVIEWERS {
                return Err(wire::rejected("reviewers"));
            }
            let reviewers =
                reviewers.iter().map(|login| github_login(login)).collect::<Result<Vec<_>>>()?;
            Ok(json!({ "reviewers": reviewers }))
        }
        ProviderPullRequestAction::SetLabels { labels } => {
            if labels.len() > MAX_PULL_REQUEST_LABELS {
                return Err(wire::rejected("labels"));
            }
            let labels =
                labels.iter().map(|label| github_label(label)).collect::<Result<Vec<_>>>()?;
            Ok(json!({ "labels": labels }))
        }
        ProviderPullRequestAction::SetText { title, body } => Ok(json!({
            "title": wire::bounded_text(title, "title")?,
            "body": validate_outgoing_description(body)?,
        })),
        ProviderPullRequestAction::RerunFailedChecks
        | ProviderPullRequestAction::RerunJob { .. }
        | ProviderPullRequestAction::EnableAutoMerge { .. }
        | ProviderPullRequestAction::DisableAutoMerge
        | ProviderPullRequestAction::Enqueue
        | ProviderPullRequestAction::Dequeue
        | ProviderPullRequestAction::MarkReady
        | ProviderPullRequestAction::ConvertToDraft => Ok(Value::Null),
    }
}

pub(crate) fn github_login(raw: &str) -> Result<String> {
    let charset =
        raw.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if raw.is_empty() || raw.len() > MAX_GITHUB_LOGIN_BYTES || !charset {
        return Err(wire::rejected("reviewer login"));
    }
    Ok(raw.to_owned())
}

fn github_label(raw: &str) -> Result<String> {
    if raw.len() > MAX_GITHUB_LABEL_BYTES {
        return Err(wire::rejected("label"));
    }
    wire::bounded_text(raw, "label")
}

fn parse_merge_receipt(value: &Value) -> Result<()> {
    if !wire::flag(value, "merged")? {
        return Err(wire::rejected("merged"));
    }
    wire::commit_oid_field(value, "sha")?;
    Ok(())
}

fn named(value: &Value, field: &str, key: &str) -> Result<Vec<String>> {
    if value.get(field).is_some_and(Value::is_null) {
        return Ok(Vec::new());
    }
    wire::list(value, field)?.iter().map(|item| wire::text(item, key)).collect()
}

fn parse_reviewers_removed(value: &Value, removed: &[String]) -> Result<()> {
    for user in wire::list(value, "requested_reviewers")? {
        let login = wire::text(user, "login")?;
        if removed.iter().any(|candidate| candidate.eq_ignore_ascii_case(&login)) {
            return Err(wire::rejected("requested_reviewers"));
        }
    }
    Ok(())
}

fn parse_pull_state(value: &Value, wanted: &str) -> Result<()> {
    if wire::text(value, "state")? != wanted {
        return Err(wire::rejected("state"));
    }
    Ok(())
}

fn parse_head_run(run: &Value, expected_head: &str) -> Result<HeadRun> {
    if wire::commit_oid_field(run, "head_sha")? != expected_head {
        return Err(wire::rejected("workflow run head"));
    }
    match wire::count(run, "id")? {
        0 => Err(wire::rejected("workflow run id")),
        id => Ok(HeadRun {
            id,
            completed: wire::optional_text(run, "status")?.as_deref() == Some(COMPLETED_RUN_STATUS),
            conclusion: wire::optional_text(run, "conclusion")?,
            raw: run.clone(),
        }),
    }
}

pub(crate) fn pre_send<T>(result: Result<T>) -> Result<T> {
    result.map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))
}

fn post_send<T>(result: Result<T>) -> Result<T> {
    result.map_err(|error| error.with_dispatch_phase(DispatchPhase::PostSend))
}

const RETARGET_READBACK_MISMATCH: &str =
    "the provider confirmed the base retarget but the read-back base does not match";
// A force-push between the head check and the write
// must never be silently confirmed as a successful retarget.
const RETARGET_HEAD_MOVED: &str =
    "the head moved during retarget: the read-back head no longer matches expected_head";
const CROSS_FORK_NATIVE_STACK: &str =
    "GitHub native stacks do not support a pull request sourced from a fork";
const NATIVE_STACK_READBACK_MISMATCH: &str =
    "the provider confirmed the native stack write but the read-back does not match";
const NATIVE_STACK_PAGE_LIMIT_EXCEEDED: &str =
    "the provider native stack list exceeded the observation page limit";
// Shared by GitLab's PUT-based retarget (crate::github::settle_retarget).
pub(crate) async fn settle_retarget(
    outcome: WriteOutcome<serde_json::Value>,
    verified: impl std::future::Future<Output = Result<ChangeRequest>>,
    expected_head: &str,
    target_branch: &str,
    number: u64,
    provider: &str,
) -> Result<WriteOutcome<ChangeRequest>> {
    let (_written, fault) = match outcome.into_parts() {
        Ok(parts) => parts,
        Err(uncertain) => return Ok(uncertain),
    };
    let Ok(verified) = verified.await else { return Ok(WriteOutcome::uncertain()) };
    match confirm_retarget(verified, expected_head, target_branch, number, fault, provider) {
        Ok(outcome) => Ok(outcome),
        Err(_) => Ok(WriteOutcome::uncertain()),
    }
}

fn confirm_retarget(
    verified: ChangeRequest,
    expected_head: &str,
    target_branch: &str,
    number: u64,
    fault: Option<String>,
    provider: &str,
) -> Result<WriteOutcome<ChangeRequest>> {
    if !verified.anchors_to(expected_head) {
        return Err(Error::Provider {
            provider: provider.to_string(),
            detail: format!(
                "{RETARGET_HEAD_MOVED}: change request {number} expected '{expected_head}', found '{}'",
                verified.head_oid
            ),
        });
    }
    if verified.target.ref_name != target_branch {
        return Err(Error::Provider {
            provider: provider.to_string(),
            detail: format!(
                "{RETARGET_READBACK_MISMATCH}: change request {number} expected '{target_branch}', found '{}'",
                verified.target.ref_name
            ),
        });
    }
    Ok(WriteOutcome::confirmed(verified, fault))
}

fn cross_fork_native_stack_rejected(number: u64) -> Error {
    Error::Provider {
        provider: ProviderKind::GitHub.label().to_string(),
        detail: format!("{CROSS_FORK_NATIVE_STACK}: pull request {number}"),
    }
}

fn positive(number: u64, field: &str) -> Result<String> {
    if number == 0 {
        return Err(wire::rejected(field));
    }
    Ok(number.to_string())
}

pub(crate) fn positive_stack_number(number: u64) -> Result<String> {
    positive(number, "stack number")
}

pub(crate) fn confirm_native_stack(
    verified: ProviderStack,
    expected_bottom_to_top: &[u64],
    fault: Option<String>,
    provider: &str,
) -> Result<WriteOutcome<ProviderStack>> {
    let actual = verified.pull_requests.iter().map(|item| item.number).collect::<Vec<_>>();
    if actual != expected_bottom_to_top {
        return Err(Error::Provider {
            provider: provider.to_string(),
            detail: format!(
                "{NATIVE_STACK_READBACK_MISMATCH}: expected {expected_bottom_to_top:?}, found {actual:?}"
            ),
        });
    }
    Ok(WriteOutcome::confirmed(verified, fault))
}

pub(crate) fn confirm_unstacked(
    verified: ProviderStack,
    removed: u64,
    fault: Option<String>,
    provider: &str,
) -> Result<WriteOutcome<ProviderStack>> {
    if verified.pull_requests.iter().any(|item| item.number == removed) {
        return Err(Error::Provider {
            provider: provider.to_string(),
            detail: format!(
                "{NATIVE_STACK_READBACK_MISMATCH}: pull request {removed} remains in stack {}",
                verified.number
            ),
        });
    }
    Ok(WriteOutcome::confirmed(verified, fault))
}

fn confirm_native_stack_member_at_top(
    verified: ProviderStack,
    expected_top: u64,
    fault: Option<String>,
    provider: &str,
) -> Result<WriteOutcome<ProviderStack>> {
    if verified.pull_requests.last().map(|item| item.number) != Some(expected_top) {
        return Err(Error::Provider {
            provider: provider.to_string(),
            detail: format!(
                "{NATIVE_STACK_READBACK_MISMATCH}: pull request {expected_top} is not at the stack top"
            ),
        });
    }
    Ok(WriteOutcome::confirmed(verified, fault))
}

fn native_stack_page_limit_exceeded() -> Error {
    Error::Provider {
        provider: ProviderKind::GitHub.label().to_string(),
        detail: NATIVE_STACK_PAGE_LIMIT_EXCEEDED.to_string(),
    }
}

pub fn parse_repository(value: &Value, instance: &ProviderInstance) -> Result<RepositorySummary> {
    let permissions = match wire::optional_object(value, "permissions")? {
        Some(value) => RepositoryPermissions {
            read: wire::flag(value, "pull")?,
            write: wire::flag(value, "push")?,
            review: wire::flag(value, "pull")?,
            administer: wire::flag(value, "admin")?,
        },
        None => RepositoryPermissions::default(),
    };
    let parent = wire::optional_object(value, "parent")?;
    let full_path = wire::text(value, "full_name")?;
    let locator = RepositoryLocator::parse(&full_path)?;
    let (owner, name) = locator.require_flat()?;
    Ok(RepositorySummary {
        remote_id: RemoteRepositoryId::from_number(wire::count(value, "id")?),
        full_path,
        default_branch: wire::optional_text(value, "default_branch")?,
        is_fork: wire::flag(value, "fork")?,
        upstream: parent
            .map(|value| wire::count(value, "id").map(RemoteRepositoryId::from_number))
            .transpose()?,
        upstream_full_path: parent.map(|value| wire::text(value, "full_name")).transpose()?,
        permissions,
        web_url: web_url_within(
            &wire::text(value, "html_url")?,
            instance.web_origin(),
            "html_url",
            &[owner, name],
        )?,
    })
}

pub fn parse_forge_repository(
    value: &Value,
    instance: &ProviderInstance,
) -> Result<ForgeRepositorySummary> {
    let (stars, pushed_at) = match instance.kind() {
        ProviderKind::GitHub | ProviderKind::GitLab => ("stargazers_count", "pushed_at"),
        ProviderKind::Forgejo => ("stars_count", "updated_at"),
    };
    let visibility = match wire::optional_text(value, "visibility")?.as_deref() {
        Some(PUBLIC_VISIBILITY) => ForgeVisibility::Public,
        Some(PRIVATE_VISIBILITY) => ForgeVisibility::Private,
        Some(INTERNAL_VISIBILITY) => ForgeVisibility::Internal,
        Some(_) => return Err(wire::rejected("visibility")),
        None if wire::flag(value, "private")? => ForgeVisibility::Private,
        None if wire::optional_flag(value, "internal")? == Some(true) => ForgeVisibility::Internal,
        None => ForgeVisibility::Public,
    };
    Ok(ForgeRepositorySummary {
        summary: parse_repository(value, instance)?,
        visibility,
        stars: wire::count(value, stars)?,
        pushed_at: Timestamp::optional_from_field(value, pushed_at)?
            .map(|timestamp| timestamp.as_str().to_owned()),
    })
}

pub(crate) fn carries_no_review(row: &Value) -> bool {
    matches!(row.get("state").and_then(Value::as_str), Some("" | REVIEW_REQUEST_ROW))
}

pub(crate) fn present_commit_oid(value: &Value, field: &str) -> Result<Option<String>> {
    if value.get(field).and_then(Value::as_str) == Some("") {
        Ok(None)
    } else {
        wire::optional_commit_oid(value, field)
    }
}

fn branch(value: &Value) -> Result<BranchAnchor> {
    let name = wire::text(value, "ref")?;
    let repository = wire::optional_object(value, "repo")?;
    Ok(BranchAnchor {
        repository_id: repository
            .map(|repo| wire::count(repo, "id").map(RemoteRepositoryId::from_number))
            .transpose()?,
        full_path: repository.map(|repo| wire::text(repo, "full_name")).transpose()?,
        ref_name: if is_pull_ref(&name) { name } else { wire::ref_name(&name, "ref")? },
        commit_oid: present_commit_oid(value, "sha")?,
    })
}

pub fn parse_change_request(
    value: &Value,
    instance: &ProviderInstance,
    repository_id: &RemoteRepositoryId,
) -> Result<ChangeRequest> {
    let source = branch(wire::object(value, "head")?)?;
    let target = branch(wire::object(value, "base")?)?;
    if target.repository_id.as_ref() != Some(repository_id) {
        return Err(wire::rejected("pull request repository"));
    }
    let head_oid = source.commit_oid.clone().ok_or_else(|| wire::rejected("head.sha"))?;
    let merged_at = Timestamp::optional_from_field(value, "merged_at")?;
    let merged = wire::optional_flag(value, "merged")? == Some(true) || merged_at.is_some();
    let target_path =
        target.full_path.as_deref().ok_or_else(|| wire::rejected("base.repo.full_name"))?;
    let target_locator = RepositoryLocator::parse(target_path)?;
    let (owner, name) = target_locator.require_flat()?;
    let number = wire::count(value, "number")?;
    let number_path = number.to_string();
    let state = match wire::text(value, "state")?.as_str() {
        "open" => ChangeRequestState::Open,
        "closed" if merged => ChangeRequestState::Merged,
        "closed" => ChangeRequestState::Closed,
        _ => return Err(wire::rejected("state")),
    };
    let mut display = parse_people(value, "user", "requested_reviewers", "login")?;
    let teams = parse_actor_display(
        value,
        "requested_teams",
        "slug",
        Some(PullRequestReviewerState::Requested),
    )?;
    if let Some(reviewers) = &mut display.reviewers {
        reviewers.extend(teams.into_iter().flatten().map(|team| PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::Team),
            ..team
        }));
    }
    Ok(ChangeRequest {
        display,
        id: wire::count(value, "id")?.to_string(),
        number,
        title: wire::text(value, "title")?,
        body: wire::prose(value, "body")?,
        state,
        draft: wire::optional_flag(value, "draft")? == Some(true),
        author: login_or_ghost(value, "user")?,
        from_fork: source.repository_id != target.repository_id,
        maintainers_can_edit: match wire::optional_flag(value, "maintainer_can_modify")? {
            Some(flag) => Some(flag),
            None => wire::optional_flag(value, "allow_maintainer_edit")?,
        },
        head_oid,
        base_oid: target.commit_oid.clone(),
        changed_files: wire::optional_count(value, "changed_files")?,
        commit_count: crate::pull_request_events::commit_count(wire::optional_count(
            value, "commits",
        )?)?,
        source,
        target,
        web_url: web_url_within(
            &wire::text(value, "html_url")?,
            instance.web_origin(),
            "html_url",
            &[owner, name, instance.kind().pull_request_segment(), &number_path],
        )?,
        created_at: Timestamp::from_field(value, "created_at")?,
        updated_at: Timestamp::from_field(value, "updated_at")?,
        native_stack: wire::optional_object(value, "stack")?
            .map(parse_native_stack_membership)
            .transpose()?,
    })
}

fn parse_native_stack_membership(value: &Value) -> Result<NativeStackMembership> {
    let base = wire::optional_object(value, "base")?;
    let id = wire::count(value, "id")?;
    let number = wire::count(value, "number")?;
    let size = wire::optional_count(value, "size")?;
    let position = wire::optional_count(value, "position")?;
    if id == 0
        || number == 0
        || size == Some(0)
        || position == Some(0)
        || matches!((size, position), (Some(size), Some(position)) if position > size)
    {
        return Err(wire::rejected("stack"));
    }
    Ok(NativeStackMembership {
        id,
        number,
        base_ref: base
            .map(|base| wire::optional_text(base, "ref"))
            .transpose()?
            .flatten()
            .map(|name| wire::ref_name(&name, "ref"))
            .transpose()?,
        base_oid: base.map(|base| wire::optional_commit_oid(base, "sha")).transpose()?.flatten(),
        size,
        position,
    })
}

// GitHub Stacks preview object; pull_requests[] is embedded.
pub fn parse_provider_stack(value: &Value) -> Result<ProviderStack> {
    let base = wire::object(value, "base")?;
    let items = wire::list(value, "pull_requests")?;
    if items.len() > MAX_NATIVE_STACK_PULL_REQUESTS {
        return Err(wire::rejected("pull_requests"));
    }
    let pull_requests =
        items.iter().map(parse_stack_pull_request_ref).collect::<Result<Vec<_>>>()?;
    let number = wire::count(value, "number")?;
    positive_stack_number(number)?;
    let stack = ProviderStack {
        number,
        base_ref: wire::ref_name_field(base, "ref")?,
        open: wire::flag(value, "open")?,
        pull_requests,
    };
    Ok(stack)
}

fn parse_stack_pull_request_ref(value: &Value) -> Result<StackPullRequestRef> {
    let head = wire::object(value, "head")?;
    let merged = Timestamp::optional_from_field(value, "merged_at")?.is_some();
    let state = match wire::text(value, "state")?.as_str() {
        "open" => StackPullRequestState::Open,
        "closed" if merged => StackPullRequestState::Merged,
        "closed" => StackPullRequestState::Closed,
        _ => return Err(wire::rejected("state")),
    };
    Ok(StackPullRequestRef {
        number: {
            let number = wire::count(value, "number")?;
            positive(number, "pull_requests.number")?;
            number
        },
        state,
        draft: wire::optional_flag(value, "draft")? == Some(true),
        head_ref: wire::ref_name_field(head, "ref")?,
        head_oid: wire::commit_oid_field(head, "sha")?,
    })
}

pub(crate) fn check_changed_file(value: &Value) -> Result<()> {
    parse_changed_file(value).map(|_| ())
}

pub fn parse_changed_file(value: &Value) -> Result<ChangedFile> {
    let kind = match wire::text(value, "status")?.as_str() {
        "added" => FileChangeKind::Added,
        "modified" | "changed" | "unchanged" => FileChangeKind::Modified,
        "removed" | "deleted" => FileChangeKind::Removed,
        "renamed" => FileChangeKind::Renamed,
        "copied" => FileChangeKind::Copied,
        _ => return Err(wire::rejected("status")),
    };
    let patch = wire::optional_patch(value, "patch")?;
    Ok(ChangedFile {
        path: wire::repository_relative_path_field(value, "filename")?,
        previous_path: wire::optional_repository_relative_path(value, "previous_filename")?,
        mode_change: None,
        kind,
        additions: Some(wire::count(value, "additions")?),
        deletions: Some(wire::count(value, "deletions")?),
        binary: None,
        patch,
        supplied_patch: None,
        blob_oid: wire::optional_commit_oid(value, "sha")?,
        patch_gap: (wire::optional_flag(value, crate::forgejo::FILE_TOO_LARGE_FIELD)?
            == Some(true))
        .then_some(shared_types::provider::ProviderPatchGap::ReadLimit),
    })
}

pub fn parse_review(value: &Value) -> Result<ReviewSummary> {
    let dismissed = wire::optional_flag(value, "dismissed")? == Some(true);
    let verdict = match wire::text(value, "state")?.as_str() {
        "APPROVED" | "CHANGES_REQUESTED" | "REQUEST_CHANGES" if dismissed => {
            ReviewVerdict::Dismissed
        }
        "APPROVED" => ReviewVerdict::Approved,
        "CHANGES_REQUESTED" | "REQUEST_CHANGES" => ReviewVerdict::ChangesRequested,
        "COMMENTED" | "COMMENT" => ReviewVerdict::Commented,
        "PENDING" => ReviewVerdict::Pending,
        "DISMISSED" => ReviewVerdict::Dismissed,
        _ => return Err(wire::rejected("review state")),
    };
    Ok(ReviewSummary {
        last_edited_at: None,
        id: wire::count(value, "id")?.to_string(),
        node_id: wire::optional_text(value, "node_id")?
            .map(|raw| crate::github_mutations::node_id(&raw, REVIEW_NODE_ID_FIELD))
            .transpose()?,
        author: login_or_ghost(value, "user")?,
        verdict,
        body: wire::prose(value, "body")?,
        commit_oid: present_commit_oid(value, "commit_id")?,
        submitted_at: Timestamp::optional_from_field(value, "submitted_at")?,
    })
}

fn github_actions_run_job(value: &Value) -> Result<Option<(String, String)>> {
    let Some(app) = value.get("app").filter(|app| !app.is_null()) else {
        return Ok(None);
    };
    if wire::text(app, "slug")? != GITHUB_ACTIONS_SLUG {
        return Ok(None);
    }
    let Some(details_url) = wire::optional_https_url(value, "details_url")? else {
        return Ok(None);
    };
    let url = reqwest::Url::parse(&details_url).map_err(|_| wire::rejected("details_url"))?;
    let segments: Vec<_> =
        url.path_segments().ok_or_else(|| wire::rejected("details_url"))?.collect();
    let (run, job) = match segments.as_slice() {
        [_, _, "actions", "runs", run, "job", job] | [_, _, "runs", run, "jobs", job] => (run, job),
        _ => return Ok(None),
    };
    let run_id = wire::positive_number_field(run, "run_id")?;
    let job_id = wire::positive_number_field(job, "job_id")?;
    Ok(Some((run_id, job_id)))
}

fn github_actions_job(value: &Value) -> Result<(Option<String>, Option<String>, Option<String>)> {
    let Some((run_id, job_id)) = github_actions_run_job(value)? else {
        return Ok((None, None, None));
    };
    let workflow = match wire::optional_ci_name(value, "workflow_name")? {
        Some(name) => Some(name),
        None => check_suite_app_name(value)?,
    };
    Ok((workflow, Some(run_id), Some(job_id)))
}

fn check_suite_app_name(value: &Value) -> Result<Option<String>> {
    for app in [value.get("check_suite").and_then(|suite| suite.get("app")), value.get("app")]
        .into_iter()
        .flatten()
    {
        if let Some(name) = wire::optional_ci_name(app, "name")? {
            return Ok(Some(name));
        }
        if let Some(slug) = wire::optional_ci_name(app, "slug")? {
            return Ok(Some(slug));
        }
    }
    Ok(None)
}

fn check_failure_excerpt(value: &Value) -> Result<Option<String>> {
    let Some(output) = value.get("output").filter(|output| !output.is_null()) else {
        return Ok(None);
    };
    let mut parts = Vec::new();
    for field in CHECK_OUTPUT_FIELDS {
        parts.extend(wire::optional_raw(output, field)?);
    }
    Ok(failure_excerpt(&parts.join(FAILURE_EXCERPT_SEPARATOR)))
}

pub fn parse_check(value: &Value, expected_head: &str) -> Result<CheckRun> {
    let head_oid = wire::commit_oid_field(value, "head_sha")?;
    if head_oid != expected_head {
        return Err(wire::rejected("check head_sha"));
    }
    let status = match wire::text(value, "status")?.as_str() {
        "queued" | "requested" | "waiting" | "pending" => CheckStatus::Queued,
        "in_progress" => CheckStatus::Running,
        "completed" => CheckStatus::Completed,
        _ => return Err(wire::rejected("check status")),
    };
    let conclusion = wire::optional_text(value, "conclusion")?
        .map(|state| match state.as_str() {
            "success" => Ok(CheckConclusion::Success),
            "failure" => Ok(CheckConclusion::Failure),
            "cancelled" => Ok(CheckConclusion::Cancelled),
            "skipped" => Ok(CheckConclusion::Skipped),
            "timed_out" => Ok(CheckConclusion::TimedOut),
            "action_required" => Ok(CheckConclusion::ActionRequired),
            "neutral" => Ok(CheckConclusion::Neutral),
            "stale" => Ok(CheckConclusion::Stale),
            _ => Err(wire::rejected("check conclusion")),
        })
        .transpose()?;
    let (workflow, run_id, job_id) = github_actions_job(value)?;
    let failure_excerpt = match conclusion {
        Some(CheckConclusion::Failure | CheckConclusion::TimedOut) => check_failure_excerpt(value)?,
        _ => None,
    };
    Ok(CheckRun {
        id: wire::count(value, "id")?.to_string(),
        name: wire::text(value, "name")?,
        workflow,
        job_id,
        status,
        conclusion,
        head_oid,
        web_url: wire::optional_https_url(value, "html_url")?,
        started_at: Timestamp::optional_from_field(value, "started_at")?,
        completed_at: Timestamp::optional_from_field(value, "completed_at")?,
        run_id,
        run_number: None,
        attempt: None,
        failure_excerpt,
    })
}

pub fn parse_status(value: &Value, head_oid: &str) -> Result<CheckRun> {
    let state = match wire::text(value, "state")?.as_str() {
        "pending" => (CheckStatus::Queued, None),
        "success" => (CheckStatus::Completed, Some(CheckConclusion::Success)),
        "error" | "failure" => (CheckStatus::Completed, Some(CheckConclusion::Failure)),
        _ => return Err(wire::rejected("commit status")),
    };
    status_check(value, state, wire::optional_https_url(value, "target_url")?, head_oid)
}

pub(crate) fn status_check(
    value: &Value,
    (status, conclusion): (CheckStatus, Option<CheckConclusion>),
    web_url: Option<String>,
    head_oid: &str,
) -> Result<CheckRun> {
    Ok(CheckRun {
        id: wire::count(value, "id")?.to_string(),
        name: wire::text(value, "context")?,
        workflow: None,
        job_id: None,
        status,
        conclusion,
        head_oid: wire::commit_oid(head_oid, "head_oid")?,
        web_url,
        started_at: Timestamp::optional_from_field(value, "created_at")?,
        completed_at: Timestamp::optional_from_field(value, "updated_at")?,
        run_id: None,
        run_number: None,
        attempt: None,
        failure_excerpt: None,
    })
}

fn unavailable_teams(reason: PrTeamMembershipUnavailableReason) -> ViewerTeamsOutcome {
    ViewerTeamsOutcome::Unavailable(reason)
}

pub fn parse_viewer_team(value: &Value) -> Result<ViewerTeam> {
    let organization = wire::object(value, "organization")?;
    ViewerTeam::new(&wire::text(organization, "login")?, &wire::text(value, "slug")?)
}

pub(crate) fn page_query() -> Vec<(&'static str, String)> {
    vec![("per_page", DEFAULT_PAGE_SIZE.to_string())]
}
pub(crate) fn borrow_path(path: &[String]) -> Vec<&str> {
    path.iter().map(String::as_str).collect()
}
pub(crate) fn positive_number(number: u64) -> Result<String> {
    positive(number, "change request number")
}
pub(crate) fn map_page<T>(
    page: Page<Value>,
    parse: impl Fn(&Value) -> Result<T>,
) -> Result<Page<T>> {
    Ok(Page {
        items: page.items.iter().map(parse).collect::<Result<Vec<_>>>()?,
        next: page.next,
        rate_limit: page.rate_limit,
        visited_pages: page.visited_pages,
    })
}
pub(crate) fn map_write<D, T>(
    outcome: WriteOutcome<D>,
    parse: impl FnOnce(&D) -> Result<T>,
) -> Result<WriteOutcome<T>> {
    match outcome {
        WriteOutcome::Confirmed(value) => match parse(&value) {
            Ok(value) => Ok(WriteOutcome::Confirmed(value)),
            Err(error) => {
                Ok(WriteOutcome::Uncertain { detail: format!("{UNCERTAIN_WRITE}: {error}") })
            }
        },
        WriteOutcome::ConfirmedWithFault { value, fault } => match parse(&value) {
            Ok(value) => Ok(WriteOutcome::ConfirmedWithFault { value, fault }),
            Err(error) => {
                Ok(WriteOutcome::Uncertain { detail: format!("{UNCERTAIN_WRITE}: {error}") })
            }
        },
        WriteOutcome::Uncertain { detail } => Ok(WriteOutcome::Uncertain { detail }),
    }
}

pub(crate) const GHOST_LOGIN: &str = "ghost";
const DIFF_SIDE_LEFT: &str = "LEFT";
const DIFF_SIDE_RIGHT: &str = "RIGHT";

pub(crate) fn login_or_ghost(value: &Value, field: &str) -> Result<String> {
    match wire::optional_object(value, field)? {
        Some(account) => wire::text(account, "login"),
        None => Ok(GHOST_LOGIN.to_owned()),
    }
}
