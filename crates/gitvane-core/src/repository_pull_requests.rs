use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use providers::contract::time::{Clock, SystemClock};
use shared_errors::{Error, InsightUnavailability, LocalReviewRefusal, Result};
use shared_types::pr_query::PrQueryState;
use shared_types::provider::{
    ProviderChangeRequest, ProviderKind, ProviderReferenceOutcome, ProviderRepository,
    ProviderRequestState,
};
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrPageResponse, PrSyncSummary};
use shared_types::{
    CiInsights, CiInsightsUnavailableReason, ForwardRepositoryLinkOutcome,
    ForwardRepositoryLinkResolution, LinkedProviderRepository, MappedProviderRepository,
    RemoteEntry, StaleRemoteUrl,
};
use workspace_runtime::blocking::run_blocking;

use crate::pr_fact_refresh::read_only_repository;
use crate::provider_adapter::{resolve_sync_scope, sync_pull_requests_for_adapter_with_progress};
use crate::provider_commands::{
    LinkedRepositoryRequest, map_linked_provider_repository_impl,
    map_provider_repository_and_cache_impl, repository_identity,
};
use crate::provider_environment::ProviderEnvironment;
use crate::pull_request_sync::SyncProgressSender;
use crate::pull_requests::{
    cached_open_pull_requests, list_cached_pull_requests_for_scope, normalize_pull_request,
    process_cache_snapshot,
};
use crate::remote_stacks::mark_stacks;
use crate::repository_provider_links::{self, resolve_forward_link, resolve_remote_forward_link};

pub const REPOSITORY_PULL_REQUEST_PAGE_SIZE: u32 = 50;
pub const FIRST_PAGE: u32 = 0;
const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not valid UTF-8";
const LINK_DISCOVERY_OPERATION: &str = "repository_pull_requests_link";
const CANDIDATE_NOT_VISIBLE_STATUS_CODES: [u16; 2] = [403, 404];
const LOCAL_LIST_OPERATION: &str = "repository_pull_requests_local";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotLinkedReason {
    Unavailable,
    Superseded,
    RemoteSession,
    UnrecognizedRemotes,
    UnconnectedHost,
    UnconnectedAccount,
    UnverifiedCandidate,
    SignInRequired,
    CredentialStoreUnavailable,
}

#[derive(Debug, Clone)]
pub struct LinkedPullRequests {
    pub repository: ProviderRepository,
    pub stale_remote_url: Option<StaleRemoteUrl>,
    pub page: PrPageResponse,
    pub open_pull_requests: Vec<NormalizedPullRequest>,
    pub local: LocalListing,
}

#[derive(Debug, Clone)]
pub enum LocalListing {
    Listed(Vec<engine_git::LocalPullRequest>),
    RemoteEndpoint,
    Unavailable(NotLinkedReason),
    Refused(LocalReviewRefusal),
}

#[derive(Debug, Clone)]
pub enum RepositoryPullRequests {
    NotLinked(NotLinkedReason),
    Ambiguous(Vec<String>),
    Local(Vec<engine_git::LocalPullRequest>),
    Linked(Box<LinkedPullRequests>),
}

impl RepositoryPullRequests {
    pub fn local_listing_problem(&self) -> Option<&LocalListing> {
        match self {
            Self::Linked(linked) => match &linked.local {
                LocalListing::Listed(_) | LocalListing::RemoteEndpoint => None,
                problem => Some(problem),
            },
            _ => None,
        }
    }
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_owned() })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkPlan {
    NotLinked(NotLinkedReason),
    Local,
    Ambiguous(Vec<String>),
    Connect { repository: LinkedProviderRepository, linked_remote_id: Option<String> },
}

pub fn plan_link(resolution: ForwardRepositoryLinkResolution) -> LinkPlan {
    match resolution {
        ForwardRepositoryLinkResolution::Unavailable => {
            LinkPlan::NotLinked(NotLinkedReason::Unavailable)
        }
        ForwardRepositoryLinkResolution::Superseded { .. } => {
            LinkPlan::NotLinked(NotLinkedReason::Superseded)
        }
        ForwardRepositoryLinkResolution::NoRemote => LinkPlan::Local,
        ForwardRepositoryLinkResolution::UnrecognizedRemotes => {
            LinkPlan::NotLinked(NotLinkedReason::UnrecognizedRemotes)
        }
        ForwardRepositoryLinkResolution::UnconnectedHost => {
            LinkPlan::NotLinked(NotLinkedReason::UnconnectedHost)
        }
        ForwardRepositoryLinkResolution::Ambiguous { candidates } => LinkPlan::Ambiguous(
            candidates.into_iter().map(|candidate| candidate.full_path).collect(),
        ),
        ForwardRepositoryLinkResolution::Resolved { repository }
        | ForwardRepositoryLinkResolution::AlreadyLinkedElsewhere { repository }
        | ForwardRepositoryLinkResolution::ProviderRepositoryAlreadyLinked { repository } => {
            LinkPlan::Connect { repository, linked_remote_id: None }
        }
        ForwardRepositoryLinkResolution::Unverified {
            repository,
            linked_remote_id: Some(remote_id),
        } => LinkPlan::Connect { repository, linked_remote_id: Some(remote_id) },
        ForwardRepositoryLinkResolution::Unverified { linked_remote_id: None, .. } => {
            LinkPlan::NotLinked(NotLinkedReason::UnverifiedCandidate)
        }
    }
}

pub fn unavailable_reason(error: &Error) -> Option<NotLinkedReason> {
    if matches!(error, Error::CredentialStoreUnavailable { .. }) {
        return Some(NotLinkedReason::CredentialStoreUnavailable);
    }
    InsightUnavailability::from_error(error).map(|kind| match kind {
        InsightUnavailability::Repository => NotLinkedReason::Unavailable,
        InsightUnavailability::RemoteSession => NotLinkedReason::RemoteSession,
    })
}

async fn list_local(path: PathBuf) -> Result<engine_git::ListLocalPullRequestsOutcome> {
    run_blocking(LOCAL_LIST_OPERATION, move || engine_git::list_local_pull_requests(utf8(&path)?))
        .await
}

pub fn local_pull_request_records(path: &str) -> Result<Vec<engine_git::LocalPullRequest>> {
    match engine_git::list_local_pull_requests(path)? {
        engine_git::ListLocalPullRequestsOutcome::Listed(records) => Ok(records),
        engine_git::ListLocalPullRequestsOutcome::Refused(refusal) => {
            Err(Error::LocalReviewRefused { reason: LocalReviewRefusal::from(&refusal) })
        }
    }
}

async fn list_local_records(path: PathBuf) -> Result<Vec<engine_git::LocalPullRequest>> {
    run_blocking(LOCAL_LIST_OPERATION, move || local_pull_request_records(utf8(&path)?)).await
}

async fn list_local_beside_linked(path: Option<PathBuf>) -> Result<LocalListing> {
    let Some(path) = path else {
        return Ok(LocalListing::RemoteEndpoint);
    };
    match list_local(path).await {
        Ok(engine_git::ListLocalPullRequestsOutcome::Listed(records)) => {
            Ok(LocalListing::Listed(records))
        }
        Ok(engine_git::ListLocalPullRequestsOutcome::Refused(refusal)) => {
            Ok(LocalListing::Refused(LocalReviewRefusal::from(&refusal)))
        }
        Err(error) => match unavailable_reason(&error) {
            Some(reason) => Ok(LocalListing::Unavailable(reason)),
            None => Err(error),
        },
    }
}

async fn linked_scope(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
) -> Result<store::PullRequestSyncScope> {
    let provider = environment.provider();
    if let Some(reason) = provider.keychain_wait(&repository.connection_id).await {
        let account = provider.stored_account_id(&repository.connection_id).await?;
        let record = environment
            .store()
            .find_provider_repository_by_remote_id(account.clone(), repository.remote_id.clone())
            .await?
            .ok_or(Error::CredentialStoreUnavailable { reason })?;
        return Ok(store::PullRequestSyncScope {
            provider_account_id: account,
            provider_repository_id: record.id,
        });
    }
    let connection = environment.provider().restored_connection(&repository.connection_id).await?;
    repository_identity(connection.adapter.scope(), repository)?;
    resolve_sync_scope(environment.store(), &connection.adapter, &connection.account, repository)
        .await
}

async fn list_linked(
    environment: &ProviderEnvironment,
    scope: store::PullRequestSyncScope,
    state: Option<PrQueryState>,
    page: u32,
) -> Result<PrPageResponse> {
    list_cached_pull_requests_for_scope(
        environment.store(),
        scope,
        state,
        page,
        REPOSITORY_PULL_REQUEST_PAGE_SIZE,
        &SystemClock,
    )
    .await
}

async fn list_first_page_with_open(
    environment: &ProviderEnvironment,
    scope: store::PullRequestSyncScope,
    state: Option<PrQueryState>,
) -> Result<(PrPageResponse, Vec<NormalizedPullRequest>)> {
    let open = environment
        .store()
        .read_pull_request_cache_filtered(scope.clone(), Some(store::PullRequestState::Open), None)
        .await?;
    let open_truncated = open.next_cursor.is_some();
    let open_pull_requests: Vec<NormalizedPullRequest> =
        open.items.iter().cloned().map(normalize_pull_request).collect();
    let mut page = if state == Some(PrQueryState::Open) {
        let mut page = process_cache_snapshot(
            open,
            state,
            FIRST_PAGE,
            REPOSITORY_PULL_REQUEST_PAGE_SIZE,
            SystemClock.unix_seconds()?,
            scope.provider_account_id.as_str().to_owned(),
        )?;
        mark_stacks(&mut page.items, &cached_open_pull_requests(environment.store(), scope).await?);
        page
    } else {
        list_linked(environment, scope, state, FIRST_PAGE).await?
    };
    page.truncated |= open_truncated;
    Ok((page, open_pull_requests))
}

enum Resolved {
    Settled(RepositoryPullRequests),
    Local(Option<PathBuf>),
    Connected(MappedProviderRepository, Option<PathBuf>),
}

async fn map_connected(
    environment: &ProviderEnvironment,
    linked: LinkedProviderRepository,
    linked_remote_id: Option<String>,
    local_path: Option<PathBuf>,
) -> Result<Resolved> {
    let listing = environment.provider().accounts().await?;
    let Some(account) =
        listing.accounts.iter().find(|view| view.provider_account_id == linked.provider_account_id)
    else {
        let waiting =
            environment.provider().listed_account(&linked.provider_account_id).await?.is_some();
        let reason = if waiting {
            NotLinkedReason::CredentialStoreUnavailable
        } else {
            NotLinkedReason::UnconnectedAccount
        };
        return Ok(Resolved::Settled(RepositoryPullRequests::NotLinked(reason)));
    };
    let mapped = map_linked_provider_repository_impl(
        environment.provider().as_ref(),
        environment.store(),
        LinkedRepositoryRequest {
            connection_id: account.connection_id.clone(),
            provider_account_id: linked.provider_account_id,
            full_path: linked.full_path,
            linked_remote_id,
        },
    )
    .await?;
    Ok(Resolved::Connected(mapped, local_path))
}

pub fn candidate_not_visible(error: &Error) -> bool {
    match error {
        Error::ProviderResponse { status_code, .. } => {
            CANDIDATE_NOT_VISIBLE_STATUS_CODES.contains(status_code)
        }
        Error::ProviderPermissionDenied { .. }
        | Error::ProviderAppBlocked { .. }
        | Error::ProviderSignOnRequired { .. } => true,
        _ => false,
    }
}

fn unverified_candidates(
    resolution: &ForwardRepositoryLinkResolution,
) -> Vec<LinkedProviderRepository> {
    match resolution {
        ForwardRepositoryLinkResolution::Unverified { repository, linked_remote_id: None } => {
            vec![repository.clone()]
        }
        ForwardRepositoryLinkResolution::Ambiguous { candidates } => candidates.clone(),
        _ => Vec::new(),
    }
}

async fn is_cached(
    environment: &ProviderEnvironment,
    candidate: &LinkedProviderRepository,
) -> Result<bool> {
    let account_id = store::RecordId::parse(&candidate.provider_account_id)?;
    let cached = environment
        .store()
        .find_provider_repositories_by_accounts_and_full_path(
            vec![account_id],
            candidate.full_path.clone(),
        )
        .await?;
    Ok(!cached.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateCheck {
    Cached,
    Unchanged,
    AccountOutsideSession,
}

async fn cache_unverified_candidate(
    environment: &ProviderEnvironment,
    candidate: &LinkedProviderRepository,
) -> Result<CandidateCheck> {
    if is_cached(environment, candidate).await? {
        return Ok(CandidateCheck::Cached);
    }
    let listing = environment.provider().accounts().await?;
    let Some(account) = listing
        .accounts
        .iter()
        .find(|view| view.provider_account_id == candidate.provider_account_id)
    else {
        return Ok(CandidateCheck::AccountOutsideSession);
    };
    let mapped = map_provider_repository_and_cache_impl(
        environment.provider().as_ref(),
        environment.store(),
        account.connection_id.clone(),
        candidate.full_path.clone(),
        None,
    )
    .await;
    match mapped {
        Ok(_) => Ok(CandidateCheck::Cached),
        Err(error) if candidate_not_visible(&error) => Ok(CandidateCheck::Unchanged),
        Err(error) => Err(error),
    }
}

struct Discovery {
    resolution: ForwardRepositoryLinkResolution,
    unchecked_candidates: bool,
}

#[derive(Debug, Clone)]
pub enum RepositorySource {
    Local(PathBuf),
    Remote { remotes: Vec<engine_git::RemoteEntry> },
}

impl From<PathBuf> for RepositorySource {
    fn from(path: PathBuf) -> Self {
        Self::Local(path)
    }
}

impl RepositorySource {
    fn into_local_path(self) -> Option<PathBuf> {
        match self {
            Self::Local(path) => Some(path),
            Self::Remote { .. } => None,
        }
    }

    async fn forward_link(&self, store: &store::SqlStore) -> Result<ForwardRepositoryLinkOutcome> {
        match self {
            Self::Local(path) => resolve_forward_link(store, link_discovery(path).await?).await,
            Self::Remote { remotes } => resolve_remote_forward_link(store, remotes).await,
        }
    }
}

pub(crate) async fn link_discovery(
    path: &Path,
) -> Result<repository_provider_links::RepositoryLinkDiscovery> {
    let discovered = path.to_path_buf();
    run_blocking(LINK_DISCOVERY_OPERATION, move || {
        let identity = engine_git::repository_identity(utf8(&discovered)?)?;
        repository_provider_links::repository_link_discovery(&discovered, &identity)
    })
    .await
}

#[derive(Debug, Clone)]
pub struct TriageLinks {
    pub repository: ProviderRepository,
    pub kind: ProviderKind,
    pub links: BTreeMap<String, Vec<u64>>,
    pub titles: BTreeMap<u64, String>,
}

pub(crate) struct CachedRepository {
    pub repository: ProviderRepository,
    pub kind: ProviderKind,
    pub account: String,
    pub id: store::RecordId,
}

pub(crate) async fn stored_repository(
    store: &store::SqlStore,
    source: &RepositorySource,
) -> Result<Option<store::ProviderRepositoryRecord>> {
    let ForwardRepositoryLinkResolution::Resolved { repository: linked } =
        source.forward_link(store).await?.resolution
    else {
        return Ok(None);
    };
    let account = store::RecordId::parse(&linked.provider_account_id)?;
    store.find_provider_repository_by_full_path(account, linked.full_path).await
}

pub(crate) async fn cached_repository(
    environment: &ProviderEnvironment,
    source: &RepositorySource,
) -> Result<Option<CachedRepository>> {
    let Some(cached) = stored_repository(environment.store(), source).await? else {
        return Ok(None);
    };
    let id = cached.provider_account_id.as_str();
    let Some(account) = environment.provider().listed_account(id).await? else {
        return Ok(None);
    };
    let repository = read_only_repository(&account, cached.remote_repository_id, cached.full_path);
    Ok(Some(CachedRepository {
        repository,
        kind: account.kind,
        account: cached.provider_account_id.as_str().to_owned(),
        id: cached.id,
    }))
}

pub async fn triage_links(
    environment: &ProviderEnvironment,
    source: &RepositorySource,
) -> Result<Option<TriageLinks>> {
    let Some(CachedRepository { repository, kind, account, id }) =
        cached_repository(environment, source).await?
    else {
        return Ok(None);
    };
    let store = environment.store();
    let links = store.repository_issue_links(account, repository.remote_id.clone()).await?;
    let numbers = links.values().flatten().copied().collect();
    let titles = store.pull_request_titles_by_number(id, numbers).await?;
    Ok(Some(TriageLinks { repository, kind, links, titles }))
}

async fn discover(
    environment: &ProviderEnvironment,
    source: &RepositorySource,
) -> Result<Discovery> {
    let outcome = source.forward_link(environment.store()).await?;
    let mut newly_cached = false;
    let mut unchecked_candidates = false;
    for candidate in unverified_candidates(&outcome.resolution) {
        match cache_unverified_candidate(environment, &candidate).await? {
            CandidateCheck::Cached => newly_cached = true,
            CandidateCheck::AccountOutsideSession => unchecked_candidates = true,
            CandidateCheck::Unchanged => {}
        }
    }
    if !newly_cached {
        return Ok(Discovery { resolution: outcome.resolution, unchecked_candidates });
    }
    let resolution = source.forward_link(environment.store()).await?.resolution;
    Ok(Discovery { resolution, unchecked_candidates })
}

async fn resolve(environment: &ProviderEnvironment, source: RepositorySource) -> Result<Resolved> {
    let discovery = discover(environment, &source).await?;
    match plan_link(discovery.resolution) {
        LinkPlan::NotLinked(NotLinkedReason::UnverifiedCandidate)
            if discovery.unchecked_candidates =>
        {
            Ok(Resolved::Settled(RepositoryPullRequests::NotLinked(
                NotLinkedReason::SignInRequired,
            )))
        }
        LinkPlan::NotLinked(reason) => {
            Ok(Resolved::Settled(RepositoryPullRequests::NotLinked(reason)))
        }
        LinkPlan::Local => Ok(Resolved::Local(source.into_local_path())),
        LinkPlan::Ambiguous(candidates) => {
            Ok(Resolved::Settled(RepositoryPullRequests::Ambiguous(candidates)))
        }
        LinkPlan::Connect { repository, linked_remote_id } => {
            map_connected(environment, repository, linked_remote_id, source.into_local_path()).await
        }
    }
}

async fn resolve_or_unavailable(
    environment: &ProviderEnvironment,
    source: RepositorySource,
) -> Result<Resolved> {
    match resolve(environment, source).await {
        Err(error) => match unavailable_reason(&error) {
            Some(reason) => Ok(Resolved::Settled(RepositoryPullRequests::NotLinked(reason))),
            None => Err(error),
        },
        resolved => resolved,
    }
}

pub async fn resolve_linked_repository(
    environment: &ProviderEnvironment,
    source: impl Into<RepositorySource>,
) -> Result<Option<ProviderRepository>> {
    match resolve_or_unavailable(environment, source.into()).await? {
        Resolved::Connected(mapped, _) => Ok(Some(mapped.repository)),
        Resolved::Settled(_) | Resolved::Local(_) => Ok(None),
    }
}

pub async fn stored_or_resolved_repository(
    environment: &ProviderEnvironment,
    source: RepositorySource,
) -> Result<Option<ProviderRepository>> {
    match stored_link(environment, &source).await? {
        Some(cached) => Ok(Some(cached.repository)),
        None => resolve_linked_repository(environment, source).await,
    }
}

async fn stored_link(
    environment: &ProviderEnvironment,
    source: &RepositorySource,
) -> Result<Option<CachedRepository>> {
    match cached_repository(environment, source).await {
        Err(error) if unavailable_reason(&error).is_some() => Ok(None),
        outcome => outcome,
    }
}

#[derive(Debug)]
pub struct ProviderLink {
    pub repository: ProviderRepository,
    pub kind: ProviderKind,
    pub live: bool,
}

pub async fn live_or_stored_link(
    environment: &ProviderEnvironment,
    source: RepositorySource,
) -> Result<Option<ProviderLink>> {
    let stored = stored_link(environment, &source).await?;
    if let Some(cached) = &stored {
        environment.provider().await_running_restore(&cached.repository.connection_id).await;
    }
    let Some(repository) = resolve_linked_repository(environment, source).await? else {
        return Ok(stored.map(|cached| ProviderLink {
            repository: cached.repository,
            kind: cached.kind,
            live: false,
        }));
    };
    let connection = environment.provider().connection(&repository.connection_id).await?;
    Ok(Some(ProviderLink { repository, kind: connection.account.kind, live: true }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchProtection {
    NotLinked,
    Unsupported,
    Unverified,
    Known(bool),
}

pub async fn remote_branch_protection(
    environment: &ProviderEnvironment,
    remote: RemoteEntry,
    branch: &str,
) -> Result<BranchProtection> {
    let source = RepositorySource::Remote { remotes: vec![remote] };
    let repository = match resolve(environment, source).await? {
        Resolved::Connected(mapped, _) => mapped.repository,
        Resolved::Local(_)
        | Resolved::Settled(RepositoryPullRequests::NotLinked(
            NotLinkedReason::UnrecognizedRemotes
            | NotLinkedReason::UnconnectedHost
            | NotLinkedReason::UnconnectedAccount,
        )) => return Ok(BranchProtection::NotLinked),
        Resolved::Settled(_) => return Ok(BranchProtection::Unverified),
    };
    let connection = environment.provider().connection(&repository.connection_id).await?;
    let identity = repository_identity(connection.adapter.scope(), &repository)?;
    let protected = connection.adapter.branch_protected(&identity, branch).await?;
    Ok(protected.map_or(BranchProtection::Unsupported, BranchProtection::Known))
}

pub async fn load_repository_pull_requests(
    environment: &ProviderEnvironment,
    source: impl Into<RepositorySource>,
    state: Option<PrQueryState>,
) -> Result<RepositoryPullRequests> {
    match resolve_or_unavailable(environment, source.into()).await? {
        Resolved::Settled(settled) => Ok(settled),
        Resolved::Local(Some(path)) => {
            Ok(RepositoryPullRequests::Local(list_local_records(path).await?))
        }
        Resolved::Local(None) => Ok(RepositoryPullRequests::Local(Vec::new())),
        Resolved::Connected(mapped, local_path) => {
            linked_listing(environment, mapped, local_path, state).await
        }
    }
}

async fn linked_listing(
    environment: &ProviderEnvironment,
    mapped: MappedProviderRepository,
    local_path: Option<PathBuf>,
    state: Option<PrQueryState>,
) -> Result<RepositoryPullRequests> {
    let scope = linked_scope(environment, &mapped.repository).await?;
    let (page, open_pull_requests) = list_first_page_with_open(environment, scope, state).await?;
    let local = list_local_beside_linked(local_path).await?;
    Ok(RepositoryPullRequests::Linked(Box::new(LinkedPullRequests {
        repository: mapped.repository,
        stale_remote_url: mapped.stale_remote_url,
        page,
        open_pull_requests,
        local,
    })))
}

pub async fn stored_repository_pull_requests(
    environment: &ProviderEnvironment,
    source: impl Into<RepositorySource>,
    state: Option<PrQueryState>,
) -> Result<Option<RepositoryPullRequests>> {
    let source = source.into();
    let resolution = source.forward_link(environment.store()).await?.resolution;
    let LinkPlan::Connect { repository: linked, linked_remote_id } = plan_link(resolution) else {
        return Ok(None);
    };
    let listed = environment.provider().listed_account(&linked.provider_account_id).await?;
    let Some(account) = listed else {
        return Ok(None);
    };
    let account_id = store::RecordId::parse(&linked.provider_account_id)?;
    let store = environment.store();
    let stored = match linked_remote_id {
        Some(remote_id) => {
            store.find_provider_repository_by_remote_id(account_id, remote_id).await?
        }
        None => store.find_provider_repository_by_full_path(account_id, linked.full_path).await?,
    };
    let Some(record) = stored else {
        return Ok(None);
    };
    let mapped = MappedProviderRepository {
        repository: read_only_repository(&account, record.remote_repository_id, record.full_path),
        stale_remote_url: None,
    };
    linked_listing(environment, mapped, source.into_local_path(), state).await.map(Some)
}

pub async fn stored_pull_request(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
    number: u64,
) -> Result<NormalizedPullRequest> {
    let missing = || Error::RecordNotFound {
        table: store::PULL_REQUEST_TABLE,
        detail: format!("pull request #{number} is not stored on this device"),
    };
    let scope = linked_scope(environment, repository).await?;
    let record = environment
        .store()
        .find_pull_request_by_provider_repository_and_number(
            scope.provider_repository_id.clone(),
            i32::try_from(number).map_err(|_| missing())?,
        )
        .await?
        .ok_or_else(missing)?;
    let mut found = normalize_pull_request(record);
    mark_stacks([&mut found], &cached_open_pull_requests(environment.store(), scope).await?);
    Ok(found)
}

pub async fn load_repository_pull_requests_page(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
    state: Option<PrQueryState>,
    page: u32,
) -> Result<PrPageResponse> {
    let scope = linked_scope(environment, repository).await?;
    list_linked(environment, scope, state, page).await
}

pub async fn sync_repository_pull_requests(
    environment: &ProviderEnvironment,
    repository: ProviderRepository,
    progress: Option<SyncProgressSender>,
) -> Result<PrSyncSummary> {
    let connection = environment.provider().connection(&repository.connection_id).await?;
    sync_pull_requests_for_adapter_with_progress(
        environment.store(),
        &connection.adapter,
        &connection.account,
        &repository,
        &SystemClock,
        progress,
        false,
    )
    .await
}

pub fn ci_unavailable_reason(error: &Error) -> Option<CiInsightsUnavailableReason> {
    InsightUnavailability::from_error(error).map(|kind| match kind {
        InsightUnavailability::Repository => CiInsightsUnavailableReason::RepositoryUnavailable,
        InsightUnavailability::RemoteSession => CiInsightsUnavailableReason::RemoteSession,
    })
}

pub async fn repository_ci_insights(
    environment: &ProviderEnvironment,
    cache: &store::StoreHandle,
    repository: ProviderRepository,
    number: u64,
) -> Result<CiInsights> {
    match crate::ci_insights::collect(environment.provider(), cache, repository, number).await {
        Err(error) => match ci_unavailable_reason(&error) {
            Some(reason) => Ok(CiInsights::Unavailable { reason }),
            None => Err(error),
        },
        collected => collected,
    }
}

pub async fn repository_branch_ci_insights(
    environment: &ProviderEnvironment,
    cache: &store::StoreHandle,
    repository: ProviderRepository,
    branch: String,
) -> Result<CiInsights> {
    match crate::ci_insights::collect_branch(environment.provider(), cache, repository, &branch)
        .await
    {
        Err(error) => match ci_unavailable_reason(&error) {
            Some(reason) => Ok(CiInsights::Unavailable { reason }),
            None => Err(error),
        },
        collected => collected,
    }
}

const GITLAB_PATH_PREFIX: &str = "-/";

pub fn cached_pull_request_outcome(
    kind: ProviderKind,
    repository_web_url: &str,
    record: store::PullRequestRecord,
) -> Option<ProviderReferenceOutcome> {
    let prefix = if kind == ProviderKind::GitLab { GITLAB_PATH_PREFIX } else { "" };
    let segment = kind.pull_request_segment();
    let number = u64::try_from(record.number).ok()?;
    let review_decision = record.shared_review_decision();
    let request = ProviderChangeRequest {
        display: Default::default(),
        id: record.remote_pull_request_id,
        number,
        title: record.title,
        body: String::new(),
        state: match record.state {
            store::PullRequestState::Open => ProviderRequestState::Open,
            store::PullRequestState::Merged => ProviderRequestState::Merged,
            store::PullRequestState::Closed => ProviderRequestState::Closed,
            store::PullRequestState::Locked => ProviderRequestState::Locked,
        },
        draft: record.display.draft == Some(true),
        author: record.author?,
        source_branch: Some(record.facts.head_ref_name.or(record.display.head_branch)?),
        target_branch: record.facts.base_ref_name.or(record.display.base_branch)?,
        head_oid: record.head_oid.as_str().to_owned(),
        base_oid: record.base_oid.map(|oid| oid.as_str().to_owned()),
        changed_files: record.facts.changes_count.and_then(|count| u64::try_from(count).ok()),
        commit_count: None,
        from_fork: false,
        web_url: format!("{}/{prefix}{segment}/{number}", repository_web_url.trim_end_matches('/')),
        updated_at: record.provider_updated_at?.to_string(),
    };
    Some(ProviderReferenceOutcome::PullRequest {
        request: Box::new(request),
        checks: None,
        statuses: None,
        review_decision,
        diagnostics: Vec::new(),
    })
}

pub fn denotes_pull_request(kind: ProviderKind, merge_request: bool) -> bool {
    kind != ProviderKind::GitLab || merge_request
}

pub async fn cached_pull_request_reference(
    environment: &ProviderEnvironment,
    source: &RepositorySource,
    number: u64,
    merge_request: bool,
) -> Result<Option<ProviderReferenceOutcome>> {
    let Ok(number) = i32::try_from(number) else {
        return Ok(None);
    };
    let Some(cached) = cached_repository(environment, source).await? else {
        return Ok(None);
    };
    if !denotes_pull_request(cached.kind, merge_request) {
        return Ok(None);
    }
    let record = environment
        .store()
        .find_pull_request_by_provider_repository_and_number(cached.id, number)
        .await?;
    Ok(record.and_then(|record| {
        cached_pull_request_outcome(cached.kind, &cached.repository.web_url, record)
    }))
}
