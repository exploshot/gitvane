use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use providers::contract::{
    auth::{ApiCredentialStore, ApiToken, AuthScheme, BoundCredential, OsApiCredentialStore},
    capability::{CapabilityOutcome, CapabilitySet},
    credential_owner::CredentialOwner,
    dto as domain, identity,
    inbox::{PullRequestInboxCursor, PullRequestInboxPage},
    sync::{PullRequestSyncCursor, PullRequestSyncPage},
    time::{Clock, SystemClock},
};
use providers::github::GithubAdapter;
use providers::gitlab::GitlabAdapter;
use providers::oauth::attempt::SignInCompletion;
use providers::oauth::config::{api_origin, scopes_for, web_origin, wire_kind, OAuthClientConfig};
use providers::oauth::secret::{OAuthCredentialStore, OsOAuthCredentialStore};
use providers::oauth::session::{
    MetadataFuture, OAuthMetadataSink, OAuthSession, OAuthSessionParts,
};
use providers::review_capture::ReviewCaptureOutcome;
use providers::transport::{
    conditional::{InboxSignalPoll, ValidatorCapture},
    origin::InstanceOrigin,
    pagination::{Page, PageCursor},
    refresh::{RefreshLimiter, MAX_REFRESH_CONCURRENCY, MIN_REFRESH_INTERVAL_SECONDS},
    ApiClient, HttpTransport, ReqwestTransport, TransportConfig,
};
use shared_errors::Error;
use shared_types::provider::*;
use shared_types::pull_request_inbox::PrInboxBucket;
use shared_types::{
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewResolution, ViewerTeamsOutcome,
    WorkspaceReview,
};
use tauri::State;

use crate::error::IpcError;
use crate::pull_request_inbox_commands::ReconnectAccount;

const MAX_CONNECTIONS: usize = 16;
const CONNECT_PENDING_ACCOUNT: &str = "pending";
const PROVIDER_PROFILE_TABLE: &str = "provider_profiles_v1";
const ACCOUNT_NOT_REGISTERED: &str = "Provider account has no provider_account row";
pub(crate) const MAX_REMOTE_BRANCH_REVIEW_PAGES: usize = 20;
const BROWSER_REVIEW_TARGET_NOT_CACHED: &str = "Pull request repository is not cached";
const MIN_BROWSER_REVIEW_NUMBER: u64 = 1;
const BROWSER_REVIEW_NUMBER_INVALID: &str = "Pull request number must be positive";
const BROWSER_REVIEW_URL_INVALID: &str = "Pull request browser URL is invalid";
const BROWSER_REVIEW_OPEN_FAILED: &str = "Could not open the pull request in your browser";

pub enum Adapter {
    GitHub(GithubAdapter),
    GitLab(GitlabAdapter),
}

impl Adapter {
    pub(crate) async fn retarget_change_request_base(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        expected_head: &str,
        target_branch: &str,
    ) -> Result<domain::WriteOutcome<domain::ChangeRequest>, Error> {
        match self {
            Self::GitHub(adapter) => {
                adapter.retarget_base(repository, number, expected_head, target_branch).await
            }
            Self::GitLab(adapter) => {
                adapter
                    .retarget_target_branch(repository, number, expected_head, target_branch)
                    .await
            }
        }
    }

    pub(crate) async fn list_all_native_stacks(
        &self,
        repository: &identity::RepositoryIdentity,
    ) -> Result<CapabilityOutcome<Vec<domain::ProviderStack>>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.list_all_stacks(repository).await,
            Self::GitLab(_) => Ok(CapabilityOutcome::unavailable(
                providers::contract::capability::Capability::NativeStacks,
            )),
        }
    }

    pub(crate) async fn create_native_stack(
        &self,
        repository: &identity::RepositoryIdentity,
        numbers: &[u64],
    ) -> Result<domain::WriteOutcome<domain::ProviderStack>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.create_stack(repository, numbers).await,
            Self::GitLab(_) => Err(Error::Provider {
                provider: identity::ProviderKind::GitLab.label().to_string(),
                detail: providers::contract::capability::UNSUPPORTED_CAPABILITY.to_string(),
            }
            .with_dispatch_phase(shared_errors::DispatchPhase::PreSend)),
        }
    }

    pub(crate) async fn add_to_native_stack(
        &self,
        repository: &identity::RepositoryIdentity,
        stack_number: u64,
        number: u64,
    ) -> Result<domain::WriteOutcome<domain::ProviderStack>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.add_to_stack(repository, stack_number, number).await,
            Self::GitLab(_) => Err(Error::Provider {
                provider: identity::ProviderKind::GitLab.label().to_string(),
                detail: providers::contract::capability::UNSUPPORTED_CAPABILITY.to_string(),
            }
            .with_dispatch_phase(shared_errors::DispatchPhase::PreSend)),
        }
    }

    pub(crate) async fn unstack_pull_request(
        &self,
        repository: &identity::RepositoryIdentity,
        stack_number: u64,
        number: u64,
    ) -> Result<domain::WriteOutcome<domain::ProviderStack>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.unstack(repository, stack_number, number).await,
            Self::GitLab(_) => Err(Error::Provider {
                provider: identity::ProviderKind::GitLab.label().to_string(),
                detail: providers::contract::capability::UNSUPPORTED_CAPABILITY.to_string(),
            }
            .with_dispatch_phase(shared_errors::DispatchPhase::PreSend)),
        }
    }

    pub(crate) fn scope(&self) -> &identity::AccountScope {
        match self {
            Self::GitHub(adapter) => adapter.scope(),
            Self::GitLab(adapter) => adapter.scope(),
        }
    }
    pub(crate) fn capabilities(&self) -> CapabilitySet {
        match self {
            Self::GitHub(adapter) => adapter.capabilities(),
            Self::GitLab(adapter) => adapter.capabilities(),
        }
    }
    pub(crate) async fn sync_pull_requests(
        &self,
        repository: &identity::RepositoryIdentity,
        cursor: PullRequestSyncCursor,
    ) -> Result<CapabilityOutcome<PullRequestSyncPage>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.sync_pull_requests(repository, cursor).await,
            Self::GitLab(adapter) => adapter.sync_pull_requests(repository, cursor).await,
        }
    }
    pub(crate) async fn list_pull_request_inbox_page(
        &self,
        bucket: PrInboxBucket,
        cursor: PullRequestInboxCursor,
    ) -> Result<CapabilityOutcome<PullRequestInboxPage>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.list_pull_request_inbox_page(bucket, cursor).await,
            Self::GitLab(adapter) => adapter.list_pull_request_inbox_page(bucket, cursor).await,
        }
    }
    pub(crate) async fn capture_review_inventory(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
    ) -> Result<ReviewCaptureOutcome, Error> {
        match self {
            Self::GitHub(adapter) => adapter.capture_review_inventory(repository, number).await,
            Self::GitLab(adapter) => adapter.capture_review_inventory(repository, number).await,
        }
    }
    pub(crate) async fn viewer_teams(&self) -> Result<ViewerTeamsOutcome, Error> {
        match self {
            Self::GitHub(adapter) => adapter.viewer_teams().await,
            Self::GitLab(adapter) => adapter.viewer_teams().await,
        }
    }
    pub(crate) async fn poll_inbox_signal(&self) -> Result<InboxSignalPoll, Error> {
        match self {
            Self::GitHub(adapter) => adapter.poll_inbox_signal().await,
            Self::GitLab(adapter) => adapter.poll_inbox_signal().await,
        }
    }
    pub(crate) fn commit_inbox_signal(&self, pending: &[ValidatorCapture]) -> Result<(), Error> {
        match self {
            Self::GitHub(adapter) => adapter.commit_inbox_signal(pending),
            Self::GitLab(adapter) => adapter.commit_inbox_signal(pending),
        }
    }
    fn save(&self, credentials: &dyn ApiCredentialStore) -> Result<(), Error> {
        match self {
            Self::GitHub(adapter) => adapter.save_credential(credentials),
            Self::GitLab(adapter) => adapter.save_credential(credentials),
        }
    }
    async fn repository(
        &self,
        locator: &identity::RepositoryLocator,
    ) -> Result<domain::RepositorySummary, Error> {
        match self {
            Self::GitHub(adapter) => adapter.repository(locator).await,
            Self::GitLab(adapter) => adapter.repository(locator).await,
        }
    }
    async fn repositories(
        &self,
        cursor: PageCursor,
    ) -> Result<Page<domain::RepositorySummary>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.repositories(cursor).await,
            Self::GitLab(adapter) => adapter.repositories(cursor).await,
        }
    }
    async fn requests(
        &self,
        repository: &identity::RepositoryIdentity,
        cursor: PageCursor,
    ) -> Result<Page<domain::ChangeRequest>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.list_change_requests(repository, cursor).await,
            Self::GitLab(adapter) => adapter.list_change_requests(repository, cursor).await,
        }
    }
    pub(crate) async fn request(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
    ) -> Result<domain::ChangeRequest, Error> {
        match self {
            Self::GitHub(adapter) => adapter.change_request(repository, number).await,
            Self::GitLab(adapter) => adapter.change_request(repository, number).await,
        }
    }
    async fn files(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> Result<ProviderFilePage, Error> {
        let page = match self {
            Self::GitHub(adapter) => adapter.changed_files(repository, number, cursor).await?,
            Self::GitLab(adapter) => adapter.changed_files(repository, number, cursor).await?,
        };
        Ok(ProviderFilePage {
            items: page.items.into_iter().map(file_dto).collect(),
            next_cursor: page.next.map(|url| url.to_string()),
        })
    }
    async fn comments(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> Result<ProviderCommentPage, Error> {
        match self {
            Self::GitHub(adapter) => {
                let page = adapter.review_comments(repository, number, cursor).await?;
                Ok(ProviderCommentPage {
                    items: page
                        .items
                        .into_iter()
                        .map(|comment| comment_dto(comment, None, None))
                        .collect(),
                    next_cursor: page.next.map(|url| url.to_string()),
                })
            }
            Self::GitLab(adapter) => {
                let page = adapter.discussions(repository, number, cursor).await?;
                let mut items = Vec::new();
                for thread in page.items {
                    for comment in thread.comments {
                        items.push(comment_dto(
                            comment,
                            Some(thread.id.clone()),
                            Some(thread.resolved),
                        ));
                    }
                }
                Ok(ProviderCommentPage { items, next_cursor: page.next.map(|url| url.to_string()) })
            }
        }
    }
    async fn checks(
        &self,
        repository: &identity::RepositoryIdentity,
        request: &domain::ChangeRequest,
        cursor: PageCursor,
        statuses: bool,
    ) -> Result<ProviderCheckPage, Error> {
        let page = match self {
            Self::GitHub(adapter) => {
                let source = source_repository(self.scope(), repository, request)?;
                if statuses {
                    adapter.commit_statuses(&source, &request.head_oid, cursor).await?
                } else {
                    adapter.check_runs(&source, &request.head_oid, cursor).await?
                }
            }
            Self::GitLab(adapter) => {
                if statuses {
                    adapter.commit_statuses(repository, &request.head_oid, cursor).await?
                } else {
                    adapter
                        .merge_request_pipelines(
                            repository,
                            request.number,
                            &request.head_oid,
                            cursor,
                        )
                        .await?
                }
            }
        };
        Ok(ProviderCheckPage {
            items: page.items.into_iter().map(check_dto).collect(),
            next_cursor: page.next.map(|url| url.to_string()),
        })
    }
    async fn job_log(
        &self,
        repository: &identity::RepositoryIdentity,
        check_id: &str,
        search_query: Option<&str>,
    ) -> Result<domain::JobLog, Error> {
        let outcome = match self {
            Self::GitHub(adapter) => adapter.job_log(repository, check_id, search_query).await?,
            Self::GitLab(adapter) => adapter.job_log(repository, check_id, search_query).await?,
        };
        outcome.into_available()
    }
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
        match &self.session {
            None => true,
            Some(session) => {
                let required = match session.scope().instance().kind() {
                    identity::ProviderKind::GitHub => "repo",
                    identity::ProviderKind::GitLab => "api",
                };
                session.scopes().iter().any(|scope| scope == required)
            }
        }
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

// see NGG-339: a saved reviewer filter needs the login, and an absent one stays
// absent rather than becoming a placeholder that could never match.
pub(crate) fn connected_login(account: &ProviderAccount) -> Option<String> {
    let login = account.login.trim();
    if login.is_empty() {
        return None;
    }
    Some(login.to_string())
}

// NGG-345: the identity a connected account's own credential is bound to.
pub(crate) struct ConnectedAccountIdentity {
    pub(crate) provider_kind: store::StoredProviderKind,
    pub(crate) deployment: store::StoredDeployment,
    pub(crate) host: store::ProviderHost,
    pub(crate) remote_account_id: String,
}

fn scope_identity(scope: &identity::AccountScope) -> Result<ConnectedAccountIdentity, Error> {
    let provider_kind = match scope.instance().kind() {
        identity::ProviderKind::GitHub => store::StoredProviderKind::GitHub,
        identity::ProviderKind::GitLab => store::StoredProviderKind::GitLab,
    };
    let deployment = match scope.instance().deployment() {
        identity::Deployment::Cloud => store::StoredDeployment::Cloud,
        identity::Deployment::SelfHosted => store::StoredDeployment::SelfHosted,
    };
    Ok(ConnectedAccountIdentity {
        provider_kind,
        deployment,
        host: crate::pull_request_commands::account_git_host(scope)?,
        remote_account_id: scope.account().as_str().to_string(),
    })
}

pub(crate) fn account_registration(
    scope: &identity::AccountScope,
    account: &ProviderAccount,
) -> Result<store::ProviderAccountRegistration, Error> {
    let identity = scope_identity(scope)?;
    let credential_reference = CredentialOwner::for_api(scope).reference()?;
    Ok(store::ProviderAccountRegistration {
        provider_kind: identity.provider_kind,
        deployment: identity.deployment,
        host: identity.host,
        remote_account_id: identity.remote_account_id,
        credential_reference: store::CredentialReference::parse(&credential_reference)?,
        login: connected_login(account),
    })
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

struct SessionDependencies {
    oauth_credentials: Arc<dyn OAuthCredentialStore>,
    metadata: Arc<dyn OAuthMetadataSink>,
    clock: Arc<dyn Clock>,
    refresh_limiter: Arc<RefreshLimiter>,
}

fn oauth_refresh_limiter(clock: Arc<dyn Clock>) -> Result<Arc<RefreshLimiter>, Error> {
    Ok(Arc::new(RefreshLimiter::new(
        MAX_REFRESH_CONCURRENCY,
        std::time::Duration::from_secs(MIN_REFRESH_INTERVAL_SECONDS),
        clock,
    )?))
}

pub struct ProviderService {
    database: Arc<store::SqlStore>,
    sql: Arc<store::SqlStore>,
    credentials: Arc<dyn ApiCredentialStore>,
    sessions: Arc<SessionDependencies>,
    state: tokio::sync::Mutex<ProviderConnections>,
}

impl ProviderService {
    pub fn new(database: Arc<store::SqlStore>, sql: Arc<store::SqlStore>) -> Result<Self, Error> {
        Self::deferred_with_credentials(database, sql, Arc::new(OsApiCredentialStore))
    }

    fn deferred_with_credentials(
        database: Arc<store::SqlStore>,
        sql: Arc<store::SqlStore>,
        credentials: Arc<dyn ApiCredentialStore>,
    ) -> Result<Self, Error> {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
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
        let sessions = Arc::new(SessionDependencies {
            oauth_credentials,
            metadata: Arc::new(ProfileMetadataSink { database: Arc::clone(&database) }),
            refresh_limiter: oauth_refresh_limiter(Arc::clone(&clock))?,
            clock,
        });
        let loaded = store::list_provider_profiles(&database)?;
        let restored =
            restore_connections(loaded, credentials.as_ref(), &sessions, &HashMap::new())?;
        Ok(Self { database, sql, credentials, sessions, state: tokio::sync::Mutex::new(restored) })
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

    pub(crate) async fn connection(&self, id: &str) -> Result<Arc<Connection>, Error> {
        let connection = self
            .state
            .lock()
            .await
            .connections
            .get(id)
            .cloned()
            .ok_or_else(|| invalid("Provider account is not connected"))?;
        {
            let mut verified = connection.verified.lock().await;
            if !*verified {
                match &connection.adapter {
                    Adapter::GitHub(adapter) => {
                        adapter.verify_connection().await?;
                    }
                    Adapter::GitLab(adapter) => {
                        adapter.verify_connection().await?;
                    }
                }
                *verified = true;
            }
        }
        seed_validators(&self.sql, &connection).await?;
        Ok(connection)
    }

    // NGG-345: no verify_connection call; safe on a mismatch-check path.
    pub(crate) async fn connected_account_identity(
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
            .ok_or_else(|| invalid("Provider account is not connected"))?;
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
            .ok_or_else(|| invalid("Provider account is not connected"))?;
        let provider_account_id = state
            .account_ids
            .get(connection_id)
            .ok_or_else(|| invalid("Provider account is not connected"))?;
        Ok((
            scope_identity(connection.adapter.scope())?,
            store::RecordId::parse(provider_account_id)?,
        ))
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
        Err(invalid("Provider account is not connected"))
    }

    pub(crate) async fn require_connection_registered_account(
        &self,
        connection_id: &str,
        provider_account_id: &store::RecordId,
    ) -> Result<(), Error> {
        let state = self.state.lock().await;
        match state.account_ids.get(connection_id) {
            Some(registered) if registered == provider_account_id.as_str() => Ok(()),
            _ => Err(invalid("Provider account is not connected")),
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
                    ))
                }
            }
        };
        let identity = repository_identity(&connection.adapter, &repository)?;
        let mut cursor = PageCursor::First;
        let mut observed_cursors = BTreeSet::new();
        let mut matching_numbers = BTreeSet::new();
        let mut matching_fork = false;

        for page_number in 0..MAX_REMOTE_BRANCH_REVIEW_PAGES {
            let page = connection.adapter.requests(&identity, cursor).await?;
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
        if matching_numbers.len() == 1 {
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
            .ok_or_else(|| invalid("Provider account is not connected"))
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
            return Err(invalid("Provider account is not connected"));
        }
        state.account_ids.remove(connection_id);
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
                identity.remote_account_id,
            )
            .await?;
        Ok(registered.map(|record| record.id))
    }

    async fn connect(&self, request: ProviderConnectRequest) -> Result<ProviderAccountView, Error> {
        let kind = match request.kind {
            ProviderKind::GitHub => identity::ProviderKind::GitHub,
            ProviderKind::GitLab => identity::ProviderKind::GitLab,
        };
        let deployment = match request.deployment {
            ProviderDeployment::Cloud => identity::Deployment::Cloud,
            ProviderDeployment::SelfHosted => identity::Deployment::SelfHosted,
        };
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
        let config = TransportConfig {
            proxy: request.proxy.clone(),
            trusted_root_pem: request
                .trusted_root_pem
                .iter()
                .map(|pem| pem.as_bytes().to_vec())
                .collect(),
            ..TransportConfig::default()
        };
        let transport = Arc::new(ReqwestTransport::new(config)?);
        let (client, login) = ApiClient::new(credential, transport)?.authenticate().await?;
        let adapter = match kind {
            identity::ProviderKind::GitHub => Adapter::GitHub(GithubAdapter::new(client)?),
            identity::ProviderKind::GitLab => Adapter::GitLab(GitlabAdapter::new(client)?),
        };
        let version = match &adapter {
            Adapter::GitHub(adapter) => adapter.verify_connection().await?,
            Adapter::GitLab(adapter) => adapter.verify_connection().await?,
        };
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
        let transport: Arc<dyn HttpTransport> =
            Arc::new(ReqwestTransport::new(TransportConfig::default())?);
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
        let adapter = match kind {
            identity::ProviderKind::GitHub => Adapter::GitHub(GithubAdapter::new(client)?),
            identity::ProviderKind::GitLab => Adapter::GitLab(GitlabAdapter::new(client)?),
        };
        let version = match &adapter {
            Adapter::GitHub(adapter) => adapter.verify_connection().await?,
            Adapter::GitLab(adapter) => adapter.verify_connection().await?,
        };
        let account = ProviderAccount {
            connection_id: scope.id(),
            kind: wire_kind(kind),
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
        let adapter = match kind {
            identity::ProviderKind::GitHub => Adapter::GitHub(GithubAdapter::new(client)?),
            identity::ProviderKind::GitLab => Adapter::GitLab(GitlabAdapter::new(client)?),
        };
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
        self.sql.delete_conditional_validators_for_scope(id.to_string()).await?;
        if let Some(connection) = state.connections.get(id) {
            if let Some(session) = &connection.session {
                if let Err(error) = session.disconnect().await {
                    state.connections.remove(id);
                    state.account_ids.remove(id);
                    state.unavailable.retain(|entry| entry.connection_id != id);
                    state.unavailable.push(ProviderAccountUnavailable {
                        connection_id: id.to_owned(),
                        detail: error.to_string(),
                        can_disconnect: true,
                    });
                    return Err(error);
                }
            }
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

fn profile_scope(profile: &ProviderProfile) -> Result<identity::AccountScope, Error> {
    store::validate_provider_profile(profile)?;
    let kind = match profile.account.kind {
        ProviderKind::GitHub => identity::ProviderKind::GitHub,
        ProviderKind::GitLab => identity::ProviderKind::GitLab,
    };
    let deployment = match profile.account.deployment {
        ProviderDeployment::Cloud => identity::Deployment::Cloud,
        ProviderDeployment::SelfHosted => identity::Deployment::SelfHosted,
    };
    let scope = identity::AccountScope::new(
        identity::ProviderInstance::new(
            kind,
            deployment,
            InstanceOrigin::parse(&profile.account.api_origin)?,
            InstanceOrigin::parse(&profile.account.web_origin)?,
        ),
        identity::AccountId::new(&profile.account.account_id)?,
    );
    if scope.id() != profile.account.connection_id {
        return Err(invalid("Provider profile identity changed"));
    }
    Ok(scope)
}

fn restore_connection(
    profile: &ProviderProfile,
    credentials: &dyn ApiCredentialStore,
    sessions: &Arc<SessionDependencies>,
) -> Result<Arc<Connection>, Error> {
    let scope = profile_scope(profile)?;
    let scheme = match (profile.account.kind, profile.token_kind) {
        (ProviderKind::GitLab, ProviderTokenKind::PersonalAccess) => AuthScheme::GitLabPrivateToken,
        _ => AuthScheme::Bearer,
    };
    let transport: Arc<dyn HttpTransport> = Arc::new(ReqwestTransport::new(TransportConfig {
        proxy: profile.proxy.clone(),
        trusted_root_pem: profile
            .trusted_root_pem
            .iter()
            .map(|pem| pem.as_bytes().to_vec())
            .collect(),
        ..TransportConfig::default()
    })?);
    let mut restored_session = None;
    let client = match &profile.oauth {
        None => {
            let credential = BoundCredential::new(
                scope.clone(),
                scope.instance().origin().clone(),
                scheme,
                credentials.load(&scope)?,
            )?;
            ApiClient::new(credential, transport)?
        }
        Some(record) => {
            let (session, token) = OAuthSession::restore(OAuthSessionParts {
                scope: scope.clone(),
                config: OAuthClientConfig::new(scope.instance().kind(), &record.client_id)?,
                grant: record.grant,
                scopes: record.scopes.clone(),
                credentials: Arc::clone(&sessions.oauth_credentials),
                metadata: Arc::clone(&sessions.metadata),
                transport: Arc::clone(&transport),
                clock: Arc::clone(&sessions.clock),
                refresh_limiter: Arc::clone(&sessions.refresh_limiter),
            })?;
            let credential = BoundCredential::new(
                scope.clone(),
                scope.instance().origin().clone(),
                scheme,
                token,
            )?;
            let session = Arc::new(session);
            restored_session = Some(Arc::clone(&session));
            ApiClient::new(credential, transport)?.with_session(session)?
        }
    };
    let adapter = match profile.account.kind {
        ProviderKind::GitHub => Adapter::GitHub(GithubAdapter::new(client)?),
        ProviderKind::GitLab => Adapter::GitLab(GitlabAdapter::new(client)?),
    };
    Ok(Arc::new(Connection {
        account: profile.account.clone(),
        adapter,
        verified: tokio::sync::Mutex::new(false),
        validators_seeded: tokio::sync::OnceCell::new(),
        session: restored_session,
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
    request: ProviderConnectRequest,
) -> Result<ProviderAccountView, IpcError> {
    state.connect(request).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_provider_accounts(
    state: State<'_, Arc<ProviderService>>,
) -> Result<ProviderAccountListing, IpcError> {
    state.restore().await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn disconnect_provider(
    state: State<'_, Arc<ProviderService>>,
    connection_id: String,
) -> Result<(), IpcError> {
    state.disconnect(&connection_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_provider_repositories(
    state: State<'_, Arc<ProviderService>>,
    connection_id: String,
    cursor: Option<String>,
) -> Result<ProviderRepositoryPage, IpcError> {
    let connection = state.connection(&connection_id).await?;
    let page = connection.adapter.repositories(page_cursor(cursor)?).await?;
    Ok(ProviderRepositoryPage {
        items: page
            .items
            .into_iter()
            .map(|repository| repository_dto(&connection_id, repository))
            .collect(),
        next_cursor: page.next.map(|url| url.to_string()),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn map_provider_repository(
    state: State<'_, Arc<ProviderService>>,
    connection_id: String,
    full_path: String,
) -> Result<ProviderRepository, IpcError> {
    let connection = state.connection(&connection_id).await?;
    let locator = identity::RepositoryLocator::parse(&full_path)?;
    Ok(repository_dto(&connection_id, connection.adapter.repository(&locator).await?))
}

#[tauri::command]
#[specta::specta]
pub async fn list_provider_change_requests(
    state: State<'_, Arc<ProviderService>>,
    repository: ProviderRepository,
    cursor: Option<String>,
) -> Result<ProviderChangeRequestPage, IpcError> {
    let connection = state.connection(&repository.connection_id).await?;
    let repository = repository_identity(&connection.adapter, &repository)?;
    let page = connection.adapter.requests(&repository, page_cursor(cursor)?).await?;
    Ok(ProviderChangeRequestPage {
        items: page.items.into_iter().map(request_dto).collect(),
        next_cursor: page.next.map(|url| url.to_string()),
    })
}

pub fn validate_change_request_browser_url(
    origin: &InstanceOrigin,
    raw: &str,
) -> Result<String, Error> {
    if raw.is_empty()
        || raw.len() > providers::transport::origin::MAX_REQUEST_URL_BYTES
        || raw.chars().any(char::is_control)
    {
        return Err(invalid(BROWSER_REVIEW_URL_INVALID));
    }
    let url = tauri::Url::parse(raw).map_err(|_| invalid(BROWSER_REVIEW_URL_INVALID))?;
    Ok(origin.accept(&url)?.to_string())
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
    if number < MIN_BROWSER_REVIEW_NUMBER {
        return Err(invalid(BROWSER_REVIEW_NUMBER_INVALID).into());
    }
    let remote_id = identity::RemoteRepositoryId::new(&remote_id)?;
    let connection = state.connection(&connection_id).await?;
    let (_, account_id) = state.registered_connected_account_identity(&connection_id).await?;
    let repository = state
        .sql
        .find_provider_repository_by_remote_id(account_id.clone(), remote_id.as_str().to_owned())
        .await?
        .ok_or_else(|| invalid(BROWSER_REVIEW_TARGET_NOT_CACHED))?;
    let repository = identity::RepositoryIdentity::new(
        connection.adapter.scope().clone(),
        remote_id,
        identity::RepositoryLocator::parse(&repository.full_path)?,
    );
    let request = connection.adapter.request(&repository, number).await?;
    let url = validate_change_request_browser_url(
        connection.adapter.scope().instance().web_origin(),
        &request.web_url,
    )?;
    state.require_connection_registered_account(&connection_id, &account_id).await?;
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
    let connection = state.connection(&repository.connection_id).await?;
    let repository = repository_identity(&connection.adapter, &repository)?;
    let request = connection.adapter.request(&repository, number).await?;
    let (files, comments, checks, statuses) = tokio::join!(
        connection.adapter.files(&repository, number, PageCursor::First),
        connection.adapter.comments(&repository, number, PageCursor::First),
        connection.adapter.checks(&repository, &request, PageCursor::First, false),
        connection.adapter.checks(&repository, &request, PageCursor::First, true),
    );
    let mut diagnostics = Vec::new();
    let files = match files {
        Ok(page) => page,
        Err(error) => {
            diagnostics.push(format!("Files: {error}"));
            ProviderFilePage { items: Vec::new(), next_cursor: None }
        }
    };
    let comments = match comments {
        Ok(page) => page,
        Err(error) => {
            diagnostics.push(format!("Comments: {error}"));
            ProviderCommentPage { items: Vec::new(), next_cursor: None }
        }
    };
    let checks = match checks {
        Ok(page) => page,
        Err(error) => {
            diagnostics.push(format!("Checks: {error}"));
            ProviderCheckPage { items: Vec::new(), next_cursor: None }
        }
    };
    let statuses = match statuses {
        Ok(page) => page,
        Err(error) => {
            diagnostics.push(format!("Commit statuses: {error}"));
            ProviderCheckPage { items: Vec::new(), next_cursor: None }
        }
    };
    let actions = if !connection.can_review() {
        Vec::new()
    } else {
        match &connection.adapter {
            Adapter::GitHub(_) => vec![
                ProviderReviewAction::Comment,
                ProviderReviewAction::Approve,
                ProviderReviewAction::RequestChanges,
            ],
            Adapter::GitLab(adapter) => match adapter.approvals(&repository, number).await {
                Ok(CapabilityOutcome::Available(_)) => {
                    vec![ProviderReviewAction::Comment, ProviderReviewAction::Approve]
                }
                Ok(CapabilityOutcome::Unavailable { detail, .. }) => {
                    diagnostics.push(format!("Approvals: {detail}"));
                    vec![ProviderReviewAction::Comment]
                }
                Err(error) => {
                    diagnostics.push(format!("Approvals: {error}"));
                    vec![ProviderReviewAction::Comment]
                }
            },
        }
    };
    Ok(ProviderReviewDetail {
        request: request_dto(request),
        files,
        comments,
        checks,
        statuses,
        actions,
        diagnostics,
    })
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
    let connection = state.connection(&repository.connection_id).await?;
    let repository = repository_identity(&connection.adapter, &repository)?;
    let request = connection.adapter.request(&repository, number).await?;
    if request.head_oid != expected_head {
        return Err(invalid("The review head changed. Refresh before loading more.").into());
    }
    let cursor = page_cursor(Some(cursor))?;
    let page = match section {
        ProviderReviewSection::Files => {
            ProviderReviewPage::Files(connection.adapter.files(&repository, number, cursor).await?)
        }
        ProviderReviewSection::Comments => ProviderReviewPage::Comments(
            connection.adapter.comments(&repository, number, cursor).await?,
        ),
        ProviderReviewSection::Checks => ProviderReviewPage::Checks(
            connection.adapter.checks(&repository, &request, cursor, false).await?,
        ),
        ProviderReviewSection::Statuses => ProviderReviewPage::Statuses(
            connection.adapter.checks(&repository, &request, cursor, true).await?,
        ),
    };
    Ok(page)
}

pub(crate) async fn submit_review_to_provider(
    state: &ProviderService,
    repository: shared_types::provider::ProviderRepository,
    number: u64,
    expected_head: String,
    verdict: domain::ReviewVerdict,
    body: String,
    comments: Vec<domain::DraftComment>,
) -> Result<ProviderReviewReceipt, IpcError> {
    let connection = state.connection(&repository.connection_id).await?;
    if !connection.can_review() {
        return Err(invalid("This account is connected with read-only OAuth permissions.").into());
    }
    if matches!(&connection.adapter, Adapter::GitLab(_)) && !comments.is_empty() {
        return Err(invalid(
            "GitLab review submission does not support inline comments yet; remove this draft's comments or approve/comment without them",
        )
        .into());
    }
    let repository = repository_identity(&connection.adapter, &repository)?;
    let receipt = match &connection.adapter {
        Adapter::GitHub(adapter) => receipt(
            adapter
                .submit_review(
                    &repository,
                    number,
                    &expected_head,
                    domain::ReviewDraft {
                        body,
                        verdict,
                        commit_oid: Some(expected_head.clone()),
                        comments,
                    },
                )
                .await?,
            |review| review.id,
        ),
        Adapter::GitLab(adapter) => match verdict {
            domain::ReviewVerdict::Commented => receipt(
                adapter.submit_comment(&repository, number, &expected_head, &body).await?,
                |comment| comment.id,
            ),
            domain::ReviewVerdict::Approved => {
                if !body.trim().is_empty() {
                    return Err(invalid(
                        "GitLab approvals do not include comments. Send the comment separately.",
                    )
                    .into());
                }
                receipt(adapter.approve(&repository, number, &expected_head).await?, |_| {
                    number.to_string()
                })
            }
            domain::ReviewVerdict::ChangesRequested => {
                return Err(invalid(
                    "This GitLab adapter does not support request-changes reviews.",
                )
                .into())
            }
            domain::ReviewVerdict::Pending | domain::ReviewVerdict::Dismissed => {
                return Err(
                    invalid("This GitLab adapter does not support that review verdict.").into()
                )
            }
        },
    };
    Ok(receipt)
}

#[tauri::command]
#[specta::specta]
pub async fn submit_provider_review(
    state: State<'_, Arc<ProviderService>>,
    request: ProviderReviewSubmit,
) -> Result<ProviderReviewReceipt, IpcError> {
    let verdict = match request.action {
        ProviderReviewAction::Comment => domain::ReviewVerdict::Commented,
        ProviderReviewAction::Approve => domain::ReviewVerdict::Approved,
        ProviderReviewAction::RequestChanges => domain::ReviewVerdict::ChangesRequested,
    };
    submit_review_to_provider(
        &state,
        request.repository,
        request.number,
        request.expected_head,
        verdict,
        request.body,
        Vec::new(),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_provider_job_log(
    state: State<'_, Arc<ProviderService>>,
    request: ProviderJobLogRequest,
) -> Result<ProviderJobLog, IpcError> {
    let connection = state.connection(&request.repository.connection_id).await?;
    let repository = repository_identity(&connection.adapter, &request.repository)?;
    let log = connection
        .adapter
        .job_log(&repository, &request.check_id, request.search_query.as_deref())
        .await?;
    Ok(job_log_dto(log))
}

pub fn repository_identity(
    adapter: &Adapter,
    repository: &ProviderRepository,
) -> Result<identity::RepositoryIdentity, Error> {
    if repository.connection_id != adapter.scope().id() {
        return Err(invalid("Repository belongs to another provider account"));
    }
    Ok(identity::RepositoryIdentity::new(
        adapter.scope().clone(),
        identity::RemoteRepositoryId::new(&repository.remote_id)?,
        identity::RepositoryLocator::parse(&repository.full_path)?,
    ))
}
fn source_repository(
    scope: &identity::AccountScope,
    repository: &identity::RepositoryIdentity,
    request: &domain::ChangeRequest,
) -> Result<identity::RepositoryIdentity, Error> {
    if !request.from_fork {
        return Ok(repository.clone());
    }
    let remote_id = request
        .source
        .repository_id
        .clone()
        .ok_or_else(|| invalid("Pull request source repository is unavailable"))?;
    let path = request
        .source
        .full_path
        .as_deref()
        .ok_or_else(|| invalid("Pull request source repository path is unavailable"))?;
    Ok(identity::RepositoryIdentity::new(
        scope.clone(),
        remote_id,
        identity::RepositoryLocator::parse(path)?,
    ))
}
fn page_cursor(cursor: Option<String>) -> Result<PageCursor, Error> {
    match cursor {
        None => Ok(PageCursor::First),
        Some(cursor) => PageCursor::from_next(&cursor),
    }
}
fn repository_dto(connection_id: &str, value: domain::RepositorySummary) -> ProviderRepository {
    ProviderRepository {
        connection_id: connection_id.into(),
        remote_id: value.remote_id.as_str().into(),
        full_path: value.full_path,
        web_url: value.web_url,
        can_write: value.permissions.write,
    }
}
fn request_dto(value: domain::ChangeRequest) -> ProviderChangeRequest {
    ProviderChangeRequest {
        id: value.id,
        number: value.number,
        title: value.title,
        body: value.body,
        state: match value.state {
            domain::ChangeRequestState::Open => ProviderRequestState::Open,
            domain::ChangeRequestState::Closed => ProviderRequestState::Closed,
            domain::ChangeRequestState::Merged => ProviderRequestState::Merged,
            domain::ChangeRequestState::Locked => ProviderRequestState::Locked,
        },
        draft: value.draft,
        author: value.author,
        source_branch: value.source.ref_name,
        target_branch: value.target.ref_name,
        head_oid: value.head_oid,
        base_oid: value.base_oid,
        from_fork: value.from_fork,
        web_url: value.web_url,
        updated_at: value.updated_at.as_str().into(),
    }
}
fn file_dto(value: domain::ChangedFile) -> ProviderChangedFile {
    ProviderChangedFile {
        path: value.path,
        previous_path: value.previous_path,
        kind: format!("{:?}", value.kind).to_ascii_lowercase(),
        additions: value.additions,
        deletions: value.deletions,
        binary: value.binary,
        patch: value.patch,
    }
}
fn comment_dto(
    value: domain::ReviewComment,
    thread_id: Option<String>,
    resolved: Option<bool>,
) -> ProviderReviewComment {
    let (path, line, head_oid) = match value.anchor {
        Some(anchor) => (Some(anchor.path), anchor.line, anchor.commit_oid),
        None => (None, None, None),
    };
    ProviderReviewComment {
        id: value.id,
        author: value.author,
        body: value.body,
        created_at: value.created_at.as_str().into(),
        path,
        line,
        head_oid,
        thread_id,
        resolved,
    }
}
fn check_dto(value: domain::CheckRun) -> ProviderCheck {
    ProviderCheck {
        id: value.id,
        name: value.name,
        status: format!("{:?}", value.status).to_ascii_lowercase(),
        conclusion: value
            .conclusion
            .map(|conclusion| format!("{conclusion:?}").to_ascii_lowercase()),
        head_oid: value.head_oid,
        web_url: value.web_url,
    }
}
fn job_log_dto(value: domain::JobLog) -> ProviderJobLog {
    ProviderJobLog {
        check_id: value.check_id,
        lines: value
            .lines
            .into_iter()
            .map(|line| ProviderJobLogLine { number: line.number, text: line.text })
            .collect(),
        truncated: value.truncated,
        byte_length: value.byte_length,
        ansi_stripped: value.ansi_stripped,
        search_hits: value
            .search_hits
            .into_iter()
            .map(|hit| ProviderJobLogSearchHit { line: hit.line, column: hit.column })
            .collect(),
        search_hits_truncated: value.search_hits_truncated,
    }
}
const CONFIRMED_REVIEW_DETAIL: &str = "The provider confirmed the review";

fn receipt<T>(
    outcome: domain::WriteOutcome<T>,
    id: impl FnOnce(T) -> String,
) -> ProviderReviewReceipt {
    match outcome {
        domain::WriteOutcome::Confirmed(value) => ProviderReviewReceipt {
            confirmed: true,
            receipt_id: Some(id(value)),
            detail: format!("{CONFIRMED_REVIEW_DETAIL}."),
        },
        domain::WriteOutcome::ConfirmedWithFault { value, fault } => ProviderReviewReceipt {
            confirmed: true,
            receipt_id: Some(id(value)),
            detail: format!("{CONFIRMED_REVIEW_DETAIL}; {fault}"),
        },
        domain::WriteOutcome::Uncertain { detail } => {
            ProviderReviewReceipt { confirmed: false, receipt_id: None, detail }
        }
    }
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
