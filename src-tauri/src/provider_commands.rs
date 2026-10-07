use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use gitvane_core::pr_fact_refresh::{FactRefreshConnection, FactRefreshQueue};
pub(crate) use gitvane_core::pr_fact_refresh::{
    FactRefreshEmitter, PrFactRefreshEvent, PrFactRefreshOutcome,
};
use gitvane_core::provider_adapter::{
    Adapter, AdapterCredential, RestoredAdapter, ReviewSubmission, SessionDependencies,
    account_registration, oauth_refresh_limiter, restore_adapter, review_permitted, scope_identity,
    submit_review,
};
use gitvane_core::provider_commands::{
    self as core, ProviderCommandConnection, ProviderCommandSource, ProviderFuture, profile_scope,
};
use gitvane_core::review_drafts::ConnectedAccountIdentity;
use providers::contract::{
    auth::{ApiCredentialStore, ApiToken, AuthScheme, BoundCredential, OsApiCredentialStore},
    capability::CapabilityOutcome,
    dto as domain, identity,
    time::{Clock, SystemClock},
};
use providers::oauth::attempt::SignInCompletion;
use providers::oauth::config::{OAuthClientConfig, api_origin, scopes_for, web_origin};
use providers::oauth::secret::{OAuthCredentialStore, OsOAuthCredentialStore};
use providers::oauth::session::{
    MetadataFuture, OAuthMetadataSink, OAuthSession, OAuthSessionParts,
};
use providers::transport::{
    ApiClient, HttpTransport, REPEATED_PROVIDER_PAGE, ReqwestTransport, TransportConfig,
    conditional::ValidatorCapture, origin::InstanceOrigin, pagination::PageCursor,
};
use shared_errors::Error;
use shared_types::provider::*;
use shared_types::{
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewRequest,
    ResolveRemoteBranchReviewResolution, WorkspaceReview,
};
use tauri::{AppHandle, Emitter, State};

use crate::error::IpcError;
use crate::pull_request_inbox_commands::ReconnectAccount;

const MAX_CONNECTIONS: usize = 16;
const CONNECT_PENDING_ACCOUNT: &str = "pending";
const PROVIDER_PROFILE_TABLE: &str = "provider_profiles_v1";
const ACCOUNT_NOT_REGISTERED: &str = "Provider account has no provider_account row";
pub(crate) const PROVIDER_ACCOUNT_NOT_CONNECTED: &str = "Provider account is not connected";
pub(crate) const MAX_REMOTE_BRANCH_REVIEW_PAGES: usize = 20;
const BROWSER_REVIEW_OPEN_FAILED: &str = "Could not open the pull request in your browser";
const BROWSER_ISSUE_OPEN_FAILED: &str = "Could not open the issue in your browser";
pub const PR_FACT_REFRESH_EVENT: &str = "pr-facts-refreshed";
pub(crate) fn app_fact_refresh_emitter(app: AppHandle) -> FactRefreshEmitter {
    Arc::new(move |event| {
        app.emit(PR_FACT_REFRESH_EVENT, event)
            .map_err(|_| invalid("PR fact refresh event could not be emitted"))
    })
}

pub struct Connection {
    pub(crate) account: ProviderAccount,
    pub(crate) adapter: Adapter,
    verified: tokio::sync::Mutex<bool>,
    validators_seeded: tokio::sync::OnceCell<()>,
    session: Option<Arc<OAuthSession>>,
}

impl Connection {
    pub fn new(account: ProviderAccount, adapter: Adapter, verified: bool) -> Self {
        Self {
            account,
            adapter,
            verified: tokio::sync::Mutex::new(verified),
            validators_seeded: tokio::sync::OnceCell::new(),
            session: None,
        }
    }

    fn can_review(&self) -> bool {
        review_permitted(
            self.adapter.scope().instance().kind(),
            self.session.as_ref().map(|session| session.scopes()),
        )
    }
}

impl FactRefreshConnection for Connection {
    fn account(&self) -> &ProviderAccount {
        &self.account
    }

    fn adapter(&self) -> &Adapter {
        &self.adapter
    }
}

impl ProviderCommandConnection for Connection {
    fn scope(&self) -> &identity::AccountScope {
        self.adapter.scope()
    }

    fn can_review(&self) -> bool {
        Connection::can_review(self)
    }

    fn repository<'a>(
        &'a self,
        locator: &'a identity::RepositoryLocator,
    ) -> ProviderFuture<'a, domain::RepositorySummary> {
        Box::pin(self.adapter.repository(locator))
    }

    fn issues<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        cursor: PageCursor,
        state: ProviderIssueState,
    ) -> ProviderFuture<'a, providers::transport::pagination::Page<ProviderIssue>> {
        Box::pin(self.adapter.list_issues(repository, cursor, state))
    }

    fn issue<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
    ) -> ProviderFuture<'a, ProviderIssue> {
        Box::pin(self.adapter.issue(repository, number))
    }

    fn request<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
    ) -> ProviderFuture<'a, domain::ChangeRequest> {
        Box::pin(self.adapter.request(repository, number))
    }

    fn files<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> ProviderFuture<'a, ProviderFilePage> {
        Box::pin(self.adapter.files(repository, number, cursor))
    }

    fn comments<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> ProviderFuture<'a, ProviderCommentPage> {
        Box::pin(self.adapter.comments(repository, number, cursor))
    }

    fn checks<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        request: &'a domain::ChangeRequest,
        cursor: PageCursor,
        statuses: bool,
    ) -> ProviderFuture<'a, ProviderCheckPage> {
        Box::pin(self.adapter.checks(repository, request, cursor, statuses))
    }

    fn approvals<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
    ) -> ProviderFuture<'a, CapabilityOutcome<()>> {
        Box::pin(self.adapter.approvals(repository, number))
    }

    fn job_log<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        check_id: &'a str,
        search_query: Option<&'a str>,
    ) -> ProviderFuture<'a, domain::JobLog> {
        Box::pin(self.adapter.job_log(repository, check_id, search_query))
    }
}

// see NGG-336: the one path that loads an account's persisted validators.
async fn seed_validators(sql: &store::SqlStore, connection: &Connection) -> Result<(), Error> {
    connection
        .validators_seeded
        .get_or_try_init(|| async {
            let mut records =
                sql.load_conditional_validators(connection.adapter.scope().id()).await?;
            records.sort_by_key(|record| record.stored_at());
            let captures: Vec<ValidatorCapture> = records
                .into_iter()
                .map(|record| ValidatorCapture::Stored(Box::new(record)))
                .collect();
            connection.adapter.commit_inbox_signal(&captures)
        })
        .await?;
    Ok(())
}

struct ProviderConnections {
    connections: HashMap<String, Arc<Connection>>,
    account_ids: HashMap<String, String>,
    unavailable: Vec<ProviderAccountUnavailable>,
}

async fn register_account(
    sql: &store::SqlStore,
    scope: &identity::AccountScope,
    account: &ProviderAccount,
) -> Result<String, Error> {
    let record = sql.register_provider_account(account_registration(scope, account)?).await?;
    Ok(record.id.as_str().to_string())
}

fn unregistered_connections(state: &ProviderConnections) -> Vec<Arc<Connection>> {
    state
        .connections
        .iter()
        .filter(|(connection_id, _)| !state.account_ids.contains_key(*connection_id))
        .map(|(_, connection)| Arc::clone(connection))
        .collect()
}

fn is_current_connection(state: &ProviderConnections, connection: &Arc<Connection>) -> bool {
    state
        .connections
        .get(&connection.account.connection_id)
        .is_some_and(|current| Arc::ptr_eq(current, connection))
}

fn mark_unavailable(state: &mut ProviderConnections, connection_id: &str, error: &Error) {
    state.connections.remove(connection_id);
    state.account_ids.remove(connection_id);
    state.unavailable.retain(|entry| entry.connection_id != connection_id);
    state.unavailable.push(ProviderAccountUnavailable {
        connection_id: connection_id.to_owned(),
        detail: error.to_string(),
        can_disconnect: true,
    });
    state.unavailable.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
}

fn record_registration(
    state: &mut ProviderConnections,
    connection: &Arc<Connection>,
    outcome: &Result<String, Error>,
) {
    if !is_current_connection(state, connection) {
        return;
    }
    let connection_id = &connection.account.connection_id;
    match outcome {
        Ok(provider_account_id) => {
            state.account_ids.insert(connection_id.clone(), provider_account_id.clone());
        }
        Err(error) => mark_unavailable(state, connection_id, error),
    }
}

async fn retire_previous_session(
    state: &ProviderConnections,
    connection_id: &str,
) -> Result<bool, Error> {
    match state.connections.get(connection_id).and_then(|previous| previous.session.as_ref()) {
        Some(session) => {
            session.retire().await?;
            Ok(true)
        }
        None => Ok(false),
    }
}

fn record_failed_save(
    state: &mut ProviderConnections,
    connection_id: &str,
    retired_previous: bool,
    error: &Error,
) {
    if retired_previous {
        mark_unavailable(state, connection_id, error);
    }
}

pub struct ProfileMetadataSink {
    database: Arc<store::SqlStore>,
}

impl OAuthMetadataSink for ProfileMetadataSink {
    fn record(
        &self,
        scope: identity::AccountScope,
        record: ProviderOAuthGrantRecord,
    ) -> MetadataFuture<'_> {
        let database = Arc::clone(&self.database);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let connection_id = scope.id();
                let mut profile = store::get_provider_profile(&database, &connection_id)?
                    .ok_or_else(|| invalid("Provider profile does not exist"))?;
                profile.oauth = Some(record);
                store::validate_provider_profile(&profile)?;
                store::put_provider_profile(&database, &profile)
            })
            .await
            .map_err(|_| invalid("Provider OAuth metadata task failed"))?
        })
    }
}

pub struct ProviderService {
    database: Arc<store::SqlStore>,
    sql: Arc<store::SqlStore>,
    credentials: Arc<dyn ApiCredentialStore>,
    sessions: Arc<SessionDependencies>,
    state: tokio::sync::Mutex<ProviderConnections>,
    fact_refresh: Arc<FactRefreshQueue<Connection>>,
    review_reconciliation: Arc<ReviewReconciliationQueue>,
}

type ReviewReconciliationWork = Pin<Box<dyn Future<Output = ()> + Send>>;

#[derive(Default)]
struct ReviewReconciliationQueue {
    state: tokio::sync::Mutex<ReviewReconciliationState>,
}

#[derive(Default)]
struct ReviewReconciliationState {
    in_flight: Option<tauri::async_runtime::JoinHandle<()>>,
    pending: Option<ReviewReconciliationWork>,
}

impl ReviewReconciliationQueue {
    async fn enqueue(self: &Arc<Self>, work: ReviewReconciliationWork) {
        let mut state = self.state.lock().await;
        state.pending = Some(work);
        if state.in_flight.as_ref().is_some_and(|task| !task.inner().is_finished()) {
            return;
        }
        let queue = Arc::clone(self);
        state.in_flight = Some(tauri::async_runtime::spawn(async move {
            queue.run().await;
        }));
    }

    async fn run(&self) {
        loop {
            let work = {
                let mut state = self.state.lock().await;
                match state.pending.take() {
                    Some(work) => work,
                    None => {
                        state.in_flight = None;
                        return;
                    }
                }
            };
            work.await;
        }
    }
}

impl ProviderService {
    pub async fn enqueue_review_reconciliation(
        &self,
        work: impl Future<Output = ()> + Send + 'static,
    ) {
        self.review_reconciliation.enqueue(Box::pin(work)).await;
    }

    pub fn new(database: Arc<store::SqlStore>, sql: Arc<store::SqlStore>) -> Result<Self, Error> {
        Self::deferred_with_credentials(database, sql, Arc::new(OsApiCredentialStore))
    }

    fn deferred_with_credentials(
        database: Arc<store::SqlStore>,
        sql: Arc<store::SqlStore>,
        credentials: Arc<dyn ApiCredentialStore>,
    ) -> Result<Self, Error> {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let fact_refresh = Arc::new(FactRefreshQueue::new(Arc::clone(&sql)));
        let sessions = Arc::new(SessionDependencies {
            oauth_credentials: Arc::new(OsOAuthCredentialStore),
            metadata: Arc::new(ProfileMetadataSink { database: Arc::clone(&database) }),
            refresh_limiter: oauth_refresh_limiter(Arc::clone(&clock))?,
            clock,
        });
        Ok(Self {
            database,
            sql,
            credentials,
            sessions,
            state: tokio::sync::Mutex::new(ProviderConnections {
                connections: HashMap::new(),
                account_ids: HashMap::new(),
                unavailable: Vec::new(),
            }),
            fact_refresh,
            review_reconciliation: Arc::new(ReviewReconciliationQueue::default()),
        })
    }

    pub fn with_credentials(
        database: Arc<store::SqlStore>,
        sql: Arc<store::SqlStore>,
        credentials: Arc<dyn ApiCredentialStore>,
    ) -> Result<Self, Error> {
        Self::with_stores(database, sql, credentials, Arc::new(OsOAuthCredentialStore))
    }

    pub fn with_stores(
        database: Arc<store::SqlStore>,
        sql: Arc<store::SqlStore>,
        credentials: Arc<dyn ApiCredentialStore>,
        oauth_credentials: Arc<dyn OAuthCredentialStore>,
    ) -> Result<Self, Error> {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let fact_refresh = Arc::new(FactRefreshQueue::new(Arc::clone(&sql)));
        let sessions = Arc::new(SessionDependencies {
            oauth_credentials,
            metadata: Arc::new(ProfileMetadataSink { database: Arc::clone(&database) }),
            refresh_limiter: oauth_refresh_limiter(Arc::clone(&clock))?,
            clock,
        });
        let loaded = store::list_provider_profiles(&database)?;
        let restored =
            restore_connections(loaded, credentials.as_ref(), &sessions, &HashMap::new())?;
        Ok(Self {
            database,
            sql,
            credentials,
            sessions,
            state: tokio::sync::Mutex::new(restored),
            fact_refresh,
            review_reconciliation: Arc::new(ReviewReconciliationQueue::default()),
        })
    }

    pub async fn accounts(&self) -> Result<ProviderAccountListing, Error> {
        loop {
            let pending = {
                let state = self.state.lock().await;
                let pending = unregistered_connections(&state);
                if pending.is_empty() {
                    return account_listing(&state);
                }
                pending
            };
            let mut outcomes = Vec::with_capacity(pending.len());
            for connection in pending {
                let outcome =
                    register_account(&self.sql, connection.adapter.scope(), &connection.account)
                        .await;
                outcomes.push((connection, outcome));
            }
            let mut state = self.state.lock().await;
            for (connection, outcome) in &outcomes {
                record_registration(&mut state, connection, outcome);
            }
        }
    }

    pub async fn restore(&self) -> Result<ProviderAccountListing, Error> {
        {
            let mut state = self.state.lock().await;
            let existing = state.connections.clone();
            let database = Arc::clone(&self.database);
            let loaded =
                tokio::task::spawn_blocking(move || store::list_provider_profiles(&database))
                    .await
                    .map_err(|_| invalid("Provider restoration task failed"))??;
            let credentials = Arc::clone(&self.credentials);
            let sessions = Arc::clone(&self.sessions);
            let mut restored = tokio::task::spawn_blocking(move || {
                restore_connections(loaded, credentials.as_ref(), &sessions, &existing)
            })
            .await
            .map_err(|_| invalid("Provider restoration task failed"))??;
            restored.account_ids = retained_account_ids(&state, &restored);
            *state = restored;
            let restored: Vec<Arc<Connection>> = state.connections.values().cloned().collect();
            for connection in restored {
                if let Err(error) = seed_validators(&self.sql, &connection).await {
                    mark_unavailable(&mut state, &connection.account.connection_id, &error);
                }
            }
        }
        self.accounts().await
    }

    pub(crate) async fn enqueue_fact_refresh_for_account(
        self: &Arc<Self>,
        provider_account_id: String,
        emit: FactRefreshEmitter,
    ) {
        let connection = {
            let state = self.state.lock().await;
            state
                .connections
                .values()
                .find(|connection| {
                    state.account_ids.get(&connection.account.connection_id).map(String::as_str)
                        == Some(provider_account_id.as_str())
                })
                .cloned()
        };
        match connection {
            Some(connection) => {
                self.fact_refresh.enqueue(provider_account_id, connection, emit).await;
            }
            None => {
                if let Err(error) = emit(PrFactRefreshEvent {
                    provider_account_id,
                    outcome: PrFactRefreshOutcome::SyncFailed {
                        error_code: Some(
                            Error::Validation { reason: PROVIDER_ACCOUNT_NOT_CONNECTED.to_owned() }
                                .code()
                                .to_owned(),
                        ),
                    },
                }) {
                    eprintln!("PR fact refresh event failed: {error}");
                }
            }
        }
    }

    pub(crate) async fn connection(&self, id: &str) -> Result<Arc<Connection>, Error> {
        let connection = self
            .state
            .lock()
            .await
            .connections
            .get(id)
            .cloned()
            .ok_or_else(|| invalid(PROVIDER_ACCOUNT_NOT_CONNECTED))?;
        {
            let mut verified = connection.verified.lock().await;
            if !*verified {
                connection.adapter.verify_connection().await?;
                *verified = true;
            }
        }
        seed_validators(&self.sql, &connection).await?;
        Ok(connection)
    }

    // NGG-345: no verify_connection call; safe on a mismatch-check path.
    pub(crate) async fn connected_account_identity_from_connection(
        &self,
        id: &str,
    ) -> Result<ConnectedAccountIdentity, Error> {
        let connection = self
            .state
            .lock()
            .await
            .connections
            .get(id)
            .cloned()
            .ok_or_else(|| invalid(PROVIDER_ACCOUNT_NOT_CONNECTED))?;
        scope_identity(connection.adapter.scope())
    }

    pub(crate) async fn registered_connected_account_identity(
        &self,
        connection_id: &str,
    ) -> Result<(ConnectedAccountIdentity, store::RecordId), Error> {
        let state = self.state.lock().await;
        let connection = state
            .connections
            .get(connection_id)
            .ok_or_else(|| invalid(PROVIDER_ACCOUNT_NOT_CONNECTED))?;
        let provider_account_id = state
            .account_ids
            .get(connection_id)
            .ok_or_else(|| invalid(PROVIDER_ACCOUNT_NOT_CONNECTED))?;
        Ok((
            scope_identity(connection.adapter.scope())?,
            store::RecordId::parse(provider_account_id)?,
        ))
    }

    pub(crate) async fn connected_account_id(&self, connection_id: &str) -> Option<String> {
        let state = self.state.lock().await;
        state.account_ids.get(connection_id).cloned()
    }

    pub(crate) async fn require_registered_provider_account(
        &self,
        provider_account_id: &str,
    ) -> Result<store::RecordId, Error> {
        let state = self.state.lock().await;
        if state.account_ids.iter().any(|(connection_id, stored)| {
            stored == provider_account_id && state.connections.contains_key(connection_id)
        }) {
            return store::RecordId::parse(provider_account_id);
        }
        Err(invalid(PROVIDER_ACCOUNT_NOT_CONNECTED))
    }

    pub(crate) async fn require_connection_registered_account(
        &self,
        connection_id: &str,
        provider_account_id: &store::RecordId,
    ) -> Result<(), Error> {
        let state = self.state.lock().await;
        match state.account_ids.get(connection_id) {
            Some(registered) if registered == provider_account_id.as_str() => Ok(()),
            _ => Err(invalid(PROVIDER_ACCOUNT_NOT_CONNECTED)),
        }
    }

    pub(crate) async fn resolve_live_remote_branch_review(
        &self,
        provider_account_id: &store::RecordId,
        repository: ProviderRepository,
        source_branch: &str,
        observed_head_oid: &str,
    ) -> Result<ResolveRemoteBranchReviewResolution, Error> {
        let connection = {
            let state = self.state.lock().await;
            match (
                state.connections.get(&repository.connection_id),
                state.account_ids.get(&repository.connection_id),
            ) {
                (Some(connection), Some(registered))
                    if registered == provider_account_id.as_str() =>
                {
                    Arc::clone(connection)
                }
                _ => {
                    return Ok(remote_branch_review_unavailable(
                        RemoteBranchReviewUnavailableReason::DisconnectedAccount,
                    ));
                }
            }
        };
        let identity = core::repository_identity(connection.adapter.scope(), &repository)?;
        let mut cursor = PageCursor::First;
        let mut observed_cursors = BTreeSet::new();
        let mut matching_numbers = BTreeSet::new();
        let mut matching_fork = false;

        for page_number in 0..MAX_REMOTE_BRANCH_REVIEW_PAGES {
            let page = match connection.adapter.requests(&identity, cursor).await {
                Ok(page) => page,
                Err(Error::Validation { reason }) if reason == REPEATED_PROVIDER_PAGE => {
                    return Ok(remote_branch_review_unavailable(
                        RemoteBranchReviewUnavailableReason::RepeatedInventoryCursor,
                    ));
                }
                Err(error) => return Err(error),
            };
            for request in page.items {
                if request.state != domain::ChangeRequestState::Open
                    || request.source.ref_name != source_branch
                    || request.head_oid != observed_head_oid
                {
                    continue;
                }
                if request.from_fork {
                    matching_fork = true;
                } else {
                    matching_numbers.insert(request.number);
                }
            }
            let Some(next) = page.next else {
                return self
                    .finish_remote_branch_review(
                        provider_account_id,
                        repository,
                        matching_numbers,
                        matching_fork,
                    )
                    .await;
            };
            if page_number + 1 == MAX_REMOTE_BRANCH_REVIEW_PAGES {
                return Ok(remote_branch_review_unavailable(
                    RemoteBranchReviewUnavailableReason::InventoryTruncated,
                ));
            }
            let next = next.to_string();
            if !observed_cursors.insert(next.clone()) {
                return Ok(remote_branch_review_unavailable(
                    RemoteBranchReviewUnavailableReason::RepeatedInventoryCursor,
                ));
            }
            cursor = match PageCursor::from_next(&next) {
                Ok(cursor) => cursor,
                Err(_) => {
                    return Ok(remote_branch_review_unavailable(
                        RemoteBranchReviewUnavailableReason::InvalidInventoryCursor,
                    ));
                }
            };
        }
        Ok(remote_branch_review_unavailable(
            RemoteBranchReviewUnavailableReason::InventoryTruncated,
        ))
    }

    async fn finish_remote_branch_review(
        &self,
        provider_account_id: &store::RecordId,
        repository: ProviderRepository,
        matching_numbers: BTreeSet<u64>,
        matching_fork: bool,
    ) -> Result<ResolveRemoteBranchReviewResolution, Error> {
        if self
            .require_connection_registered_account(&repository.connection_id, provider_account_id)
            .await
            .is_err()
        {
            return Ok(remote_branch_review_unavailable(
                RemoteBranchReviewUnavailableReason::DisconnectedAccount,
            ));
        }
        if matching_fork {
            return Ok(remote_branch_review_unavailable(
                RemoteBranchReviewUnavailableReason::ForkPullRequest,
            ));
        }
        if matching_numbers.is_empty() {
            return Ok(remote_branch_review_unavailable(
                RemoteBranchReviewUnavailableReason::NoMatchingOpenPullRequest,
            ));
        }
        if matching_numbers.iter().nth(1).is_none() {
            let number = matching_numbers
                .iter()
                .next()
                .copied()
                .ok_or_else(|| invalid("Matching pull request inventory was empty"))?;
            return Ok(ResolveRemoteBranchReviewResolution::Resolved {
                review: WorkspaceReview {
                    connection_id: repository.connection_id,
                    remote_id: repository.remote_id,
                    full_path: repository.full_path,
                    number,
                },
            });
        }
        Ok(remote_branch_review_unavailable(
            RemoteBranchReviewUnavailableReason::AmbiguousMatchingPullRequests,
        ))
    }

    pub(crate) async fn registered_inbox_accounts(
        &self,
    ) -> Result<Vec<crate::pull_request_inbox_commands::InboxAccountId>, Error> {
        let state = self.state.lock().await;
        let mut accounts = Vec::with_capacity(state.account_ids.len());
        for (connection_id, provider_account_id) in &state.account_ids {
            if !state.connections.contains_key(connection_id) {
                return Err(invalid("Registered provider account has no connection"));
            }
            accounts.push(crate::pull_request_inbox_commands::InboxAccountId {
                connection_id: connection_id.clone(),
                provider_account_id: store::RecordId::parse(provider_account_id)?,
            });
        }
        accounts.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
        Ok(accounts)
    }

    pub(crate) async fn review_capture_connection(
        &self,
        connection_id: &str,
    ) -> Result<Arc<Connection>, Error> {
        self.state
            .lock()
            .await
            .connections
            .get(connection_id)
            .cloned()
            .ok_or_else(|| invalid(PROVIDER_ACCOUNT_NOT_CONNECTED))
    }

    #[cfg(test)]
    pub(crate) async fn install_test_connection(
        &self,
        connection: Arc<Connection>,
        provider_account_id: store::RecordId,
    ) {
        let connection_id = connection.account.connection_id.clone();
        let mut state = self.state.lock().await;
        state.connections.insert(connection_id.clone(), connection);
        state.account_ids.insert(connection_id, provider_account_id.as_str().to_owned());
    }

    #[cfg(test)]
    pub(crate) async fn disconnect_test_connection(
        &self,
        connection_id: &str,
    ) -> Result<(), Error> {
        let mut state = self.state.lock().await;
        if state.connections.remove(connection_id).is_none() {
            return Err(invalid(PROVIDER_ACCOUNT_NOT_CONNECTED));
        }
        if let Some(account_id) = state.account_ids.remove(connection_id) {
            self.fact_refresh.cancel(&account_id).await;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) async fn install_unregistered_test_connection(&self, connection: Arc<Connection>) {
        let connection_id = connection.account.connection_id.clone();
        self.state.lock().await.connections.insert(connection_id, connection);
    }

    // see NGG-329: a restored profile without a live connection must be
    // reconnected; one never registered is reported without an account id.
    pub async fn reconnect_required(&self) -> Result<Vec<ReconnectAccount>, Error> {
        let (connected, unavailable) = {
            let state = self.state.lock().await;
            let connected: Vec<String> = state.connections.keys().cloned().collect();
            let unavailable: Vec<String> =
                state.unavailable.iter().map(|entry| entry.connection_id.clone()).collect();
            (connected, unavailable)
        };
        let database = Arc::clone(&self.database);
        let loaded = tokio::task::spawn_blocking(move || store::list_provider_profiles(&database))
            .await
            .map_err(|_| invalid("Provider profile listing task failed"))??;
        let mut accounts = Vec::new();
        for profile in loaded.profiles {
            let connection_id = &profile.account.connection_id;
            if connected.contains(connection_id) || !unavailable.contains(connection_id) {
                continue;
            }
            accounts.push(ReconnectAccount {
                connection_id: connection_id.clone(),
                provider_account_id: self.registered_account_id(&profile).await?,
            });
        }
        accounts.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
        Ok(accounts)
    }

    // see NGG-329: a profile the store accepts but the provider parser rejects
    // was never registered; its parse failure is already its unavailable row.
    async fn registered_account_id(
        &self,
        profile: &ProviderProfile,
    ) -> Result<Option<store::RecordId>, Error> {
        let identity = match profile_scope(profile).and_then(|scope| scope_identity(&scope)) {
            Ok(identity) => identity,
            Err(Error::Validation { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        let registered = self
            .sql
            .find_provider_account_by_natural_key(
                identity.provider_kind,
                identity.host,
                identity.origin.canonical(),
                identity.remote_account_id,
            )
            .await?;
        Ok(registered.map(|record| record.id))
    }

    fn connect_transport(
        request: &ProviderConnectRequest,
    ) -> Result<Arc<dyn HttpTransport>, Error> {
        let config = TransportConfig {
            proxy: request.proxy.clone(),
            trusted_root_pem: request
                .trusted_root_pem
                .iter()
                .map(|pem| pem.as_bytes().to_vec())
                .collect(),
            ..TransportConfig::default()
        };
        let transport: Arc<dyn HttpTransport> = Arc::new(ReqwestTransport::new(config)?);
        Ok(transport)
    }

    async fn connect_with_transport(
        &self,
        request: ProviderConnectRequest,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<ProviderAccountView, Error> {
        let kind = request.kind;
        let deployment = request.deployment;
        let api = InstanceOrigin::parse(&request.api_origin)?;
        let web = InstanceOrigin::parse(&request.web_origin)?;
        let instance = identity::ProviderInstance::new(kind, deployment, api.clone(), web);
        let scope = identity::AccountScope::new(
            instance,
            identity::AccountId::new(CONNECT_PENDING_ACCOUNT)?,
        );
        let scheme = match (kind, request.token_kind) {
            (identity::ProviderKind::GitLab, ProviderTokenKind::PersonalAccess) => {
                AuthScheme::GitLabPrivateToken
            }
            _ => AuthScheme::Bearer,
        };
        let token = ApiToken::from_secret(request.token.into_bytes())?;
        let credential = BoundCredential::new(scope, api, scheme, token)?;
        let (client, login) = ApiClient::new(credential, transport)?.authenticate().await?;
        let adapter = Adapter::for_kind(kind, client)?;
        let version = adapter.verify_connection().await?;
        let scope = adapter.scope();
        let account = ProviderAccount {
            connection_id: scope.id(),
            kind: request.kind,
            deployment: request.deployment,
            account_id: scope.account().as_str().to_string(),
            login,
            api_origin: scope.instance().origin().canonical(),
            web_origin: scope.instance().web_origin().canonical(),
            server_version: version.release().map(str::to_string),
        };
        let profile = ProviderProfile {
            account: account.clone(),
            token_kind: request.token_kind,
            proxy: request.proxy,
            trusted_root_pem: request.trusted_root_pem,
            oauth: None,
        };
        store::validate_provider_profile(&profile)?;
        let connection = Arc::new(Connection {
            account: account.clone(),
            adapter,
            verified: tokio::sync::Mutex::new(true),
            validators_seeded: tokio::sync::OnceCell::new(),
            session: None,
        });
        seed_validators(&self.sql, &connection).await?;
        {
            let mut state = self.state.lock().await;
            if state.connections.len() >= MAX_CONNECTIONS
                && !state.connections.contains_key(&account.connection_id)
            {
                return Err(invalid("Provider account limit reached"));
            }
            let retired_previous = retire_previous_session(&state, &account.connection_id).await?;
            let persist = Arc::clone(&connection);
            let database = Arc::clone(&self.database);
            let credentials = Arc::clone(&self.credentials);
            let oauth_credentials = Arc::clone(&self.sessions.oauth_credentials);
            let saved = tokio::task::spawn_blocking(move || {
                persist_pat_profile_with_credential(
                    &database,
                    &profile,
                    oauth_credentials.as_ref(),
                    || persist.adapter.save(credentials.as_ref()),
                )
            })
            .await
            .map_err(|_| {
                invalid("Provider credential task failed; reconnect to inspect saved state")
            })
            .and_then(|saved| saved);
            if let Err(error) = saved {
                record_failed_save(&mut state, &account.connection_id, retired_previous, &error);
                return Err(error);
            }
            install_connection(&mut state, Arc::clone(&connection));
        }
        let provider_account_id = self.register_connection(&connection).await?;
        Ok(ProviderAccountView::new(account, provider_account_id))
    }

    async fn register_connection(&self, connection: &Arc<Connection>) -> Result<String, Error> {
        let outcome =
            register_account(&self.sql, connection.adapter.scope(), &connection.account).await;
        record_registration(&mut *self.state.lock().await, connection, &outcome);
        outcome
    }

    pub async fn connect_oauth(
        &self,
        completion: SignInCompletion,
    ) -> Result<ProviderAccountView, Error> {
        let transport: Arc<dyn HttpTransport> =
            Arc::new(ReqwestTransport::new(TransportConfig::default())?);
        self.connect_oauth_with_transport(completion, transport).await
    }

    async fn connect_oauth_with_transport(
        &self,
        completion: SignInCompletion,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<ProviderAccountView, Error> {
        let kind = completion.kind;
        let api = InstanceOrigin::parse(api_origin(kind))?;
        let web = InstanceOrigin::parse(web_origin(kind))?;
        let instance =
            identity::ProviderInstance::new(kind, identity::Deployment::Cloud, api.clone(), web);
        let pending = identity::AccountScope::new(
            instance,
            identity::AccountId::new(CONNECT_PENDING_ACCOUNT)?,
        );
        let token = completion.token.access.to_api_token()?;
        let credential = BoundCredential::new(pending, api, AuthScheme::Bearer, token)?;
        let (client, login) =
            ApiClient::new(credential, Arc::clone(&transport))?.authenticate().await?;
        let scope = client.scope().clone();
        let prepared = OAuthSession::prepare(
            OAuthSessionParts {
                scope: scope.clone(),
                config: OAuthClientConfig::new(kind, &completion.client_id)?,
                grant: completion.grant,
                scopes: scopes_for(kind, completion.scope_profile),
                credentials: Arc::clone(&self.sessions.oauth_credentials),
                metadata: Arc::clone(&self.sessions.metadata),
                transport: Arc::clone(&transport),
                clock: Arc::clone(&self.sessions.clock),
                refresh_limiter: Arc::clone(&self.sessions.refresh_limiter),
            },
            completion.token,
        )?;
        let adapter = Adapter::for_kind(kind, client)?;
        let version = adapter.verify_connection().await?;
        let account = ProviderAccount {
            connection_id: scope.id(),
            kind,
            deployment: ProviderDeployment::Cloud,
            account_id: scope.account().as_str().to_owned(),
            login,
            api_origin: scope.instance().origin().canonical(),
            web_origin: scope.instance().web_origin().canonical(),
            server_version: version.release().map(str::to_string),
        };
        let session = Arc::new(prepared.session);
        let credential = BoundCredential::new(
            scope.clone(),
            scope.instance().origin().clone(),
            AuthScheme::Bearer,
            prepared.token,
        )?;
        let client = ApiClient::new(credential, transport)?.with_session(session.clone())?;
        let adapter = Adapter::for_kind(kind, client)?;
        let profile = ProviderProfile {
            account: account.clone(),
            token_kind: ProviderTokenKind::OAuth,
            proxy: None,
            trusted_root_pem: None,
            oauth: Some(prepared.record),
        };
        store::validate_provider_profile(&profile)?;
        let connection = Arc::new(Connection {
            account: account.clone(),
            adapter,
            verified: tokio::sync::Mutex::new(true),
            validators_seeded: tokio::sync::OnceCell::new(),
            session: Some(session),
        });
        seed_validators(&self.sql, &connection).await?;
        let publication = {
            let mut state = self.state.lock().await;
            if state.connections.len() >= MAX_CONNECTIONS
                && !state.connections.contains_key(&account.connection_id)
            {
                return Err(invalid("Provider account limit reached"));
            }
            store::preflight_provider_profile(&self.database, &profile)?;
            let publication = completion.publication.acquire().await?;
            let retired_previous = retire_previous_session(&state, &account.connection_id).await?;
            let database = Arc::clone(&self.database);
            let credentials = Arc::clone(&self.sessions.oauth_credentials);
            let envelope = prepared.envelope;
            let saved = tokio::task::spawn_blocking(move || {
                persist_profile_with_credential(&database, &profile, || {
                    credentials.save(&scope, &envelope)
                })
            })
            .await
            .map_err(|_| {
                invalid("Provider credential task failed; reconnect to inspect saved state")
            })
            .and_then(|saved| saved);
            if let Err(error) = saved {
                record_failed_save(&mut state, &account.connection_id, retired_previous, &error);
                return Err(error);
            }
            install_connection(&mut state, Arc::clone(&connection));
            publication
        };
        let provider_account_id = self.register_connection(&connection).await?;
        let view = ProviderAccountView::new(account, provider_account_id);
        publication.complete(view.clone()).await;
        Ok(view)
    }

    pub async fn disconnect(&self, id: &str) -> Result<(), Error> {
        let mut state = self.state.lock().await;
        let provider_account_id = state.account_ids.get(id).cloned();
        if let Some(connection) = state.connections.get(id)
            && let Some(session) = &connection.session
            && let Err(error) = session.disconnect().await
        {
            return Err(error);
        }
        if let Err(error) = self.sql.delete_conditional_validators_for_scope(id.to_string()).await {
            if state.connections.get(id).is_some_and(|connection| connection.session.is_some()) {
                mark_unavailable(&mut state, id, &error);
                if let Some(account_id) = &provider_account_id {
                    self.fact_refresh.cancel(account_id).await;
                }
            }
            return Err(error);
        }
        let database = Arc::clone(&self.database);
        let credentials = Arc::clone(&self.credentials);
        let oauth = Arc::clone(&self.sessions.oauth_credentials);
        let id_owned = id.to_string();
        let result = tokio::task::spawn_blocking(move || {
            let profile = store::get_provider_profile(&database, &id_owned)?
                .ok_or_else(|| invalid("Provider profile does not exist"))?;
            let scope = profile_scope(&profile)?;
            credentials.disconnect(&scope)?;
            if profile.oauth.is_some() {
                oauth.disconnect(&scope)?;
            }
            store::remove_provider_profile(&database, &id_owned).map_err(|error| Error::Store {
                operation: "remove_provider_profile_after_credential",
                table: PROVIDER_PROFILE_TABLE.into(),
                detail: format!(
                    "Credential removed, but profile removal failed; retry disconnect: {error}"
                ),
            })
        })
        .await
        .map_err(|_| invalid("Provider disconnect task failed; retry to inspect saved state"))?;
        state.connections.remove(id);
        state.account_ids.remove(id);
        if let Some(account_id) = &provider_account_id {
            self.fact_refresh.cancel(account_id).await;
        }
        state.unavailable.retain(|entry| entry.connection_id != id);
        if let Err(error) = result {
            state.unavailable.push(ProviderAccountUnavailable {
                connection_id: id.to_owned(),
                detail: error.to_string(),
                can_disconnect: true,
            });
            return Err(error);
        }
        Ok(())
    }
}

impl ProviderCommandSource for ProviderService {
    fn connection<'a>(
        &'a self,
        id: &'a str,
    ) -> ProviderFuture<'a, Arc<dyn ProviderCommandConnection>> {
        Box::pin(async move {
            let connection: Arc<dyn ProviderCommandConnection> =
                ProviderService::connection(self, id).await?;
            Ok(connection)
        })
    }

    fn registered_account_id<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> ProviderFuture<'a, store::RecordId> {
        Box::pin(async move {
            let (_, account_id) = self.registered_connected_account_identity(connection_id).await?;
            Ok(account_id)
        })
    }

    fn cached_repository_path(
        &self,
        account_id: store::RecordId,
        remote_id: String,
    ) -> ProviderFuture<'_, String> {
        Box::pin(async move {
            let repository = self
                .sql
                .find_provider_repository_by_remote_id(account_id, remote_id)
                .await?
                .ok_or_else(|| invalid(core::BROWSER_REVIEW_TARGET_NOT_CACHED))?;
            Ok(repository.full_path)
        })
    }

    fn require_registered_account<'a>(
        &'a self,
        connection_id: &'a str,
        account_id: &'a store::RecordId,
    ) -> ProviderFuture<'a, ()> {
        Box::pin(self.require_connection_registered_account(connection_id, account_id))
    }

    fn submit_review(
        &self,
        repository: ProviderRepository,
        number: u64,
        expected_head: String,
        verdict: domain::ReviewVerdict,
        body: String,
    ) -> ProviderFuture<'_, ProviderReviewReceipt> {
        Box::pin(submit_review_to_provider(
            self,
            repository,
            ReviewSubmission {
                number,
                expected_head,
                expected_base: None,
                verdict,
                body,
                comments: Vec::new(),
            },
        ))
    }
}

fn persist_pat_profile_with_credential(
    database: &store::SqlStore,
    profile: &ProviderProfile,
    oauth_credentials: &dyn OAuthCredentialStore,
    save_credential: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let previous = store::get_provider_profile(database, &profile.account.connection_id)?;
    let previous_scope = match previous.filter(|value| value.oauth.is_some()) {
        Some(value) => Some(profile_scope(&value)?),
        None => None,
    };
    persist_profile_with_credential(database, profile, || {
        save_credential()?;
        if let Some(scope) = previous_scope {
            oauth_credentials.disconnect(&scope).map_err(|_| Error::Store {
                operation: "replace_oauth_credential",
                table: PROVIDER_PROFILE_TABLE.into(),
                detail: "New credential saved, but previous OAuth credential removal failed; reconnect or disconnect to retry".into(),
            })?;
        }
        Ok(())
    })
}

fn persist_profile_with_credential(
    database: &store::SqlStore,
    profile: &ProviderProfile,
    save_credential: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    store::preflight_provider_profile(database, profile)?;
    save_credential()?;
    store::put_provider_profile(database, profile).map_err(|error| Error::Store {
        operation: "save_provider_profile_after_credential",
        table: PROVIDER_PROFILE_TABLE.into(),
        detail: format!(
            "Credential saved, but profile persistence failed; reconnect to retry: {error}"
        ),
    })
}

fn retained_account_ids(
    previous: &ProviderConnections,
    restored: &ProviderConnections,
) -> HashMap<String, String> {
    previous
        .account_ids
        .iter()
        .filter(|(connection_id, _)| {
            match (
                restored.connections.get(*connection_id),
                previous.connections.get(*connection_id),
            ) {
                (Some(current), Some(earlier)) => Arc::ptr_eq(current, earlier),
                _ => false,
            }
        })
        .map(|(connection_id, provider_account_id)| {
            (connection_id.clone(), provider_account_id.clone())
        })
        .collect()
}

fn install_connection(state: &mut ProviderConnections, connection: Arc<Connection>) {
    let connection_id = connection.account.connection_id.clone();
    state.unavailable.retain(|entry| entry.connection_id != connection_id);
    state.account_ids.remove(&connection_id);
    state.connections.insert(connection_id, connection);
}

fn account_listing(state: &ProviderConnections) -> Result<ProviderAccountListing, Error> {
    let mut accounts = state
        .connections
        .values()
        .map(|connection| {
            let provider_account_id = state
                .account_ids
                .get(&connection.account.connection_id)
                .cloned()
                .ok_or_else(|| invalid(ACCOUNT_NOT_REGISTERED))?;
            Ok(ProviderAccountView::new(connection.account.clone(), provider_account_id))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    accounts.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
    Ok(ProviderAccountListing { accounts, unavailable: state.unavailable.clone() })
}

fn restore_connection(
    profile: &ProviderProfile,
    credentials: &dyn ApiCredentialStore,
    sessions: &Arc<SessionDependencies>,
) -> Result<Arc<Connection>, Error> {
    let RestoredAdapter { adapter, session } =
        restore_adapter(profile, AdapterCredential::Stored { credentials, sessions })?;
    Ok(Arc::new(Connection {
        account: profile.account.clone(),
        adapter,
        verified: tokio::sync::Mutex::new(false),
        validators_seeded: tokio::sync::OnceCell::new(),
        session,
    }))
}

fn restore_connections(
    loaded: store::ProviderProfileLoad,
    credentials: &dyn ApiCredentialStore,
    sessions: &Arc<SessionDependencies>,
    existing: &HashMap<String, Arc<Connection>>,
) -> Result<ProviderConnections, Error> {
    let mut state = ProviderConnections {
        connections: HashMap::new(),
        account_ids: HashMap::new(),
        unavailable: loaded
            .unavailable
            .into_iter()
            .map(|entry| ProviderAccountUnavailable {
                connection_id: entry.connection_id,
                detail: entry.error.to_string(),
                can_disconnect: false,
            })
            .collect(),
    };
    for profile in loaded.profiles {
        let connection_id = profile.account.connection_id.clone();
        if let Some(connection) = existing.get(&connection_id) {
            state.connections.insert(connection_id, Arc::clone(connection));
            continue;
        }
        match restore_connection(&profile, credentials, sessions) {
            Ok(connection) => {
                state.connections.insert(profile.account.connection_id.clone(), connection);
            }
            Err(error) => state.unavailable.push(ProviderAccountUnavailable {
                connection_id: profile.account.connection_id,
                detail: error.to_string(),
                can_disconnect: true,
            }),
        }
    }
    state.unavailable.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
    Ok(state)
}

#[tauri::command]
#[specta::specta]
pub async fn connect_provider(
    state: State<'_, Arc<ProviderService>>,
    app: AppHandle,
    request: ProviderConnectRequest,
) -> Result<ProviderAccountView, IpcError> {
    let transport = ProviderService::connect_transport(&request).map_err(IpcError::from)?;
    connect_provider_with_transport(
        state.inner(),
        request,
        transport,
        app_fact_refresh_emitter(app),
    )
    .await
    .map_err(IpcError::from)
}

async fn connect_provider_with_transport(
    service: &Arc<ProviderService>,
    request: ProviderConnectRequest,
    transport: Arc<dyn HttpTransport>,
    emit: FactRefreshEmitter,
) -> Result<ProviderAccountView, Error> {
    let account = service.connect_with_transport(request, transport).await?;
    service.enqueue_fact_refresh_for_account(account.provider_account_id.clone(), emit).await;
    Ok(account)
}

#[tauri::command]
#[specta::specta]
pub async fn list_provider_accounts(
    state: State<'_, Arc<ProviderService>>,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
    credentials: State<'_, Arc<dyn crate::ipc::dispatch::RepositoryCredentials>>,
    service: State<'_, Arc<crate::review_repository::ReviewRepositoryService>>,
    queue: State<'_, Arc<workspace_runtime::review_precompute::ReviewPrecomputeQueue>>,
) -> Result<ProviderAccountListing, IpcError> {
    let listing = state.restore().await.map_err(IpcError::from)?;
    let emit = app_fact_refresh_emitter(app);
    for account in &listing.accounts {
        state
            .inner()
            .enqueue_fact_refresh_for_account(
                account.provider_account_id.clone(),
                Arc::clone(&emit),
            )
            .await;
    }
    let provider = Arc::clone(state.inner());
    let store = Arc::clone(store.inner());
    let credentials = Arc::clone(credentials.inner());
    let service = Arc::clone(service.inner());
    let queue = Arc::clone(queue.inner());
    let accounts = listing.clone();
    state
        .enqueue_review_reconciliation(async move {
            if let Err(error) = crate::pull_request_commands::reconcile_cached_review_precomputes(
                &accounts,
                store,
                &queue,
                provider,
                credentials,
                service,
            )
            .await
            {
                eprintln!("cached review precompute reconciliation failed: {error}");
            }
        })
        .await;
    Ok(listing)
}

#[tauri::command]
#[specta::specta]
pub async fn disconnect_provider(
    state: State<'_, Arc<ProviderService>>,
    queue: State<'_, Arc<workspace_runtime::review_precompute::ReviewPrecomputeQueue>>,
    gate: State<'_, Arc<crate::pull_request_inbox_commands::PullRequestInboxGate>>,
    connection_id: String,
) -> Result<(), IpcError> {
    if let Some(account_id) = state.connected_account_id(&connection_id).await {
        queue.cancel_account(&account_id).map_err(IpcError::from)?;
    }
    let disconnected = state.disconnect(&connection_id).await;
    if state.connected_account_id(&connection_id).await.is_none() {
        gate.retire_account(&connection_id).await;
    }
    disconnected.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn map_provider_repository(
    state: State<'_, Arc<ProviderService>>,
    connection_id: String,
    full_path: String,
) -> Result<ProviderRepository, IpcError> {
    core::map_provider_repository_impl(&**state, connection_id, full_path)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_provider_issues(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    cursor: Option<String>,
    issue_state: ProviderIssueState,
) -> Result<ProviderIssuePage, IpcError> {
    core::list_provider_issues_impl(&**state, repository, cursor, issue_state)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_provider_issue(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    number: u64,
) -> Result<ProviderIssue, IpcError> {
    core::get_provider_issue_impl(&**state, repository, number).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn open_provider_issue_in_browser(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    number: u64,
) -> Result<(), IpcError> {
    let url = core::provider_issue_browser_url_impl(&**state, repository, number)
        .await
        .map_err(IpcError::from)?;
    tauri_plugin_opener::open_url(url, None::<&str>)
        .map_err(|_| Error::Ipc { detail: BROWSER_ISSUE_OPEN_FAILED.to_owned() })?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn open_change_request_in_browser(
    state: State<'_, Arc<ProviderService>>,
    connection_id: String,
    remote_id: String,
    number: u64,
) -> Result<(), IpcError> {
    open_change_request_in_browser_impl(&state, connection_id, remote_id, number).await
}

async fn open_change_request_in_browser_impl(
    state: &ProviderService,
    connection_id: String,
    remote_id: String,
    number: u64,
) -> Result<(), IpcError> {
    let url = core::change_request_browser_url_impl(state, connection_id, remote_id, number)
        .await
        .map_err(IpcError::from)?;
    tauri_plugin_opener::open_url(url, None::<&str>)
        .map_err(|_| Error::Ipc { detail: BROWSER_REVIEW_OPEN_FAILED.to_owned() })?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn check_start_pull_request(
    request: ResolveRemoteBranchReviewRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<(), IpcError> {
    crate::repository_provider_link_commands::start_pull_request_url_impl(
        store.inner(),
        &provider,
        request,
    )
    .await?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn start_pull_request_in_browser(
    request: ResolveRemoteBranchReviewRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<(), IpcError> {
    let url = crate::repository_provider_link_commands::start_pull_request_url_impl(
        store.inner(),
        &provider,
        request,
    )
    .await?;
    tauri_plugin_opener::open_url(url, None::<&str>)
        .map_err(|_| Error::Ipc { detail: BROWSER_REVIEW_OPEN_FAILED.to_owned() })?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn get_provider_review(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    number: u64,
) -> Result<ProviderReviewDetail, IpcError> {
    core::get_provider_review_impl(&**state, repository, number).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn load_provider_review_page(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    number: u64,
    expected_head: String,
    section: ProviderReviewSection,
    cursor: String,
) -> Result<ProviderReviewPage, IpcError> {
    core::load_provider_review_page_impl(
        &**state,
        repository,
        number,
        expected_head,
        section,
        cursor,
    )
    .await
    .map_err(IpcError::from)
}

pub(crate) async fn submit_review_to_provider(
    state: &ProviderService,
    repository: shared_types::provider::ProviderRepository,
    submission: ReviewSubmission,
) -> Result<ProviderReviewReceipt, Error> {
    let connection = state.connection(&repository.connection_id).await?;
    submit_review(&connection.adapter, connection.can_review(), &repository, submission).await
}

#[tauri::command]
#[specta::specta]
pub async fn submit_provider_review(
    state: State<'_, Arc<ProviderService>>,
    request: ProviderReviewSubmit,
) -> Result<ProviderReviewReceipt, IpcError> {
    core::submit_provider_review_impl(&**state, request).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_provider_job_log(
    state: State<'_, Arc<ProviderService>>,
    request: ProviderJobLogRequest,
) -> Result<ProviderJobLog, IpcError> {
    core::get_provider_job_log_impl(&**state, request).await.map_err(IpcError::from)
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}

fn remote_branch_review_unavailable(
    reason: RemoteBranchReviewUnavailableReason,
) -> ResolveRemoteBranchReviewResolution {
    ResolveRemoteBranchReviewResolution::Unavailable { reason }
}

#[cfg(test)]
#[path = "../tests/unit/provider_durability.rs"]
mod durability_tests;

#[cfg(test)]
#[path = "../tests/unit/provider_fact_refresh.rs"]
mod fact_refresh_tests;

#[cfg(test)]
#[path = "../tests/unit/provider_oauth_sessions.rs"]
mod oauth_session_tests;

#[cfg(test)]
#[path = "../tests/unit/provider_startup.rs"]
mod startup_tests;

#[cfg(test)]
#[path = "../tests/unit/provider_validator_seeding.rs"]
mod validator_seeding_tests;

#[cfg(test)]
#[path = "../tests/unit/review_draft_commands.rs"]
mod review_draft_command_tests;

#[cfg(test)]
#[path = "../tests/unit/remote_branch_review.rs"]
mod remote_branch_review_tests;
