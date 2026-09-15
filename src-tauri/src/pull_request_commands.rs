use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use providers::contract::{
    capability::Capability,
    credential_owner::CredentialOwner,
    identity,
    sync::{PullRequestSyncCursor, PullRequestSyncPage},
    time::{Clock, SystemClock},
};
use shared_errors::Error;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_ipc::{
    NormalizedPullRequest, PrCacheFreshness, PrPageResponse, PrReviewDecision, PrStaleReason,
    PrSyncStatus, PrSyncSummary,
};
use tauri::State;

use crate::error::IpcError;
use crate::provider_commands::{connected_login, repository_identity, Connection, ProviderService};
use crate::pull_request_sync::{self, PullRequestPageSource};

const _: () =
    assert!(shared_types::PULL_REQUEST_LIST_LIMIT as i64 == store::PULL_REQUEST_LIST_LIMIT);
const _: () =
    assert!(shared_types::MAX_PULL_REQUEST_PAGE_SIZE as usize == store::MAX_PULL_REQUEST_PAGE_SIZE);

const WINDOW_ARITHMETIC_OVERFLOW: &str = "page window calculation overflowed";

fn invalid_page_limit_message() -> String {
    format!(
        "page limit must be between {} and {}",
        shared_types::MIN_PULL_REQUEST_PAGE_SIZE,
        shared_types::MAX_PULL_REQUEST_PAGE_SIZE
    )
}

fn window_limit_exceeded_message() -> String {
    format!(
        "requested page window exceeds the store limit of {}",
        shared_types::PULL_REQUEST_LIST_LIMIT
    )
}

pub struct ProviderPullRequestPageSource {
    connection: Arc<Connection>,
    identity: identity::RepositoryIdentity,
}

impl ProviderPullRequestPageSource {
    pub fn new(connection: Arc<Connection>, identity: identity::RepositoryIdentity) -> Self {
        Self { connection, identity }
    }
}

impl PullRequestPageSource for ProviderPullRequestPageSource {
    fn cursor(&self, checkpoint: Option<&str>) -> shared_errors::Result<PullRequestSyncCursor> {
        match checkpoint {
            Some(cursor) => PullRequestSyncCursor::next(
                self.connection.adapter.scope(),
                self.identity.remote_id(),
                cursor,
            ),
            None => Ok(PullRequestSyncCursor::first(
                self.connection.adapter.scope(),
                self.identity.remote_id(),
            )),
        }
    }

    fn fetch_page(
        &self,
        cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<PullRequestSyncPage>> + Send + '_>> {
        Box::pin(async move {
            let outcome =
                self.connection.adapter.sync_pull_requests(&self.identity, cursor).await?;
            outcome.into_available()
        })
    }
}

struct CountingPageSource<'a, S: PullRequestPageSource> {
    inner: &'a S,
    pages_walked: AtomicUsize,
}

impl<'a, S: PullRequestPageSource> CountingPageSource<'a, S> {
    fn new(inner: &'a S) -> Self {
        Self { inner, pages_walked: AtomicUsize::new(0) }
    }

    fn pages_walked(&self) -> usize {
        self.pages_walked.load(Ordering::SeqCst)
    }
}

impl<S: PullRequestPageSource> PullRequestPageSource for CountingPageSource<'_, S> {
    fn cursor(&self, checkpoint: Option<&str>) -> shared_errors::Result<PullRequestSyncCursor> {
        self.inner.cursor(checkpoint)
    }

    fn fetch_page(
        &self,
        cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<PullRequestSyncPage>> + Send + '_>> {
        self.pages_walked.fetch_add(1, Ordering::SeqCst);
        self.inner.fetch_page(cursor)
    }
}

// see NGG-344: the account row is keyed by the git remote host, never the
// API origin host, so a clone of github.com resolves to its account.
pub fn account_git_host(scope: &identity::AccountScope) -> Result<store::ProviderHost, Error> {
    store::ProviderHost::parse(scope.instance().web_origin().host())
}

pub(crate) async fn resolve_scope(
    store: &store::SqlStore,
    connection: &Connection,
    repository: &ProviderRepository,
) -> Result<store::PullRequestSyncScope, Error> {
    let scope = connection.adapter.scope();
    let provider_kind = match scope.instance().kind() {
        identity::ProviderKind::GitHub => store::StoredProviderKind::GitHub,
        identity::ProviderKind::GitLab => store::StoredProviderKind::GitLab,
    };
    let deployment = match scope.instance().deployment() {
        identity::Deployment::Cloud => store::StoredDeployment::Cloud,
        identity::Deployment::SelfHosted => store::StoredDeployment::SelfHosted,
    };
    let host = account_git_host(scope)?;
    let remote_account_id = scope.account().as_str().to_string();
    let credential_owner = CredentialOwner::for_api(scope);
    let reference_str = credential_owner.reference()?;
    let credential_reference = store::CredentialReference::parse(&reference_str)?;

    let registration = store::PullRequestCacheRegistration {
        provider_kind,
        deployment,
        host,
        remote_account_id,
        credential_reference,
        login: connected_login(&connection.account),
        remote_repository_id: repository.remote_id.clone(),
        display_name: repository.full_path.clone(),
        full_path: repository.full_path.clone(),
    };

    let registered = store.register_pull_request_cache(registration).await?;
    Ok(store::PullRequestSyncScope {
        provider_account_id: registered.account.id,
        provider_repository_id: registered.repository.id,
    })
}

pub(crate) fn map_store_pr_state_to_filter(state: store::PullRequestState) -> PrQueryState {
    match state {
        store::PullRequestState::Open => PrQueryState::Open,
        store::PullRequestState::Merged => PrQueryState::Merged,
        store::PullRequestState::Closed => PrQueryState::Closed,
        store::PullRequestState::Locked => PrQueryState::Locked,
    }
}

pub(crate) fn map_sync_status(status: store::PullRequestSyncStatus) -> PrSyncStatus {
    match status {
        store::PullRequestSyncStatus::Partial => PrSyncStatus::Partial,
        store::PullRequestSyncStatus::Complete => PrSyncStatus::Complete,
        store::PullRequestSyncStatus::Failed => PrSyncStatus::Failed,
    }
}

pub(crate) fn normalize_pull_request(record: store::PullRequestRecord) -> NormalizedPullRequest {
    NormalizedPullRequest {
        id: record.id.as_str().to_string(),
        provider_repository_id: record.provider_repository_id.as_str().to_string(),
        remote_pull_request_id: record.remote_pull_request_id,
        number: record.number,
        title: record.title,
        state: map_store_pr_state_to_filter(record.state),
        head_oid: record.head_oid.as_str().to_string(),
        fetched_at: record.fetched_at,
        base_oid: record.base_oid.map(|oid| oid.as_str().to_string()),
        author: record.author,
        labels: record.labels,
        review_decision: record.review_decision.map(|decision| match decision {
            store::PullRequestReviewDecision::Approved => PrReviewDecision::Approved,
            store::PullRequestReviewDecision::ChangesRequested => {
                PrReviewDecision::ChangesRequested
            }
            store::PullRequestReviewDecision::ReviewRequired => PrReviewDecision::ReviewRequired,
        }),
        provider_updated_at: record.provider_updated_at,
    }
}

pub fn derive_freshness(
    state: Option<&store::PullRequestSyncState>,
    now: i64,
) -> Result<PrCacheFreshness, Error> {
    let state = match state {
        None => return Ok(PrCacheFreshness::Offline),
        Some(state) => state,
    };

    match state.status {
        store::PullRequestSyncStatus::Complete => match state.last_complete_at {
            Some(fetched_at) => Ok(PrCacheFreshness::Fresh { fetched_at }),
            None => Err(Error::Store {
                operation: "derive_freshness",
                table: "pull_request_sync_state".to_string(),
                detail: "complete sync state missing last_complete_at".to_string(),
            }),
        },
        store::PullRequestSyncStatus::Partial => {
            let reason = if pull_request_sync::partial_sync_in_progress(state.last_attempt_at, now)
            {
                PrStaleReason::RefreshInProgress
            } else {
                PrStaleReason::RefreshStalled
            };
            Ok(PrCacheFreshness::Stale { fetched_at: state.last_page_at, reason })
        }
        store::PullRequestSyncStatus::Failed => match state.failure {
            Some(store::PullRequestSyncFailure::Offline) => Ok(PrCacheFreshness::Offline),
            Some(store::PullRequestSyncFailure::Authentication) => Ok(PrCacheFreshness::Stale {
                fetched_at: state.last_complete_at,
                reason: PrStaleReason::Authentication,
            }),
            Some(store::PullRequestSyncFailure::RateLimited) => Ok(PrCacheFreshness::Stale {
                fetched_at: state.last_complete_at,
                reason: PrStaleReason::RateLimited,
            }),
            Some(store::PullRequestSyncFailure::Provider) => Ok(PrCacheFreshness::Stale {
                fetched_at: state.last_complete_at,
                reason: PrStaleReason::Provider,
            }),
            Some(store::PullRequestSyncFailure::InvalidPage) => Ok(PrCacheFreshness::Stale {
                fetched_at: state.last_complete_at,
                reason: PrStaleReason::InvalidPage,
            }),
            Some(store::PullRequestSyncFailure::PageCap) => Ok(PrCacheFreshness::Stale {
                fetched_at: state.last_complete_at,
                reason: PrStaleReason::PageCap,
            }),
            None => Err(Error::Store {
                operation: "derive_freshness",
                table: "pull_request_sync_state".to_string(),
                detail: "failed sync state missing failure reason".to_string(),
            }),
        },
    }
}

pub fn validate_page_bounds(page: u32, limit: u32) -> Result<(), Error> {
    if !(shared_types::MIN_PULL_REQUEST_PAGE_SIZE..=shared_types::MAX_PULL_REQUEST_PAGE_SIZE)
        .contains(&limit)
    {
        return Err(Error::Validation { reason: invalid_page_limit_message() });
    }
    let window_start = match (page as u64).checked_mul(limit as u64) {
        Some(product) => product,
        None => return Err(Error::Validation { reason: WINDOW_ARITHMETIC_OVERFLOW.to_string() }),
    };
    if window_start > shared_types::PULL_REQUEST_LIST_LIMIT as u64 {
        return Err(Error::Validation { reason: window_limit_exceeded_message() });
    }
    Ok(())
}

pub fn process_cache_snapshot(
    snapshot: store::PullRequestCacheSnapshot,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
    now: i64,
    provider_account_id: String,
) -> Result<PrPageResponse, Error> {
    let freshness = derive_freshness(snapshot.state.as_ref(), now)?;
    let truncated = snapshot.next_cursor.is_some();
    let offset = (page as usize) * (limit as usize);
    let items: Vec<NormalizedPullRequest> = snapshot
        .items
        .into_iter()
        .filter(|item| match &state_filter {
            Some(filter) => map_store_pr_state_to_filter(item.state) == *filter,
            None => true,
        })
        .skip(offset)
        .take(limit as usize)
        .map(normalize_pull_request)
        .collect();
    let returned = items.len();

    Ok(PrPageResponse { items, page, limit, returned, truncated, freshness, provider_account_id })
}

pub async fn sync_pull_requests_with_source<S: PullRequestPageSource>(
    store: &store::SqlStore,
    scope: &store::PullRequestSyncScope,
    source: &S,
    clock: &dyn Clock,
) -> Result<PrSyncSummary, Error> {
    let counting_source = CountingPageSource::new(source);
    let state =
        pull_request_sync::sync_pull_requests(store, scope, &counting_source, clock).await?;
    let pages_walked = counting_source.pages_walked();
    Ok(PrSyncSummary::Synced {
        pages_walked,
        status: map_sync_status(state.status),
        provider_account_id: scope.provider_account_id.as_str().to_string(),
    })
}

pub async fn sync_pull_requests_for_connection(
    store: &store::SqlStore,
    connection: Arc<Connection>,
    repository: ProviderRepository,
    clock: &dyn Clock,
) -> Result<PrSyncSummary, Error> {
    let identity = repository_identity(&connection.adapter, &repository)?;
    if !connection.adapter.capabilities().supports(Capability::ChangeRequestSync) {
        return Ok(PrSyncSummary::Unsupported);
    }
    let scope = resolve_scope(store, &connection, &repository).await?;
    let source = ProviderPullRequestPageSource::new(connection, identity);
    sync_pull_requests_with_source(store, &scope, &source, clock).await
}

pub async fn sync_pull_requests_with_clock(
    provider: &ProviderService,
    store: &store::SqlStore,
    repository: ProviderRepository,
    clock: &dyn Clock,
) -> Result<PrSyncSummary, Error> {
    let connection = provider.connection(&repository.connection_id).await?;
    sync_pull_requests_for_connection(store, connection, repository, clock).await
}

pub async fn sync_pull_requests_impl(
    provider: &ProviderService,
    store: &store::SqlStore,
    repository: ProviderRepository,
) -> Result<PrSyncSummary, Error> {
    sync_pull_requests_with_clock(provider, store, repository, &SystemClock).await
}

pub async fn list_cached_pull_requests_for_scope(
    store: &store::SqlStore,
    scope: store::PullRequestSyncScope,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
    clock: &dyn Clock,
) -> Result<PrPageResponse, Error> {
    validate_page_bounds(page, limit)?;
    let provider_account_id = scope.provider_account_id.as_str().to_string();
    let snapshot = store.read_pull_request_cache(scope, None).await?;
    let now = clock.unix_seconds()?;
    process_cache_snapshot(snapshot, state_filter, page, limit, now, provider_account_id)
}

pub async fn list_cached_pull_requests_for_connection(
    store: &store::SqlStore,
    connection: &Connection,
    repository: ProviderRepository,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
    clock: &dyn Clock,
) -> Result<PrPageResponse, Error> {
    validate_page_bounds(page, limit)?;
    let _ = repository_identity(&connection.adapter, &repository)?;
    let scope = resolve_scope(store, connection, &repository).await?;
    let provider_account_id = scope.provider_account_id.as_str().to_string();
    let snapshot = store.read_pull_request_cache(scope, None).await?;
    let now = clock.unix_seconds()?;
    process_cache_snapshot(snapshot, state_filter, page, limit, now, provider_account_id)
}

pub async fn list_cached_pull_requests_impl(
    provider: &ProviderService,
    store: &store::SqlStore,
    repository: ProviderRepository,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
) -> Result<PrPageResponse, Error> {
    let connection = provider.connection(&repository.connection_id).await?;
    list_cached_pull_requests_for_connection(
        store,
        &connection,
        repository,
        state_filter,
        page,
        limit,
        &SystemClock,
    )
    .await
}

pub async fn get_pull_request_details_impl(
    store: &store::SqlStore,
    pr_id: String,
) -> Result<NormalizedPullRequest, IpcError> {
    let id = store::RecordId::parse(&pr_id).map_err(IpcError::from)?;
    let found = store.find_pull_request(id).await.map_err(IpcError::from)?;
    match found {
        Some(record) => Ok(normalize_pull_request(record)),
        None => Err(IpcError::not_found(format!("pull request {pr_id} not found"))),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn sync_pull_requests(
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    repository: ProviderRepository,
) -> Result<PrSyncSummary, IpcError> {
    sync_pull_requests_impl(&provider, &store, repository).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_cached_pull_requests(
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    repository: ProviderRepository,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
) -> Result<PrPageResponse, IpcError> {
    list_cached_pull_requests_impl(&provider, &store, repository, state_filter, page, limit)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_pull_request_details(
    store: State<'_, Arc<store::SqlStore>>,
    pr_id: String,
) -> Result<NormalizedPullRequest, IpcError> {
    get_pull_request_details_impl(&store, pr_id).await
}
