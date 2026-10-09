use std::collections::BTreeSet;

use providers::contract::{dto as domain, identity};
use providers::transport::pagination::PageCursor;
use shared_types::provider::ProviderRepository;
use shared_types::repository_insights::CI_INSIGHT_MAX_ATTEMPTS;
use shared_types::{CiCheckAttempt, CiInsights, CiInsightsUnavailableReason};

use crate::provider_adapter::{Adapter, source_repository};
use crate::provider_commands::resolve_provider_review_read_target;
use crate::provider_service::ProviderService;

const MAX_CHECK_PAGES: usize = 5;
const MAX_HISTORY_PAGES: usize = 10;
const MAX_HISTORY_HEADS: usize = 10;
const MAX_PIPELINES: usize = 5;
const STATUS_ATTEMPT_PREFIX: &str = "status:";

fn unavailable(reason: CiInsightsUnavailableReason) -> CiInsights {
    CiInsights::Unavailable { reason }
}

fn attempt(check: domain::CheckRun) -> CiCheckAttempt {
    CiCheckAttempt {
        id: check.id,
        name: check.name,
        head_oid: check.head_oid,
        conclusion: check.conclusion.map(|value| format!("{value:?}").to_ascii_lowercase()),
        started_at_seconds: check.started_at.map(|value| value.epoch_seconds()),
        completed_at_seconds: check.completed_at.map(|value| value.epoch_seconds()),
    }
}

fn status_attempt(check: domain::CheckRun) -> CiCheckAttempt {
    let mut converted = attempt(check);
    converted.id.insert_str(0, STATUS_ATTEMPT_PREFIX);
    converted
}

async fn status_attempts(
    adapter: &Adapter,
    repository: &identity::RepositoryIdentity,
    head_oid: &str,
) -> Result<Vec<CiCheckAttempt>, CiInsightsUnavailableReason> {
    let mut attempts = Vec::new();
    let mut cursor = PageCursor::First;
    for _ in 0..MAX_CHECK_PAGES {
        let page = match adapter {
            Adapter::GitHub(adapter) => adapter.commit_statuses(repository, head_oid, cursor).await,
            Adapter::GitLab(adapter) => adapter.commit_statuses(repository, head_oid, cursor).await,
        }
        .map_err(|_| CiInsightsUnavailableReason::ProviderUnavailable)?;
        if attempts.len() + page.items.len() > CI_INSIGHT_MAX_ATTEMPTS {
            return Err(CiInsightsUnavailableReason::HistoryIncomplete);
        }
        let next = page.cursor();
        attempts.extend(page.items.into_iter().map(status_attempt));
        match next {
            Some(next) => cursor = next,
            None => return Ok(attempts),
        }
    }
    Err(CiInsightsUnavailableReason::HistoryIncomplete)
}

pub async fn head_attempts(
    adapter: &Adapter,
    repository: &identity::RepositoryIdentity,
    request: &domain::ChangeRequest,
) -> Result<Vec<CiCheckAttempt>, CiInsightsUnavailableReason> {
    let mut attempts = match adapter {
        Adapter::GitHub(adapter) => github_attempts(adapter, repository, request).await?,
        Adapter::GitLab(adapter) => gitlab_attempts(adapter, repository, request).await?,
    };
    let statuses = match adapter {
        Adapter::GitHub(github) => {
            let source = source_repository(github.scope(), repository, request)
                .map_err(|_| CiInsightsUnavailableReason::ProviderUnavailable)?;
            status_attempts(adapter, &source, &request.head_oid).await?
        }
        Adapter::GitLab(_) => status_attempts(adapter, repository, &request.head_oid).await?,
    };
    if attempts.len() + statuses.len() > CI_INSIGHT_MAX_ATTEMPTS {
        return Err(CiInsightsUnavailableReason::HistoryIncomplete);
    }
    attempts.extend(statuses);
    Ok(attempts)
}

pub async fn collect(
    service: &ProviderService,
    cache: &store::StoreHandle,
    repository: ProviderRepository,
    number: u64,
) -> CiInsights {
    let Ok((connection, identity)) =
        resolve_provider_review_read_target(service, &repository).await
    else {
        return unavailable(CiInsightsUnavailableReason::ProviderUnavailable);
    };
    let Ok(request) = connection.request(&identity, number).await else {
        return unavailable(CiInsightsUnavailableReason::ProviderUnavailable);
    };
    if request.number != number || request.source.ref_name.is_empty() {
        return unavailable(CiInsightsUnavailableReason::ProviderUnavailable);
    }
    let branch = request.source.ref_name.clone();
    let Ok(concrete) = service.connection(&repository.connection_id).await else {
        return unavailable(CiInsightsUnavailableReason::ProviderUnavailable);
    };
    let heads = match commit_heads(&concrete.adapter, &identity, number, &request.head_oid).await {
        Ok(heads) => heads,
        Err(reason) => return unavailable(reason),
    };
    let mut attempts = Vec::new();
    for head_oid in &heads {
        let mut selected = request.clone();
        selected.head_oid = head_oid.clone();
        let mut collected = match head_attempts(&concrete.adapter, &identity, &selected).await {
            Ok(collected) => collected,
            Err(reason) => return unavailable(reason),
        };
        if attempts.len() + collected.len() > CI_INSIGHT_MAX_ATTEMPTS {
            return unavailable(CiInsightsUnavailableReason::HistoryIncomplete);
        }
        attempts.append(&mut collected);
    }
    let repository_id = format!(
        "{}:{}{}",
        repository.connection_id.len(),
        repository.connection_id,
        repository.remote_id
    );
    match workspace_runtime::ci_insights::observe(
        cache,
        &repository_id,
        &branch,
        number,
        &heads,
        &attempts,
    ) {
        Ok(report) => report,
        Err(_) => unavailable(CiInsightsUnavailableReason::RepositoryUnavailable),
    }
}

async fn commit_heads(
    adapter: &Adapter,
    repository: &identity::RepositoryIdentity,
    number: u64,
    current_head: &str,
) -> Result<Vec<String>, CiInsightsUnavailableReason> {
    let mut heads = Vec::new();
    let mut cursor = PageCursor::First;
    let mut complete = false;
    for _ in 0..MAX_HISTORY_PAGES {
        let page = adapter
            .change_request_commit_oids(repository, number, cursor)
            .await
            .map_err(|_| CiInsightsUnavailableReason::ProviderUnavailable)?;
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
        return Err(CiInsightsUnavailableReason::HistoryIncomplete);
    }
    let mut seen = BTreeSet::new();
    heads.retain(|head| seen.insert(head.clone()));
    let Some(current) = heads.iter().position(|head| head == current_head) else {
        return Err(CiInsightsUnavailableReason::HistoryIncomplete);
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
) -> Result<Vec<CiCheckAttempt>, CiInsightsUnavailableReason> {
    let source = source_repository(adapter.scope(), repository, request)
        .map_err(|_| CiInsightsUnavailableReason::ProviderUnavailable)?;
    let mut attempts = Vec::new();
    let mut cursor = PageCursor::First;
    let mut complete = false;
    for _ in 0..MAX_CHECK_PAGES {
        let page = adapter
            .check_run_attempts(&source, &request.head_oid, cursor)
            .await
            .map_err(|_| CiInsightsUnavailableReason::ProviderUnavailable)?;
        let next = page.cursor();
        if attempts.len() + page.items.len() > CI_INSIGHT_MAX_ATTEMPTS {
            return Err(CiInsightsUnavailableReason::HistoryIncomplete);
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
        return Err(CiInsightsUnavailableReason::HistoryIncomplete);
    }
    Ok(attempts)
}

async fn gitlab_attempts(
    adapter: &providers::gitlab::GitlabAdapter,
    repository: &identity::RepositoryIdentity,
    request: &domain::ChangeRequest,
) -> Result<Vec<CiCheckAttempt>, CiInsightsUnavailableReason> {
    let mut pipelines = Vec::new();
    let mut cursor = PageCursor::First;
    let mut complete = false;
    for _ in 0..MAX_CHECK_PAGES {
        let page = if request.from_fork {
            adapter
                .merge_request_pipelines(repository, request.number, &request.head_oid, cursor)
                .await
        } else {
            adapter.pipelines(repository, &request.head_oid, cursor).await
        }
        .map_err(|_| CiInsightsUnavailableReason::ProviderUnavailable)?;
        let next = page.cursor();
        pipelines.extend(page.items);
        if pipelines.len() > MAX_PIPELINES {
            return Err(CiInsightsUnavailableReason::HistoryIncomplete);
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
        return Err(CiInsightsUnavailableReason::HistoryIncomplete);
    }
    let mut attempts = Vec::new();
    for pipeline in pipelines {
        let pipeline_id = pipeline
            .id
            .parse::<u64>()
            .map_err(|_| CiInsightsUnavailableReason::ProviderUnavailable)?;
        let mut cursor = PageCursor::First;
        let mut complete = false;
        for _ in 0..MAX_CHECK_PAGES {
            let page = adapter
                .job_attempts(repository, pipeline_id, &request.head_oid, cursor)
                .await
                .map_err(|_| CiInsightsUnavailableReason::ProviderUnavailable)?;
            let next = page.cursor();
            if attempts.len() + page.items.len() > CI_INSIGHT_MAX_ATTEMPTS {
                return Err(CiInsightsUnavailableReason::HistoryIncomplete);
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
            return Err(CiInsightsUnavailableReason::HistoryIncomplete);
        }
    }
    Ok(attempts)
}
