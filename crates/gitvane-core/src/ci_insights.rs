use std::collections::BTreeSet;
use std::future::Future;

use futures_util::future::join_all;
use providers::contract::{dto as domain, identity};
use providers::transport::conditional::ConditionalFetch;
use providers::transport::pagination::{Page, PageCursor};
use shared_errors::{Error, PROVIDER_NOT_FOUND_STATUS};
use shared_types::ci_runs::{CiRun, CiRunFilter, CiRunState};
use shared_types::provider::ProviderRepository;
use shared_types::repository_insights::{CI_INSIGHT_MAX_ATTEMPTS, CI_STATUS_ATTEMPT_PREFIX};
use shared_types::{
    CiCheckAttempt, CiInsightDiagnostic, CiInsights, CiInsightsReport, CiInsightsUnavailableReason,
};

use crate::ci_runs::open_ci_session;
use crate::provider_adapter::Adapter;
use crate::provider_commands::resolve_provider_review_read_target;
use crate::provider_service::ProviderService;

const MAX_CHECK_PAGES: usize = 5;
const MAX_HISTORY_PAGES: usize = 10;
const MAX_HISTORY_HEADS: usize = 10;
const MAX_PIPELINES: usize = 5;
const MAX_BRANCH_RUN_PAGES: usize = 2;
const BRANCH_SCOPE_NUMBER: u64 = 0;
const INVALID_REQUEST: &str = "CI insight pull request response is invalid";
const INVALID_PIPELINE_ID: &str = "CI insight pipeline identifier is invalid";

#[derive(Debug)]
pub enum CiInsightReadFailure {
    Unavailable(CiInsightsUnavailableReason),
    Error(Error),
}

pub struct HeadAttempts {
    pub attempts: Vec<CiCheckAttempt>,
    pub diagnostics: Vec<CiInsightDiagnostic>,
}

impl From<Error> for CiInsightReadFailure {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

fn unavailable(reason: CiInsightsUnavailableReason) -> CiInsights {
    CiInsights::Unavailable { reason }
}

async fn repository_missing(
    service: &ProviderService,
    repository: &ProviderRepository,
) -> Result<bool, Error> {
    match resolve_provider_review_read_target(service, repository).await {
        Ok(_) => Ok(false),
        Err(Error::ProviderResponse { status_code: PROVIDER_NOT_FOUND_STATUS, .. }) => Ok(true),
        Err(error) => Err(error),
    }
}

async fn classify_missing_read(
    service: &ProviderService,
    repository: &ProviderRepository,
) -> Result<CiInsights, Error> {
    if repository_missing(service, repository).await? {
        return Ok(unavailable(CiInsightsUnavailableReason::RepositoryUnavailable));
    }
    Ok(unavailable(CiInsightsUnavailableReason::HistoryIncomplete))
}

fn attempt(check: domain::CheckRun) -> CiCheckAttempt {
    CiCheckAttempt {
        id: check.id,
        name: check.name,
        head_oid: check.head_oid,
        conclusion: check.conclusion.map(|value| format!("{value:?}").to_ascii_lowercase()),
        started_at_seconds: check.started_at.map(|value| value.epoch_seconds()),
        completed_at_seconds: check.completed_at.map(|value| value.epoch_seconds()),
        attempt: check.attempt,
        workflow: check.workflow,
    }
}

fn status_attempt(check: domain::CheckRun) -> CiCheckAttempt {
    let mut converted = attempt(check);
    converted.id.insert_str(0, CI_STATUS_ATTEMPT_PREFIX);
    converted
}

async fn status_attempts(
    adapter: &Adapter,
    repository: &identity::RepositoryIdentity,
    head_oid: &str,
) -> Result<Vec<CiCheckAttempt>, CiInsightReadFailure> {
    let mut attempts = Vec::new();
    let mut cursor = PageCursor::First;
    for _ in 0..MAX_CHECK_PAGES {
        let page = match adapter {
            Adapter::GitHub(adapter) => adapter.commit_statuses(repository, head_oid, cursor).await,
            Adapter::GitLab(adapter) => adapter.commit_statuses(repository, head_oid, cursor).await,
            Adapter::Forgejo(adapter) => {
                adapter.rest().commit_statuses(repository, head_oid, cursor).await
            }
        }?;
        if attempts.len() + page.items.len() > CI_INSIGHT_MAX_ATTEMPTS {
            return Err(CiInsightReadFailure::Unavailable(
                CiInsightsUnavailableReason::HistoryIncomplete,
            ));
        }
        let next = page.cursor();
        attempts.extend(page.items.into_iter().map(status_attempt));
        match next {
            Some(next) => cursor = next,
            None => return Ok(attempts),
        }
    }
    Err(CiInsightReadFailure::Unavailable(CiInsightsUnavailableReason::HistoryIncomplete))
}

pub async fn head_attempts(
    adapter: &Adapter,
    repository: &identity::RepositoryIdentity,
    request: &domain::ChangeRequest,
) -> Result<HeadAttempts, CiInsightReadFailure> {
    let HeadAttempts { mut attempts, diagnostics } = match adapter {
        Adapter::GitHub(adapter) => github_attempts(adapter, repository, request).await?,
        Adapter::GitLab(adapter) => HeadAttempts {
            attempts: gitlab_attempts(adapter, repository, request).await?,
            diagnostics: Vec::new(),
        },
        Adapter::Forgejo(_) => HeadAttempts { attempts: Vec::new(), diagnostics: Vec::new() },
    };
    let statuses = status_attempts(adapter, repository, &request.head_oid).await?;
    if attempts.len() + statuses.len() > CI_INSIGHT_MAX_ATTEMPTS {
        return Err(CiInsightReadFailure::Unavailable(
            CiInsightsUnavailableReason::HistoryIncomplete,
        ));
    }
    attempts.extend(statuses);
    Ok(HeadAttempts { attempts, diagnostics })
}

pub async fn collect(
    service: &ProviderService,
    cache: &store::StoreHandle,
    repository: ProviderRepository,
    number: u64,
) -> Result<CiInsights, Error> {
    let (connection, identity) =
        match resolve_provider_review_read_target(service, &repository).await {
            Ok(target) => target,
            Err(Error::ProviderResponse { status_code: PROVIDER_NOT_FOUND_STATUS, .. }) => {
                return Ok(unavailable(CiInsightsUnavailableReason::RepositoryUnavailable));
            }
            Err(error) => return Err(error),
        };
    let request = match connection.request(&identity, number).await {
        Ok(request) => request,
        Err(Error::ProviderResponse { status_code: PROVIDER_NOT_FOUND_STATUS, .. }) => {
            return classify_missing_read(service, &repository).await;
        }
        Err(error) => return Err(error),
    };
    if request.number != number || request.source.ref_name.is_empty() {
        return Err(Error::Validation { reason: INVALID_REQUEST.to_owned() });
    }
    let branch = request.source.ref_name.clone();
    let concrete = service.connection(&repository.connection_id).await?;
    let heads = match commit_heads(&concrete.adapter, &identity, number, &request.head_oid).await {
        Ok(heads) => heads,
        Err(CiInsightReadFailure::Unavailable(reason)) => return Ok(unavailable(reason)),
        Err(CiInsightReadFailure::Error(Error::ProviderResponse {
            status_code: PROVIDER_NOT_FOUND_STATUS,
            ..
        })) => return classify_missing_read(service, &repository).await,
        Err(CiInsightReadFailure::Error(error)) => return Err(error),
    };
    let repository_id = repository_scope_id(&repository);
    let mut attempts = store::get_ci_check_attempts(cache, &repository_id, &branch, number)?;
    let settled_key = |head_oid: &str| format!("{repository_id}#{number}@{head_oid}");
    let mut unread = Vec::new();
    for head_oid in &heads {
        let stored = attempts.iter().filter(|known| known.head_oid == *head_oid).count();
        let settled = service.settled_checks(&settled_key(head_oid)).await;
        if *head_oid == request.head_oid || settled.is_none_or(|checks| stored < checks) {
            unread.push(head_oid.clone());
        }
    }
    attempts.retain(|known| heads.contains(&known.head_oid) && !unread.contains(&known.head_oid));
    let mut diagnostics = Vec::new();
    let mut clean = Vec::new();
    let reads = join_all(unread.iter().map(|head_oid| {
        let mut selected = request.clone();
        selected.head_oid = head_oid.clone();
        let (adapter, identity) = (&concrete.adapter, &identity);
        async move { head_attempts(adapter, identity, &selected).await }
    }))
    .await;
    for (head_oid, read) in unread.iter().zip(reads) {
        let mut collected = match read {
            Ok(collected) => collected,
            Err(CiInsightReadFailure::Unavailable(reason)) => return Ok(unavailable(reason)),
            Err(CiInsightReadFailure::Error(Error::ProviderResponse {
                status_code: PROVIDER_NOT_FOUND_STATUS,
                ..
            })) => return classify_missing_read(service, &repository).await,
            Err(CiInsightReadFailure::Error(error)) => return Err(error),
        };
        if attempts.len() + collected.attempts.len() > CI_INSIGHT_MAX_ATTEMPTS {
            return Ok(unavailable(CiInsightsUnavailableReason::HistoryIncomplete));
        }
        if *head_oid != request.head_oid
            && collected.diagnostics.is_empty()
            && collected.attempts.iter().all(|attempt| attempt.conclusion.is_some())
        {
            clean.push((settled_key(head_oid), collected.attempts.len()));
        }
        attempts.append(&mut collected.attempts);
        diagnostics.append(&mut collected.diagnostics);
    }
    let insights = workspace_runtime::ci_insights::observe(
        cache,
        &repository_id,
        &branch,
        number,
        &heads,
        &attempts,
    )?;
    for (head, checks) in clean {
        service.note_settled_checks(&head, checks).await;
    }
    Ok(match insights {
        CiInsights::Ready(report) => CiInsights::Ready(CiInsightsReport { diagnostics, ..report }),
        unavailable => unavailable,
    })
}

fn run_conclusion(run: &CiRun) -> Option<String> {
    run.finished_at?;
    matches!(
        run.state,
        CiRunState::Success | CiRunState::Failure | CiRunState::Cancelled | CiRunState::Skipped
    )
    .then(|| run.state.label().to_owned())
}

fn branch_attempts(runs: Vec<CiRun>) -> (Vec<String>, Vec<CiCheckAttempt>) {
    let mut heads: Vec<String> = Vec::new();
    let mut attempts = Vec::new();
    for run in runs {
        if !heads.contains(&run.head_oid) {
            if heads.len() == MAX_HISTORY_HEADS {
                continue;
            }
            heads.push(run.head_oid.clone());
        }
        attempts.push(CiCheckAttempt {
            conclusion: run_conclusion(&run),
            id: run.id,
            workflow: Some(run.name.clone()),
            name: run.name,
            head_oid: run.head_oid,
            started_at_seconds: run.started_at,
            completed_at_seconds: run.finished_at,
            attempt: run.attempt,
        });
    }
    (heads, attempts)
}

pub async fn collect_branch(
    service: &ProviderService,
    cache: &store::StoreHandle,
    repository: ProviderRepository,
    branch: &str,
) -> Result<CiInsights, Error> {
    let session = match open_ci_session(service, &repository).await {
        Ok(session) => session,
        Err(Error::ProviderResponse { status_code: PROVIDER_NOT_FOUND_STATUS, .. }) => {
            return Ok(unavailable(CiInsightsUnavailableReason::RepositoryUnavailable));
        }
        Err(error) => return Err(error),
    };
    let filter = CiRunFilter { branch: Some(branch.to_owned()), ..CiRunFilter::default() };
    let mut runs = Vec::new();
    let mut page = Some(1);
    for _ in 0..MAX_BRANCH_RUN_PAGES {
        let Some(number) = page else { break };
        let ConditionalFetch::Fresh { value, .. } = session.runs(&filter, number, None).await?
        else {
            return Err(Error::Validation { reason: INVALID_REQUEST.to_owned() });
        };
        runs.extend(value.runs);
        page = value.next_page;
    }
    let (heads, attempts) = branch_attempts(runs);
    let repository_id = repository_scope_id(&repository);
    workspace_runtime::ci_insights::observe(
        cache,
        &repository_id,
        branch,
        BRANCH_SCOPE_NUMBER,
        &heads,
        &attempts,
    )
}

fn repository_scope_id(repository: &ProviderRepository) -> String {
    format!(
        "{}:{}{}",
        repository.connection_id.len(),
        repository.connection_id,
        repository.remote_id
    )
}

async fn read_pages<T, R, Fut>(
    limit: usize,
    capacity: Option<usize>,
    mut fetch: impl FnMut(PageCursor) -> Fut,
    mut unpack: impl FnMut(R) -> Page<T>,
) -> Result<Vec<T>, CiInsightReadFailure>
where
    Fut: Future<Output = Result<R, Error>>,
{
    let mut items = Vec::new();
    let mut cursor = PageCursor::First;
    for _ in 0..limit {
        let page = unpack(fetch(cursor).await?);
        let next = page.cursor();
        if capacity.is_some_and(|capacity| items.len() + page.items.len() > capacity) {
            break;
        }
        items.extend(page.items);
        match next {
            Some(next) => cursor = next,
            None => return Ok(items),
        }
    }
    Err(CiInsightReadFailure::Unavailable(CiInsightsUnavailableReason::HistoryIncomplete))
}

async fn commit_heads(
    adapter: &Adapter,
    repository: &identity::RepositoryIdentity,
    number: u64,
    current_head: &str,
) -> Result<Vec<String>, CiInsightReadFailure> {
    let mut heads = read_pages(
        MAX_HISTORY_PAGES,
        None,
        |cursor| adapter.change_request_commit_oids(repository, number, cursor),
        |page| page,
    )
    .await?;
    let mut seen = BTreeSet::new();
    heads.retain(|head| seen.insert(head.clone()));
    let Some(current) = heads.iter().position(|head| head == current_head) else {
        return Err(CiInsightReadFailure::Unavailable(
            CiInsightsUnavailableReason::HistoryIncomplete,
        ));
    };
    if heads.len() > MAX_HISTORY_HEADS {
        let start = if current == 0 { 0 } else { current.saturating_sub(MAX_HISTORY_HEADS - 1) };
        let end = (start + MAX_HISTORY_HEADS).min(heads.len());
        heads = heads[start..end].to_vec();
    }
    Ok(heads)
}

async fn github_attempts(
    adapter: &providers::github::GithubAdapter,
    repository: &identity::RepositoryIdentity,
    request: &domain::ChangeRequest,
) -> Result<HeadAttempts, CiInsightReadFailure> {
    let mut diagnostics = Vec::new();
    let checks =
        read_pages(
            MAX_CHECK_PAGES,
            Some(CI_INSIGHT_MAX_ATTEMPTS),
            |cursor| adapter.check_run_attempts(repository, &request.head_oid, cursor),
            |response| {
                diagnostics.extend(response.errors.into_iter().map(|(run_id, error)| {
                    CiInsightDiagnostic { run_id, message: error.to_string() }
                }));
                response.page
            },
        )
        .await?;
    let attempts = checks.into_iter().map(attempt).collect();
    Ok(HeadAttempts { attempts, diagnostics })
}

async fn gitlab_attempts(
    adapter: &providers::gitlab::GitlabAdapter,
    repository: &identity::RepositoryIdentity,
    request: &domain::ChangeRequest,
) -> Result<Vec<CiCheckAttempt>, CiInsightReadFailure> {
    let pipelines = read_pages(
        MAX_CHECK_PAGES,
        Some(MAX_PIPELINES),
        |cursor| async move {
            if request.from_fork {
                adapter
                    .merge_request_pipelines(repository, request.number, &request.head_oid, cursor)
                    .await
                    .map(|read| read.page)
            } else {
                adapter.pipelines(repository, &request.head_oid, cursor).await
            }
        },
        |page| page,
    )
    .await?;
    let mut attempts = Vec::new();
    for pipeline in pipelines {
        let pipeline_id = pipeline
            .id
            .parse::<u64>()
            .map_err(|_| Error::Validation { reason: INVALID_PIPELINE_ID.to_owned() })?;
        let mut jobs = read_pages(
            MAX_CHECK_PAGES,
            Some(CI_INSIGHT_MAX_ATTEMPTS - attempts.len()),
            |cursor| adapter.job_attempts(repository, pipeline_id, &request.head_oid, cursor),
            |page| page,
        )
        .await?;
        providers::gitlab::number_job_attempts(&mut jobs)?;
        attempts.extend(jobs.into_iter().map(attempt));
    }
    Ok(attempts)
}
