use std::collections::BTreeSet;

use futures_util::future::join_all;
use providers::contract::{dto as domain, identity};
use providers::transport::pagination::PageCursor;
use shared_errors::{Error, PROVIDER_NOT_FOUND_STATUS};
use shared_types::provider::ProviderRepository;
use shared_types::repository_insights::{CI_INSIGHT_MAX_ATTEMPTS, CI_STATUS_ATTEMPT_PREFIX};
use shared_types::{
    CiCheckAttempt, CiInsightDiagnostic, CiInsights, CiInsightsReport, CiInsightsUnavailableReason,
};

use crate::provider_adapter::{Adapter, source_repository};
use crate::provider_commands::resolve_provider_review_read_target;
use crate::provider_service::ProviderService;

const MAX_CHECK_PAGES: usize = 5;
const MAX_HISTORY_PAGES: usize = 10;
const MAX_HISTORY_HEADS: usize = 10;
const MAX_PIPELINES: usize = 5;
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
    read_target: Option<&ProviderRepository>,
) -> Result<CiInsights, Error> {
    if repository_missing(service, repository).await? {
        return Ok(unavailable(CiInsightsUnavailableReason::RepositoryUnavailable));
    }
    if let Some(target) = read_target
        && target.remote_id != repository.remote_id
        && repository_missing(service, target).await?
    {
        return Ok(unavailable(CiInsightsUnavailableReason::RepositoryUnavailable));
    }
    Ok(unavailable(CiInsightsUnavailableReason::HistoryIncomplete))
}

fn source_target(
    adapter: &Adapter,
    identity: &identity::RepositoryIdentity,
    request: &domain::ChangeRequest,
    repository: &ProviderRepository,
) -> Result<ProviderRepository, Error> {
    if !request.from_fork || !matches!(adapter, Adapter::GitHub(_)) {
        return Ok(repository.clone());
    }
    let source = source_repository(adapter.scope(), identity, request)?;
    Ok(ProviderRepository {
        connection_id: repository.connection_id.clone(),
        remote_id: source.remote_id().as_str().to_owned(),
        full_path: source.locator().full_path(),
        web_url: String::new(),
        can_write: false,
    })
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
    let statuses = match adapter {
        Adapter::GitHub(github) => {
            let source = source_repository(github.scope(), repository, request)?;
            status_attempts(adapter, &source, &request.head_oid).await?
        }
        Adapter::GitLab(_) | Adapter::Forgejo(_) => {
            status_attempts(adapter, repository, &request.head_oid).await?
        }
    };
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
            return classify_missing_read(service, &repository, None).await;
        }
        Err(error) => return Err(error),
    };
    let branch = request.source.branch_name().filter(|name| !name.is_empty());
    let Some(branch) = branch.filter(|_| request.number == number).map(str::to_owned) else {
        return Err(Error::Validation { reason: INVALID_REQUEST.to_owned() });
    };
    let concrete = service.connection(&repository.connection_id).await?;
    let heads = match commit_heads(&concrete.adapter, &identity, number, &request.head_oid).await {
        Ok(heads) => heads,
        Err(CiInsightReadFailure::Unavailable(reason)) => return Ok(unavailable(reason)),
        Err(CiInsightReadFailure::Error(Error::ProviderResponse {
            status_code: PROVIDER_NOT_FOUND_STATUS,
            ..
        })) => return classify_missing_read(service, &repository, None).await,
        Err(CiInsightReadFailure::Error(error)) => return Err(error),
    };
    let repository_id = format!(
        "{}:{}{}",
        repository.connection_id.len(),
        repository.connection_id,
        repository.remote_id
    );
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
            })) => {
                let target = source_target(&concrete.adapter, &identity, &request, &repository)?;
                return classify_missing_read(service, &repository, Some(&target)).await;
            }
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

async fn commit_heads(
    adapter: &Adapter,
    repository: &identity::RepositoryIdentity,
    number: u64,
    current_head: &str,
) -> Result<Vec<String>, CiInsightReadFailure> {
    let mut heads = Vec::new();
    let mut cursor = PageCursor::First;
    let mut complete = false;
    for _ in 0..MAX_HISTORY_PAGES {
        let page = adapter.change_request_commit_oids(repository, number, cursor).await?;
        let next = page.cursor();
        heads.extend(page.items);
        match next {
            Some(next) => cursor = next,
            None => {
                complete = true;
                break;
            }
        }
    }
    if !complete {
        return Err(CiInsightReadFailure::Unavailable(
            CiInsightsUnavailableReason::HistoryIncomplete,
        ));
    }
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
    let source = source_repository(adapter.scope(), repository, request)?;
    let mut attempts = Vec::new();
    let mut diagnostics = Vec::new();
    let mut cursor = PageCursor::First;
    let mut complete = false;
    for _ in 0..MAX_CHECK_PAGES {
        let response = adapter.check_run_attempts(&source, &request.head_oid, cursor).await?;
        diagnostics.extend(
            response
                .errors
                .into_iter()
                .map(|(run_id, error)| CiInsightDiagnostic { run_id, message: error.to_string() }),
        );
        let page = response.page;
        let next = page.cursor();
        if attempts.len() + page.items.len() > CI_INSIGHT_MAX_ATTEMPTS {
            return Err(CiInsightReadFailure::Unavailable(
                CiInsightsUnavailableReason::HistoryIncomplete,
            ));
        }
        attempts.extend(page.items.into_iter().map(attempt));
        match next {
            Some(next) => cursor = next,
            None => {
                complete = true;
                break;
            }
        }
    }
    if !complete {
        return Err(CiInsightReadFailure::Unavailable(
            CiInsightsUnavailableReason::HistoryIncomplete,
        ));
    }
    Ok(HeadAttempts { attempts, diagnostics })
}

async fn gitlab_attempts(
    adapter: &providers::gitlab::GitlabAdapter,
    repository: &identity::RepositoryIdentity,
    request: &domain::ChangeRequest,
) -> Result<Vec<CiCheckAttempt>, CiInsightReadFailure> {
    let mut pipelines = Vec::new();
    let mut cursor = PageCursor::First;
    let mut complete = false;
    for _ in 0..MAX_CHECK_PAGES {
        let response = if request.from_fork {
            adapter
                .merge_request_pipelines(repository, request.number, &request.head_oid, cursor)
                .await
        } else {
            adapter.pipelines(repository, &request.head_oid, cursor).await
        };
        let page = response?;
        let next = page.cursor();
        pipelines.extend(page.items);
        if pipelines.len() > MAX_PIPELINES {
            return Err(CiInsightReadFailure::Unavailable(
                CiInsightsUnavailableReason::HistoryIncomplete,
            ));
        }
        match next {
            Some(next) => cursor = next,
            None => {
                complete = true;
                break;
            }
        }
    }
    if !complete {
        return Err(CiInsightReadFailure::Unavailable(
            CiInsightsUnavailableReason::HistoryIncomplete,
        ));
    }
    let mut attempts = Vec::new();
    for pipeline in pipelines {
        let pipeline_id = pipeline
            .id
            .parse::<u64>()
            .map_err(|_| Error::Validation { reason: INVALID_PIPELINE_ID.to_owned() })?;
        let mut jobs = Vec::new();
        let mut cursor = PageCursor::First;
        let mut complete = false;
        for _ in 0..MAX_CHECK_PAGES {
            let page =
                adapter.job_attempts(repository, pipeline_id, &request.head_oid, cursor).await?;
            let next = page.cursor();
            if attempts.len() + jobs.len() + page.items.len() > CI_INSIGHT_MAX_ATTEMPTS {
                return Err(CiInsightReadFailure::Unavailable(
                    CiInsightsUnavailableReason::HistoryIncomplete,
                ));
            }
            jobs.extend(page.items);
            match next {
                Some(next) => cursor = next,
                None => {
                    complete = true;
                    break;
                }
            }
        }
        if !complete {
            return Err(CiInsightReadFailure::Unavailable(
                CiInsightsUnavailableReason::HistoryIncomplete,
            ));
        }
        providers::gitlab::number_job_attempts(&mut jobs)?;
        attempts.extend(jobs.into_iter().map(attempt));
    }
    Ok(attempts)
}
