use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use providers::contract::{
    capability::Capability,
    identity,
    sync::{PullRequestSyncCursor, PullRequestSyncPage},
    time::{Clock, SystemClock},
};
use shared_errors::Error;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrPageResponse, PrSyncSummary};
use shared_types::ViewerTeamsOutcome;
use tauri::State;

use crate::error::IpcError;
use crate::provider_commands::{
    account_registration, repository_identity, Connection, ProviderService,
};
use crate::pull_request_sync::{self, PullRequestPageSource};
use crate::pull_request_teams::{refresh_viewer_teams, TeamMembershipSource};
use gitvane_core::pull_requests::{
    get_pull_request_details_impl, list_cached_pull_requests_for_scope,
    list_cached_pull_requests_impl, sync_pull_requests_impl, validate_page_bounds,
};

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

impl TeamMembershipSource for ProviderPullRequestPageSource {
    fn viewer_teams(
        &self,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<ViewerTeamsOutcome>> + Send + '_>> {
        Box::pin(async move { self.connection.adapter.viewer_teams().await })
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
    let account = account_registration(connection.adapter.scope(), &connection.account)?;
    let registration = store::PullRequestCacheRegistration {
        provider_kind: account.provider_kind,
        deployment: account.deployment,
        host: account.host,
        remote_account_id: account.remote_account_id,
        credential_reference: account.credential_reference,
        login: account.login,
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

pub async fn sync_pull_requests_with_source<S: PullRequestPageSource, T: TeamMembershipSource>(
    store: &store::SqlStore,
    scope: &store::PullRequestSyncScope,
    source: &S,
    teams: &T,
    clock: &dyn Clock,
) -> Result<PrSyncSummary, Error> {
    let team_membership =
        refresh_viewer_teams(store, &scope.provider_account_id, teams, clock.unix_seconds()?)
            .await?;
    let counting_source = CountingPageSource::new(source);
    let state =
        pull_request_sync::sync_pull_requests(store, scope, &counting_source, clock).await?;
    let pages_walked = counting_source.pages_walked();
    Ok(sync_pull_requests_impl(scope, &state, pages_walked, team_membership))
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
    sync_pull_requests_with_source(store, &scope, &source, &source, clock).await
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
    list_cached_pull_requests_for_scope(store, scope, state_filter, page, limit, clock).await
}

pub async fn list_cached_pull_requests_for_provider(
    provider: &ProviderService,
    store: &store::SqlStore,
    repository: ProviderRepository,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
) -> Result<PrPageResponse, Error> {
    validate_page_bounds(page, limit)?;
    let connection = provider.connection(&repository.connection_id).await?;
    let _ = repository_identity(&connection.adapter, &repository)?;
    let scope = resolve_scope(store, &connection, &repository).await?;
    list_cached_pull_requests_impl(store, scope, state_filter, page, limit).await
}

#[tauri::command]
#[specta::specta]
pub async fn sync_pull_requests(
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    repository: ProviderRepository,
) -> Result<PrSyncSummary, IpcError> {
    sync_pull_requests_with_clock(&provider, &store, repository, &SystemClock)
        .await
        .map_err(IpcError::from)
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
    list_cached_pull_requests_for_provider(&provider, &store, repository, state_filter, page, limit)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_pull_request_details(
    store: State<'_, Arc<store::SqlStore>>,
    pr_id: String,
) -> Result<NormalizedPullRequest, IpcError> {
    get_pull_request_details_impl(&store, pr_id).await.map_err(|error| match error {
        Error::RecordNotFound { detail, .. } => IpcError::not_found(detail),
        other => IpcError::from(other),
    })
}
