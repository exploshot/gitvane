use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use providers::contract::{
    auth::{ApiCredentialStore, OsApiCredentialStore},
    capability::CapabilityOutcome,
    dto as domain, identity,
};
use providers::oauth::attempt::SignInCompletion;
use providers::oauth::secret::{OAuthCredentialStore, OsOAuthCredentialStore};
use providers::oauth::session::OAuthSession;
use providers::provider_issues::IssueReport;
use providers::token_scope::TokenWriteAccess;
use providers::transport::{
    HttpTransport, ReqwestTransport, SpendCaller, TransportConfig, bounded::BoundedFifoMap,
    conditional::ValidatorCapture, pagination::PageCursor,
};
use shared_errors::{CredentialStoreUnavailableReason, Error};
use shared_types::provider::*;
use shared_types::{
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewResolution, WorkspaceReview,
};

use crate::pr_fact_refresh::{
    FactRefreshConnection, FactRefreshEmitter, FactRefreshQueue, PrFactRefreshEvent,
    PrFactRefreshOutcome,
};
use crate::provider_accounts::persist_pat_profile_with_credential;
use crate::provider_adapter::{
    Adapter, AdapterCredential, NewPullRequest, ProviderCommentWrite, ProviderTransportFactory,
    RestoredAdapter, ReviewPresence, ReviewSubmission, SessionDependencies,
    SystemProviderTransportFactory, adopted_account_registration, open_pull_request,
    post_provider_issue_comment, pull_request_action, reconcile_review,
    restore_adapter_with_transport, review_permitted, scope_identity, server_clock_seconds,
    submit_review, write_review_comment,
};
use crate::provider_commands::{
    self as core, CommentPageReport, ProviderCommandConnection, ProviderCommandSource,
    ProviderFuture, profile_scope, report_partial_page,
};
use crate::provider_restore::{ProviderRestoreGate, ProviderRestoreOutcome};
use crate::review_drafts::{ConnectedAccountIdentity, ReviewDraftProvider, ReviewProviderFuture};
use crate::stack_submission::SubmissionConnection;

const MAX_CONNECTIONS: usize = 16;
const MAX_SETTLED_HEADS: usize = 4_096;
const ACCOUNT_NOT_REGISTERED: &str = "Provider account has no provider_account row";
const SIGN_IN_ASIDE_TASK_FAILED: &str = "moving the saved sign-ins aside did not finish";
const PROVIDER_PROFILE_LIST_TASK_FAILED: &str = "Provider profile listing task failed";
const PROVIDER_RESTORE_TASK_FAILED: &str = "Provider restoration task failed";
const PROVIDER_RESTORE_MUTATIONS_MISSING: &str = "Provider restoration mutation log is missing";
pub const OAUTH_TOKEN_OVERRIDE_UNSUPPORTED: &str =
    "token flags cannot override a connected OAuth provider account";
pub const MAX_REMOTE_BRANCH_REVIEW_PAGES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxAccountId {
    pub connection_id: String,
    pub provider_account_id: store::RecordId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconnectAccount {
    pub connection_id: String,
    pub provider_account_id: Option<store::RecordId>,
    pub credential_pending: bool,
}

pub struct Connection {
    pub account: ProviderAccount,
    pub adapter: Adapter,
    verified: tokio::sync::Mutex<bool>,
    validators_seeded: tokio::sync::OnceCell<()>,
    pub session: Option<Arc<OAuthSession>>,
}

impl Connection {
    pub fn can_review(&self) -> bool {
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

macro_rules! forward_provider_command_methods {
    ($(fn $name:ident<$lifetime:lifetime>($($argument:ident: $argument_type:ty),* $(,)?)
        -> $result:ty => $method:ident;)+) => {
        $(fn $name<$lifetime>(&$lifetime self, $($argument: $argument_type),*) -> $result {
            Box::pin(self.adapter.$method($($argument),*))
        })+
    };
}

impl ProviderCommandConnection for Connection {
    forward_provider_command_methods! {
        fn token_write_access<'a>() -> ProviderFuture<'a, TokenWriteAccess> => token_write_access;

        fn repository<'a>(
            locator: &'a identity::RepositoryLocator,
        ) -> ProviderFuture<'a, domain::RepositorySummary> => repository_within_token_scope;

        fn repository_by_remote_id<'a>(
            remote_id: &'a identity::RemoteRepositoryId,
        ) -> ProviderFuture<'a, domain::RepositorySummary> => repository_by_remote_id_within_token_scope;

        fn issues<'a>(
            repository: &'a identity::RepositoryIdentity,
            cursor: PageCursor,
            state: ProviderIssueState,
        ) -> ProviderFuture<'a, providers::transport::pagination::Page<ProviderIssue>> => list_issues;

        fn reference_issue<'a>(
            repository: &'a identity::RepositoryIdentity,
            number: u64,
        ) -> ProviderFuture<'a, Option<ProviderIssue>> => reference_issue;

        fn transition_issue<'a>(
            repository: &'a identity::RepositoryIdentity,
            number: u64,
            transition: shared_types::provider::ProviderIssueTransition,
        ) -> ProviderFuture<'a, ProviderIssue> => transition_issue;

        fn request<'a>(
            repository: &'a identity::RepositoryIdentity,
            number: u64,
        ) -> ProviderFuture<'a, domain::ChangeRequest> => request;

        fn review_decision<'a>(
            repository: &'a identity::RepositoryIdentity,
            number: u64,
        ) -> ProviderFuture<'a, Option<shared_types::PrReviewDecision>> => review_decision;

        fn pull_request_events<'a>(
            repository: &'a identity::RepositoryIdentity,
            number: u64,
        ) -> ProviderFuture<'a, CapabilityOutcome<shared_types::provider::ProviderPullRequestTimeline>> => pull_request_events;

        fn files<'a>(
            repository: &'a identity::RepositoryIdentity,
            number: u64,
            cursor: PageCursor,
        ) -> ProviderFuture<'a, ProviderFilePage> => files;

        fn comments<'a>(
            repository: &'a identity::RepositoryIdentity,
            number: u64,
            cursor: PageCursor,
        ) -> ProviderFuture<'a, ProviderCommentPage> => comments;

        fn checks<'a>(
            repository: &'a identity::RepositoryIdentity,
            request: &'a domain::ChangeRequest,
            cursor: PageCursor,
            statuses: bool,
        ) -> ProviderFuture<'a, ProviderCheckPage> => checks;

        fn approvals<'a>(
            repository: &'a identity::RepositoryIdentity,
            number: u64,
        ) -> ProviderFuture<'a, CapabilityOutcome<()>> => approvals;

        fn job_log<'a>(
            repository: &'a identity::RepositoryIdentity,
            check_id: &'a str,
            search_query: Option<&'a str>,
        ) -> ProviderFuture<'a, domain::JobLog> => job_log;
    }

    fn scope(&self) -> &identity::AccountScope {
        self.adapter.scope()
    }

    fn can_review(&self) -> bool {
        Connection::can_review(self)
    }

    fn issue<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
    ) -> ProviderFuture<'a, ProviderIssue> {
        self.issue_reporting(repository, number, &|_| Ok(()))
    }

    fn issue_reporting<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
        report: &'a IssueReport,
    ) -> ProviderFuture<'a, ProviderIssue> {
        Box::pin(self.adapter.issue(repository, number, report))
    }

    fn comments_reporting<'a>(
        &'a self,
        repository: &'a identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
        pages: &'a CommentPageReport,
    ) -> ProviderFuture<'a, ProviderCommentPage> {
        Box::pin(async move {
            let page = self.adapter.comments_reporting(repository, number, cursor, pages).await?;
            report_partial_page(&page, pages)?;
            Ok(page)
        })
    }

    fn write_review_comment<'a>(
        &'a self,
        write: ProviderCommentWrite,
    ) -> ProviderFuture<'a, ProviderReviewReceipt> {
        Box::pin(write_review_comment(&self.adapter, self.can_review(), write))
    }

    fn post_issue_comment<'a>(
        &'a self,
        request: ProviderIssueCommentRequest,
    ) -> ProviderFuture<'a, ProviderIssueCommentOutcome> {
        Box::pin(post_provider_issue_comment(&self.adapter, self.can_review(), request))
    }
}

impl SubmissionConnection for Connection {
    fn adapter(&self) -> &Adapter {
        &self.adapter
    }
}

// The one path that loads an account's persisted validators.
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

pub use providers::credential_store::{
    announce_answer as announce_keychain_answer, answer_count as keychain_answer_count,
    answers as keychain_answers, ask_again as ask_keychain_again,
    still_waiting as keychain_still_waiting,
};

pub async fn set_unopened_sign_ins_aside() -> Result<Option<std::path::PathBuf>, Error> {
    tokio::task::spawn_blocking(providers::credential_store::set_unopened_aside)
        .await
        .map_err(|_| invalid(SIGN_IN_ASIDE_TASK_FAILED))?
}

pub struct ProviderConnections {
    pub connections: HashMap<String, Arc<Connection>>,
    pub account_ids: HashMap<String, String>,
    pub unavailable: Vec<ProviderAccountUnavailable>,
    credential_unavailable: HashMap<String, CredentialStoreUnavailableReason>,
    restore_mutations: Option<BTreeSet<String>>,
}

struct RestoreRunning<'a>(&'a AtomicBool);

impl<'a> RestoreRunning<'a> {
    fn begin(running: &'a AtomicBool) -> Self {
        running.store(true, Ordering::Release);
        Self(running)
    }
}

impl Drop for RestoreRunning<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn emit_sync_failed(emit: &FactRefreshEmitter, account: &str, code: &str) {
    let outcome = PrFactRefreshOutcome::SyncFailed {
        repository: None,
        reset_at: None,
        error_code: Some(code.to_owned()),
    };
    if let Err(error) =
        emit(PrFactRefreshEvent { provider_account_id: account.to_owned(), outcome })
    {
        eprintln!("PR fact refresh event failed: {error}");
    }
}

fn connection_unavailable_error(state: &ProviderConnections, connection_id: &str) -> Error {
    match state.credential_unavailable.get(connection_id) {
        Some(reason) => Error::CredentialStoreUnavailable { reason: *reason },
        None => Error::ProviderAccountNotConnected,
    }
}

fn check_connection_capacity(state: &ProviderConnections, id: &str) -> Result<(), Error> {
    if state.connections.len() >= MAX_CONNECTIONS && !state.connections.contains_key(id) {
        return Err(invalid("Provider account limit reached"));
    }
    Ok(())
}

fn has_waiting_account(listing: &ProviderAccountListing) -> bool {
    listing.unavailable.iter().any(|account| {
        account.credential_store_reason.is_some_and(CredentialStoreUnavailableReason::is_waiting)
    })
}

fn credential_store_reason(error: &Error) -> Option<CredentialStoreUnavailableReason> {
    match error {
        Error::CredentialStoreUnavailable { reason } => Some(*reason),
        _ => None,
    }
}

async fn register_account(
    sql: &store::SqlStore,
    scope: &identity::AccountScope,
    account: &ProviderAccount,
) -> Result<String, Error> {
    let registration = adopted_account_registration(sql, scope, account).await?;
    let record = sql.register_provider_account(registration).await?;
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

fn is_listed(listing: &ProviderAccountListing, connection_id: &str) -> bool {
    listing.accounts.iter().any(|account| account.connection_id == connection_id)
        || listing.unavailable.iter().any(|account| account.connection_id == connection_id)
}

fn dismissal_group(account: &ProviderAccountUnavailable) -> &str {
    match &account.provider_account_id {
        Some(id) => id,
        None => &account.connection_id,
    }
}

fn unavailable_entry(
    connection_id: String,
    error: &Error,
    can_disconnect: bool,
) -> ProviderAccountUnavailable {
    ProviderAccountUnavailable {
        connection_id,
        detail: error.to_string(),
        error_code: error.code().to_owned(),
        can_disconnect,
        credential_store_reason: credential_store_reason(error),
        provider_account_id: None,
    }
}

fn mark_unavailable(state: &mut ProviderConnections, connection_id: &str, error: &Error) {
    record_restore_mutation(state, connection_id);
    state.connections.remove(connection_id);
    let provider_account_id = state.account_ids.remove(connection_id);
    state.credential_unavailable.remove(connection_id);
    if let Error::CredentialStoreUnavailable { reason } = error {
        state.credential_unavailable.insert(connection_id.to_owned(), *reason);
    }
    state.unavailable.retain(|entry| entry.connection_id != connection_id);
    let mut entry = unavailable_entry(connection_id.to_owned(), error, true);
    entry.provider_account_id = provider_account_id;
    state.unavailable.push(entry);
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

pub struct ProviderService {
    database: Arc<store::SqlStore>,
    pub sql: Arc<store::SqlStore>,
    credentials: Arc<dyn ApiCredentialStore>,
    transport_factory: Arc<dyn ProviderTransportFactory>,
    sessions: Arc<SessionDependencies>,
    pub state: tokio::sync::Mutex<ProviderConnections>,
    mutation_lock: tokio::sync::Mutex<()>,
    restore_lock: tokio::sync::Mutex<()>,
    reread_lock: tokio::sync::Mutex<()>,
    rereads: AtomicU64,
    restoring: AtomicBool,
    fact_refresh: Arc<FactRefreshQueue<Connection>>,
    restore_gate: ProviderRestoreGate,
    caller: SpendCaller,
    settled_heads: tokio::sync::Mutex<BoundedFifoMap<usize>>,
}

impl ProviderService {
    pub fn new(
        database: Arc<store::SqlStore>,
        sql: Arc<store::SqlStore>,
        caller: SpendCaller,
    ) -> Result<Self, Error> {
        Self::deferred_with_dependencies(
            database,
            sql,
            Arc::new(OsApiCredentialStore),
            Arc::new(OsOAuthCredentialStore),
            Arc::new(SystemProviderTransportFactory),
            caller,
        )
    }

    pub fn deferred_with_dependencies(
        database: Arc<store::SqlStore>,
        sql: Arc<store::SqlStore>,
        credentials: Arc<dyn ApiCredentialStore>,
        oauth_credentials: Arc<dyn OAuthCredentialStore>,
        transport_factory: Arc<dyn ProviderTransportFactory>,
        caller: SpendCaller,
    ) -> Result<Self, Error> {
        let fact_refresh = Arc::new(FactRefreshQueue::new(Arc::clone(&sql)));
        let sessions = crate::provider_accounts::session_dependencies(
            Arc::clone(&database),
            oauth_credentials,
        )?;
        Ok(Self {
            database,
            sql,
            credentials,
            transport_factory,
            sessions,
            state: tokio::sync::Mutex::new(ProviderConnections {
                connections: HashMap::new(),
                account_ids: HashMap::new(),
                unavailable: Vec::new(),
                credential_unavailable: HashMap::new(),
                restore_mutations: None,
            }),
            mutation_lock: tokio::sync::Mutex::new(()),
            restore_lock: tokio::sync::Mutex::new(()),
            reread_lock: tokio::sync::Mutex::new(()),
            rereads: AtomicU64::new(0),
            restoring: AtomicBool::new(false),
            fact_refresh,
            restore_gate: ProviderRestoreGate::default(),
            caller,
            settled_heads: tokio::sync::Mutex::new(BoundedFifoMap::new(MAX_SETTLED_HEADS)?),
        })
    }

    pub(crate) async fn settled_checks(&self, head: &str) -> Option<usize> {
        self.settled_heads.lock().await.get(head).copied()
    }

    pub(crate) async fn note_settled_checks(&self, head: &str, checks: usize) {
        self.settled_heads.lock().await.insert(head, checks);
    }

    pub fn with_dependencies(
        database: Arc<store::SqlStore>,
        sql: Arc<store::SqlStore>,
        credentials: Arc<dyn ApiCredentialStore>,
        oauth_credentials: Arc<dyn OAuthCredentialStore>,
        transport_factory: Arc<dyn ProviderTransportFactory>,
        caller: SpendCaller,
    ) -> Result<Self, Error> {
        let mut service = Self::deferred_with_dependencies(
            database,
            sql,
            credentials,
            oauth_credentials,
            transport_factory,
            caller,
        )?;
        let restored = restore_connections(
            store::list_provider_profiles(&service.database)?,
            service.credentials.as_ref(),
            &service.sessions,
            service.transport_factory.as_ref(),
            caller,
            &HashMap::new(),
        )?;
        *service.state.get_mut() = restored;
        Ok(service)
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
        self.restore_inner(None).await
    }

    pub async fn restore_once(&self) -> Result<ProviderRestoreOutcome, Error> {
        let Some(claim) = self.restore_gate.claim() else {
            return Ok(ProviderRestoreOutcome::AlreadyClaimed);
        };
        let restored = self.restore().await;
        claim.settle(restored.as_ref().is_ok_and(|listing| !has_waiting_account(listing)));
        restored.map(ProviderRestoreOutcome::Restored)
    }

    pub async fn enqueue_fact_refreshes_for_listing(
        &self,
        listing: &ProviderAccountListing,
        emit: FactRefreshEmitter,
    ) {
        for account in &listing.accounts {
            self.enqueue_fact_refresh_for_account(
                account.provider_account_id.clone(),
                Arc::clone(&emit),
            )
            .await;
        }
        for account in
            listing.unavailable.iter().filter(|account| account.credential_store_reason.is_none())
        {
            emit_sync_failed(&emit, dismissal_group(account), &account.error_code);
        }
    }

    async fn profile_load(&self) -> Result<store::ProviderProfileLoad, Error> {
        let database = Arc::clone(&self.database);
        tokio::task::spawn_blocking(move || store::list_provider_profiles(&database))
            .await
            .map_err(|_| invalid(PROVIDER_PROFILE_LIST_TASK_FAILED))?
    }

    pub async fn cached_accounts(&self) -> Result<ProviderAccountListing, Error> {
        let mut listing = self.accounts().await?;
        let loaded = self.profile_load().await?;
        let slow_profiles = loaded.profiles.into_iter().map(|profile| {
            let error = Error::CredentialStoreUnavailable {
                reason: CredentialStoreUnavailableReason::Slow,
            };
            (profile.account.connection_id, error, true)
        });
        let candidates = loaded
            .unavailable
            .into_iter()
            .map(|entry| (entry.connection_id, entry.error, false))
            .chain(slow_profiles);
        for (connection_id, error, can_disconnect) in candidates {
            if !is_listed(&listing, &connection_id) {
                listing.unavailable.push(unavailable_entry(connection_id, &error, can_disconnect));
            }
        }
        listing.unavailable.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
        Ok(listing)
    }

    pub async fn cached_inbox_accounts(
        &self,
    ) -> Result<(Vec<InboxAccountId>, Vec<ReconnectAccount>), Error> {
        let listing = self.accounts().await?;
        let mut connected = listing
            .accounts
            .iter()
            .map(|account| {
                Ok(InboxAccountId {
                    connection_id: account.connection_id.clone(),
                    provider_account_id: store::RecordId::parse(&account.provider_account_id)?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let loaded = self.profile_load().await?;
        let mut reconnect = Vec::new();
        for profile in loaded.profiles {
            let connection_id = profile.account.connection_id.clone();
            if connected.iter().any(|account| account.connection_id == connection_id) {
                continue;
            }
            let provider_account_id = self.registered_account_id(&profile).await?;
            if let Some(id) = &provider_account_id {
                connected.push(InboxAccountId {
                    connection_id: connection_id.clone(),
                    provider_account_id: id.clone(),
                });
            }
            let unavailable =
                listing.unavailable.iter().find(|account| account.connection_id == connection_id);
            reconnect.push(ReconnectAccount {
                connection_id,
                provider_account_id,
                credential_pending: unavailable.is_none_or(|account| {
                    account
                        .credential_store_reason
                        .is_some_and(CredentialStoreUnavailableReason::is_waiting)
                }),
            });
        }
        Ok((connected, reconnect))
    }

    pub async fn restore_with_personal_access(
        &self,
        connection_id: &str,
    ) -> Result<ProviderAccountListing, Error> {
        self.restore_inner(Some(connection_id)).await
    }

    async fn restore_inner(
        &self,
        token_override_connection_id: Option<&str>,
    ) -> Result<ProviderAccountListing, Error> {
        {
            let _restore = self.restore_lock.lock().await;
            let _running = RestoreRunning::begin(&self.restoring);
            let existing = {
                let mut state = self.state.lock().await;
                state.restore_mutations = Some(BTreeSet::new());
                state.connections.clone()
            };
            let restoration = async {
                let database = Arc::clone(&self.database);
                let loaded =
                    tokio::task::spawn_blocking(move || store::list_provider_profiles(&database))
                        .await
                        .map_err(|_| invalid(PROVIDER_RESTORE_TASK_FAILED))??;
                if let Some(connection_id) = token_override_connection_id {
                    let profile = loaded
                        .profiles
                        .iter()
                        .find(|profile| profile.account.connection_id == connection_id)
                        .ok_or(Error::ProviderAccountNotConnected)?;
                    if profile.token_kind == ProviderTokenKind::OAuth {
                        return Err(invalid(OAUTH_TOKEN_OVERRIDE_UNSUPPORTED));
                    }
                }
                let credentials = Arc::clone(&self.credentials);
                let sessions = Arc::clone(&self.sessions);
                let transport_factory = Arc::clone(&self.transport_factory);
                let caller = self.caller;
                tokio::task::spawn_blocking(move || {
                    restore_connections(
                        loaded,
                        credentials.as_ref(),
                        &sessions,
                        transport_factory.as_ref(),
                        caller,
                        &existing,
                    )
                })
                .await
                .map_err(|_| invalid(PROVIDER_RESTORE_TASK_FAILED))?
            }
            .await;
            let mut state = self.state.lock().await;
            let mut restored = match restoration {
                Ok(restored) => restored,
                Err(error) => {
                    state.restore_mutations = None;
                    return Err(error);
                }
            };
            let mutations = state
                .restore_mutations
                .take()
                .ok_or_else(|| invalid(PROVIDER_RESTORE_MUTATIONS_MISSING))?;
            restored.account_ids = retained_account_ids(&state, &restored);
            retain_mutated_accounts(&state, &mut restored, &mutations);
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

    pub async fn enqueue_fact_refresh_for_account(
        &self,
        provider_account_id: String,
        emit: FactRefreshEmitter,
    ) {
        let account = self.require_registered_provider_account(&provider_account_id).await;
        if matches!(account, Err(Error::CredentialStoreUnavailable { .. })) {
            return;
        }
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
                let code = Error::ProviderAccountNotConnected.code();
                emit_sync_failed(&emit, &provider_account_id, code);
            }
        }
    }

    async fn is_waiting_for_keychain(&self, connection_id: Option<&str>) -> bool {
        self.state.lock().await.credential_unavailable.iter().any(|(id, reason)| {
            connection_id.is_none_or(|wanted| wanted == id) && reason.is_waiting()
        })
    }

    async fn reread_waiting(&self, connection_id: Option<&str>) -> Result<(), Error> {
        let started_before = self.rereads.load(Ordering::Acquire);
        if !self.is_waiting_for_keychain(connection_id).await {
            return Ok(());
        }
        let _reread = self.reread_lock.lock().await;
        if self.rereads.load(Ordering::Acquire) == started_before
            && self.is_waiting_for_keychain(connection_id).await
        {
            self.rereads.fetch_add(1, Ordering::Release);
            self.restore().await?;
        }
        Ok(())
    }

    pub(crate) async fn await_running_restore(&self, connection_id: &str) {
        let known = self.state.lock().await.connections.contains_key(connection_id);
        if !known {
            drop(self.restore_lock.lock().await);
        }
    }

    pub async fn restored_connection(&self, id: &str) -> Result<Arc<Connection>, Error> {
        self.await_running_restore(id).await;
        self.reread_waiting(Some(id)).await?;
        let connection = {
            let state = self.state.lock().await;
            state
                .connections
                .get(id)
                .cloned()
                .ok_or_else(|| connection_unavailable_error(&state, id))?
        };
        Ok(connection)
    }

    pub async fn connection(&self, id: &str) -> Result<Arc<Connection>, Error> {
        let connection = self.restored_connection(id).await?;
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

    // No verify_connection call; safe on a mismatch-check path.
    pub async fn connected_account_identity_from_connection(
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
            .ok_or(Error::ProviderAccountNotConnected)?;
        scope_identity(connection.adapter.scope())
    }

    pub async fn registered_connected_account_identity(
        &self,
        connection_id: &str,
    ) -> Result<(ConnectedAccountIdentity, store::RecordId), Error> {
        let state = self.state.lock().await;
        let connection = state
            .connections
            .get(connection_id)
            .ok_or_else(|| connection_unavailable_error(&state, connection_id))?;
        let provider_account_id =
            state.account_ids.get(connection_id).ok_or(Error::ProviderAccountNotConnected)?;
        Ok((
            scope_identity(connection.adapter.scope())?,
            store::RecordId::parse(provider_account_id)?,
        ))
    }

    pub async fn connection_for_account(
        &self,
        provider_account_id: &str,
    ) -> Result<Arc<Connection>, Error> {
        self.require_registered_provider_account(provider_account_id).await?;
        let connection_id = {
            let state = self.state.lock().await;
            state
                .account_ids
                .iter()
                .find(|(_, stored)| stored.as_str() == provider_account_id)
                .map(|(connection_id, _)| connection_id.clone())
                .ok_or(Error::ProviderAccountNotConnected)?
        };
        self.connection(&connection_id).await
    }

    pub async fn connected_account_id(&self, connection_id: &str) -> Option<String> {
        let state = self.state.lock().await;
        state.account_ids.get(connection_id).cloned()
    }

    pub async fn require_registered_provider_account(
        &self,
        provider_account_id: &str,
    ) -> Result<store::RecordId, Error> {
        let account_id = store::RecordId::parse(provider_account_id)?;
        {
            let state = self.state.lock().await;
            if state.account_ids.iter().any(|(connection_id, stored)| {
                stored == provider_account_id && state.connections.contains_key(connection_id)
            }) {
                return Ok(account_id);
            }
            if state.credential_unavailable.is_empty() {
                return Err(Error::ProviderAccountNotConnected);
            }
        }
        self.reread_waiting(None).await?;
        let reconnect = self.reconnect_required().await?;
        let state = self.state.lock().await;
        if state.account_ids.iter().any(|(connection_id, stored)| {
            stored == provider_account_id && state.connections.contains_key(connection_id)
        }) {
            return Ok(account_id);
        }
        for candidate in reconnect {
            if candidate.provider_account_id.as_ref() == Some(&account_id)
                && let Some(reason) = state.credential_unavailable.get(&candidate.connection_id)
            {
                return Err(Error::CredentialStoreUnavailable { reason: *reason });
            }
        }
        Err(Error::ProviderAccountNotConnected)
    }

    pub async fn stored_account_id(&self, connection_id: &str) -> Result<store::RecordId, Error> {
        {
            let state = self.state.lock().await;
            if let Some(stored) = state.account_ids.get(connection_id) {
                return store::RecordId::parse(stored);
            }
        }
        if self.keychain_wait(connection_id).await.is_none() {
            return Err(Error::ProviderAccountNotConnected);
        }
        let loaded = self.profile_load().await?;
        let profile = loaded
            .profiles
            .iter()
            .find(|profile| profile.account.connection_id == connection_id)
            .ok_or(Error::ProviderAccountNotConnected)?;
        self.registered_account_id(profile).await?.ok_or(Error::ProviderAccountNotConnected)
    }

    pub(crate) async fn keychain_wait(
        &self,
        connection_id: &str,
    ) -> Option<CredentialStoreUnavailableReason> {
        let state = self.state.lock().await;
        match state.credential_unavailable.get(connection_id) {
            Some(reason) => Some(*reason),
            None => (self.restoring.load(Ordering::Acquire)
                && !state.connections.contains_key(connection_id))
            .then_some(CredentialStoreUnavailableReason::Slow),
        }
    }

    pub async fn listed_account(
        &self,
        provider_account_id: &str,
    ) -> Result<Option<ProviderAccount>, Error> {
        let listing = self.accounts().await?;
        let connected =
            listing.accounts.iter().find(|view| view.provider_account_id == provider_account_id);
        if let Some(view) = connected {
            let connection = self.review_capture_connection(&view.connection_id).await?;
            return Ok(Some(connection.account.clone()));
        }
        for profile in self.profile_load().await?.profiles {
            if self.keychain_wait(&profile.account.connection_id).await.is_some()
                && self
                    .registered_account_id(&profile)
                    .await?
                    .is_some_and(|id| id.as_str() == provider_account_id)
            {
                return Ok(Some(profile.account));
            }
        }
        Ok(None)
    }

    pub async fn stored_instances(
        &self,
    ) -> Result<HashMap<String, identity::ProviderInstance>, Error> {
        let loaded = self.profile_load().await?;
        let linkable = loaded.profiles.iter().filter_map(|profile| match profile_scope(profile) {
            Ok(scope) => Some((profile.account.connection_id.clone(), scope.instance().clone())),
            Err(error) => {
                tracing::warn!(code = error.code(), "a stored provider profile gives no links");
                None
            }
        });
        Ok(linkable.collect())
    }

    pub async fn require_connection_registered_account(
        &self,
        connection_id: &str,
        provider_account_id: &store::RecordId,
    ) -> Result<(), Error> {
        let state = self.state.lock().await;
        match state.account_ids.get(connection_id) {
            Some(registered) if registered == provider_account_id.as_str() => Ok(()),
            _ => Err(connection_unavailable_error(&state, connection_id)),
        }
    }

    pub async fn resolve_live_remote_branch_review(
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
                Err(Error::ProviderPageRepeated) => {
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

    pub async fn registered_inbox_accounts(&self) -> Result<Vec<InboxAccountId>, Error> {
        let state = self.state.lock().await;
        let mut accounts = Vec::with_capacity(state.account_ids.len());
        for (connection_id, provider_account_id) in &state.account_ids {
            if !state.connections.contains_key(connection_id) {
                return Err(invalid("Registered provider account has no connection"));
            }
            accounts.push(InboxAccountId {
                connection_id: connection_id.clone(),
                provider_account_id: store::RecordId::parse(provider_account_id)?,
            });
        }
        accounts.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
        Ok(accounts)
    }

    pub async fn review_capture_connection(
        &self,
        connection_id: &str,
    ) -> Result<Arc<Connection>, Error> {
        let state = self.state.lock().await;
        state
            .connections
            .get(connection_id)
            .cloned()
            .ok_or_else(|| connection_unavailable_error(&state, connection_id))
    }

    pub async fn reconnect_required(&self) -> Result<Vec<ReconnectAccount>, Error> {
        let (connected, unavailable, credential_pending) = {
            let state = self.state.lock().await;
            let connected: Vec<String> = state.connections.keys().cloned().collect();
            let unavailable: Vec<String> =
                state.unavailable.iter().map(|entry| entry.connection_id.clone()).collect();
            let credential_pending: Vec<String> = state
                .credential_unavailable
                .iter()
                .filter(|(_, reason)| reason.is_waiting())
                .map(|(connection_id, _)| connection_id.clone())
                .collect();
            (connected, unavailable, credential_pending)
        };
        let loaded = self.profile_load().await?;
        let mut accounts = Vec::new();
        for profile in loaded.profiles {
            let connection_id = &profile.account.connection_id;
            if connected.contains(connection_id) || !unavailable.contains(connection_id) {
                continue;
            }
            accounts.push(ReconnectAccount {
                connection_id: connection_id.clone(),
                provider_account_id: self.registered_account_id(&profile).await?,
                credential_pending: credential_pending.contains(connection_id),
            });
        }
        accounts.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
        Ok(accounts)
    }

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

    pub async fn connect_with_transport(
        &self,
        request: ProviderConnectRequest,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<ProviderAccountView, Error> {
        let prepared =
            crate::provider_accounts::prepare_connection(request, transport, self.caller).await?;
        let compatibility = prepared.compatibility;
        let account = prepared.account;
        let profile = prepared.profile;
        let adapter = prepared.adapter;
        let connection = Arc::new(Connection {
            account: account.clone(),
            adapter,
            verified: tokio::sync::Mutex::new(true),
            validators_seeded: tokio::sync::OnceCell::new(),
            session: None,
        });
        seed_validators(&self.sql, &connection).await?;
        {
            let _mutation = self.mutation_lock.lock().await;
            let mut state = self.state.lock().await;
            check_connection_capacity(&state, &account.connection_id)?;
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
        Ok(ProviderAccountView::new(account, provider_account_id).with_compatibility(compatibility))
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

    pub async fn connect_oauth_with_transport(
        &self,
        completion: SignInCompletion,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<ProviderAccountView, Error> {
        let prepared = crate::provider_accounts::prepare_oauth_connection(
            completion,
            transport,
            &self.sessions,
            self.caller,
        )
        .await?;
        let compatibility = prepared.compatibility;
        let account = prepared.account;
        let profile = prepared.profile;
        let scope = prepared.scope;
        let envelope = prepared.envelope;
        let publication = prepared.publication;
        let connection = Arc::new(Connection {
            account: account.clone(),
            adapter: prepared.adapter,
            verified: tokio::sync::Mutex::new(true),
            validators_seeded: tokio::sync::OnceCell::new(),
            session: Some(prepared.session),
        });
        seed_validators(&self.sql, &connection).await?;
        let publication = {
            let _mutation = self.mutation_lock.lock().await;
            let mut state = self.state.lock().await;
            check_connection_capacity(&state, &account.connection_id)?;
            let publication = crate::provider_accounts::begin_oauth_publication(
                &self.database,
                &profile,
                publication,
            )
            .await?;
            let retired_previous = retire_previous_session(&state, &account.connection_id).await?;
            let saved = crate::provider_accounts::publish_oauth_connection(
                Arc::clone(&self.database),
                Arc::clone(&self.sessions.oauth_credentials),
                profile,
                scope,
                envelope,
                publication,
                false,
            )
            .await;
            let publication = match saved {
                Ok(publication) => publication,
                Err(error) => {
                    record_failed_save(
                        &mut state,
                        &account.connection_id,
                        retired_previous,
                        &error,
                    );
                    return Err(error);
                }
            };
            install_connection(&mut state, Arc::clone(&connection));
            publication
        };
        let provider_account_id = self.register_connection(&connection).await?;
        let view = ProviderAccountView::new(account, provider_account_id)
            .with_compatibility(compatibility);
        publication.complete(view.clone()).await;
        Ok(view)
    }

    pub async fn forget_removed_copies(&self) -> Result<(), Error> {
        let mut accounts = Vec::new();
        for profile in self.profile_load().await?.profiles {
            if let Some(id) = self.registered_account_id(&profile).await? {
                accounts.push(id.as_str().to_owned());
            }
        }
        match store::issue_cache::retain_accounts(&self.sql, accounts).await {
            Err(Error::IssueCacheUnavailable) => Ok(()),
            outcome => outcome,
        }
    }

    pub async fn disconnect(&self, id: &str) -> Result<(), Error> {
        let _mutation = self.mutation_lock.lock().await;
        let (provider_account_id, session) = {
            let state = self.state.lock().await;
            (
                state.account_ids.get(id).cloned(),
                state.connections.get(id).and_then(|connection| connection.session.clone()),
            )
        };
        if let Some(session) = &session {
            session.remove().await?;
        }
        if let Err(error) = self.sql.delete_conditional_validators_for_scope(id.to_string()).await {
            if session.is_some() {
                let mut state = self.state.lock().await;
                mark_unavailable(&mut state, id, &error);
                drop(state);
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
            crate::provider_accounts::disconnect_profile(
                &database,
                &id_owned,
                credentials.as_ref(),
                oauth.as_ref(),
            )
        })
        .await
        .map_err(|_| invalid("Provider disconnect task failed; retry to inspect saved state"))?;
        let mut state = self.state.lock().await;
        state.connections.remove(id);
        state.account_ids.remove(id);
        state.credential_unavailable.remove(id);
        record_restore_mutation(&mut state, id);
        state.unavailable.retain(|entry| entry.connection_id != id);
        if let Err(error) = &result {
            state.unavailable.push(ProviderAccountUnavailable {
                connection_id: id.to_owned(),
                detail: error.to_string(),
                error_code: error.code().to_owned(),
                can_disconnect: true,
                credential_store_reason: credential_store_reason(error),
                provider_account_id: provider_account_id.clone(),
            });
        }
        drop(state);
        if let Some(account_id) = &provider_account_id {
            self.fact_refresh.cancel(account_id).await;
        }
        result
    }
}

pub(crate) async fn submit_review_to_provider(
    state: &ProviderService,
    repository: ProviderRepository,
    submission: ReviewSubmission,
) -> Result<ProviderReviewReceipt, Error> {
    let connection = state.connection(&repository.connection_id).await?;
    submit_review(&connection.adapter, connection.can_review(), &repository, submission).await
}

pub async fn merge_options_on_provider(
    state: &ProviderService,
    repository: ProviderRepository,
    number: u64,
    expected_head: &str,
) -> Result<ProviderMergeOptions, Error> {
    let (_, current) = core::resolve_current_provider_repository(state, &repository).await?;
    let connection = state.connection(&current.connection_id).await?;
    let identity = core::repository_identity(connection.adapter.scope(), &current)?;
    let blocked = ProviderMergeOptions { mode: ProviderMergeMode::Blocked, ..Default::default() };
    if !connection.can_review() {
        return Ok(ProviderMergeOptions { read_only: true, ..blocked });
    }
    if !current.can_write && !matches!(connection.adapter, Adapter::GitLab(_)) {
        return Ok(blocked);
    }
    match &connection.adapter {
        Adapter::GitHub(adapter) => adapter.merge_options(&identity, number, expected_head).await,
        Adapter::Forgejo(adapter) => adapter.merge_options(&identity, number, expected_head).await,
        Adapter::GitLab(adapter) => adapter.merge_options(&identity, number, expected_head).await,
    }
}

pub async fn change_standing_on_provider(
    state: &ProviderService,
    repository: ProviderRepository,
    number: u64,
) -> Result<domain::ChangeStanding, Error> {
    let (_, current) = core::resolve_current_provider_repository(state, &repository).await?;
    let connection = state.connection(&current.connection_id).await?;
    let identity = core::repository_identity(connection.adapter.scope(), &current)?;
    let mut standing = connection.adapter.change_standing(&identity, number).await?;
    let writable = match &connection.adapter {
        Adapter::GitLab(adapter) => {
            adapter.token_write_access().await? != TokenWriteAccess::ReadOnly
        }
        Adapter::GitHub(_) | Adapter::Forgejo(_) => current.can_write,
    };
    if !connection.can_review() || !writable {
        standing.merge_methods = standing.merge_methods.map(|_| Vec::new());
    }
    Ok(standing)
}

pub struct PipelineChecks {
    pub passed: bool,
    pub rerunnable: bool,
    pub jobs: Vec<ProviderCheck>,
    pub count: usize,
}

pub async fn pipeline_checks_on_provider(
    state: &ProviderService,
    repository: ProviderRepository,
    number: u64,
    expected_head: &str,
) -> Result<Option<PipelineChecks>, Error> {
    let (_, current) = core::resolve_current_provider_repository(state, &repository).await?;
    let connection = state.connection(&current.connection_id).await?;
    let identity = core::repository_identity(connection.adapter.scope(), &current)?;
    let adapter = &connection.adapter;
    let Some(found) = adapter.head_pipeline(&identity, number, expected_head).await? else {
        return Ok(None);
    };
    let mut checks =
        PipelineChecks { passed: false, rerunnable: false, jobs: Vec::new(), count: 0 };
    if let Some(pipeline) = found {
        let page = core::collect_reference_check_pages(
            |cursor| adapter.pipeline_jobs(&identity, &pipeline, cursor),
            core::ReferenceCheckSelection::All,
        )
        .await?;
        checks.passed = pipeline.passed;
        checks.rerunnable = pipeline.sha == expected_head;
        checks.count = page.items.len() + usize::from(page.next_cursor.is_some());
        checks.jobs = page.items;
    }
    Ok(Some(checks))
}

pub async fn unpassed_head_runs_on_provider(
    state: &ProviderService,
    repository: ProviderRepository,
    expected_head: &str,
) -> Result<Vec<ProviderCheck>, Error> {
    let (_, current) = core::resolve_current_provider_repository(state, &repository).await?;
    let connection = state.connection(&current.connection_id).await?;
    let identity = core::repository_identity(connection.adapter.scope(), &current)?;
    connection.adapter.unpassed_head_runs(&identity, expected_head).await
}

pub async fn reviewer_candidates_on_provider(
    state: &ProviderService,
    repository: ProviderRepository,
    query: &str,
) -> Result<Vec<ProviderReviewerCandidate>, Error> {
    let (_, current) = core::resolve_current_provider_repository(state, &repository).await?;
    let connection = state.connection(&current.connection_id).await?;
    let identity = core::repository_identity(connection.adapter.scope(), &current)?;
    if !connection.can_review() || !current.can_write {
        return Err(Error::ProviderPermissionDenied {
            provider: connection.adapter.scope().instance().kind().label().to_owned(),
        });
    }
    match &connection.adapter {
        Adapter::GitHub(adapter) => adapter.assignable_reviewers(&identity, query).await,
        Adapter::GitLab(adapter) => adapter.assignable_reviewers(&identity, query).await,
        Adapter::Forgejo(adapter) => adapter.assignable_reviewers(&identity, query).await,
    }
}

pub async fn open_pull_request_on_provider(
    state: &ProviderService,
    repository: ProviderRepository,
    new: &NewPullRequest,
) -> Result<Option<u64>, Error> {
    let connection = state.connection(&repository.connection_id).await?;
    open_pull_request(&connection.adapter, connection.can_review(), &repository, new).await
}

pub async fn pull_request_action_on_provider(
    state: &ProviderService,
    repository: ProviderRepository,
    number: u64,
    expected_head: &str,
    action: &ProviderPullRequestAction,
) -> Result<ProviderPullRequestActionReceipt, Error> {
    let connection = state.connection(&repository.connection_id).await?;
    pull_request_action(
        &connection.adapter,
        connection.can_review(),
        &repository,
        number,
        expected_head,
        action,
    )
    .await
}

pub(crate) async fn reconcile_review_with_provider(
    state: &ProviderService,
    repository: ProviderRepository,
    submission: ReviewSubmission,
    server_started_at: Option<i64>,
) -> Result<ReviewPresence, Error> {
    let connection = state.connection(&repository.connection_id).await?;
    reconcile_review(
        &connection.adapter,
        connection.can_review(),
        &repository,
        submission,
        server_started_at,
    )
    .await
}

pub(crate) async fn server_clock_seconds_from_provider(
    state: &ProviderService,
    repository: ProviderRepository,
) -> Result<Option<i64>, Error> {
    let connection = state.connection(&repository.connection_id).await?;
    server_clock_seconds(&connection.adapter).await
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

    fn pull_request_action(
        &self,
        repository: ProviderRepository,
        number: u64,
        expected_head: String,
        action: ProviderPullRequestAction,
    ) -> ProviderFuture<'_, ProviderPullRequestActionReceipt> {
        Box::pin(async move {
            pull_request_action_on_provider(self, repository, number, &expected_head, &action).await
        })
    }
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

fn record_restore_mutation(state: &mut ProviderConnections, connection_id: &str) {
    if let Some(mutations) = &mut state.restore_mutations {
        mutations.insert(connection_id.to_owned());
    }
}

fn retain_mutated_accounts(
    previous: &ProviderConnections,
    restored: &mut ProviderConnections,
    mutations: &BTreeSet<String>,
) {
    for connection_id in mutations {
        restored.connections.remove(connection_id);
        restored.account_ids.remove(connection_id);
        restored.credential_unavailable.remove(connection_id);
        restored.unavailable.retain(|entry| &entry.connection_id != connection_id);
        if let Some(connection) = previous.connections.get(connection_id) {
            restored.connections.insert(connection_id.clone(), Arc::clone(connection));
        }
        if let Some(account_id) = previous.account_ids.get(connection_id) {
            restored.account_ids.insert(connection_id.clone(), account_id.clone());
        }
        if let Some(reason) = previous.credential_unavailable.get(connection_id) {
            restored.credential_unavailable.insert(connection_id.clone(), *reason);
        }
        if let Some(unavailable) =
            previous.unavailable.iter().find(|entry| &entry.connection_id == connection_id)
        {
            restored.unavailable.push(unavailable.clone());
        }
    }
    restored.unavailable.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
}

fn install_connection(state: &mut ProviderConnections, connection: Arc<Connection>) {
    let connection_id = connection.account.connection_id.clone();
    record_restore_mutation(state, &connection_id);
    state.unavailable.retain(|entry| entry.connection_id != connection_id);
    state.credential_unavailable.remove(&connection_id);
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
            let compatibility =
                crate::provider_accounts::account_compatibility(&connection.account)?;
            Ok(ProviderAccountView::new(connection.account.clone(), provider_account_id)
                .with_compatibility(compatibility))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    accounts.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
    Ok(ProviderAccountListing { accounts, unavailable: state.unavailable.clone() })
}

fn restore_connection(
    profile: &ProviderProfile,
    credentials: &dyn ApiCredentialStore,
    sessions: &Arc<SessionDependencies>,
    transport_factory: &dyn ProviderTransportFactory,
    caller: SpendCaller,
) -> Result<Arc<Connection>, Error> {
    let RestoredAdapter { adapter, session } = restore_adapter_with_transport(
        profile,
        AdapterCredential::Stored { credentials, sessions },
        transport_factory.for_profile(profile)?,
        caller,
    )?;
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
    transport_factory: &dyn ProviderTransportFactory,
    caller: SpendCaller,
    existing: &HashMap<String, Arc<Connection>>,
) -> Result<ProviderConnections, Error> {
    let mut state = ProviderConnections {
        connections: HashMap::new(),
        account_ids: HashMap::new(),
        credential_unavailable: HashMap::new(),
        restore_mutations: None,
        unavailable: loaded
            .unavailable
            .into_iter()
            .map(|entry| unavailable_entry(entry.connection_id, &entry.error, false))
            .collect(),
    };
    for profile in loaded.profiles {
        let connection_id = profile.account.connection_id.clone();
        if let Some(connection) = existing.get(&connection_id) {
            state.connections.insert(connection_id, Arc::clone(connection));
            continue;
        }
        match restore_connection(&profile, credentials, sessions, transport_factory, caller) {
            Ok(connection) => {
                state.connections.insert(profile.account.connection_id.clone(), connection);
            }
            Err(error) => {
                if let Error::CredentialStoreUnavailable { reason } = &error {
                    state.credential_unavailable.insert(connection_id, *reason);
                }
                state.unavailable.push(unavailable_entry(
                    profile.account.connection_id,
                    &error,
                    true,
                ));
            }
        }
    }
    state.unavailable.sort_by(|left, right| left.connection_id.cmp(&right.connection_id));
    Ok(state)
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn remote_branch_review_unavailable(
    reason: RemoteBranchReviewUnavailableReason,
) -> ResolveRemoteBranchReviewResolution {
    ResolveRemoteBranchReviewResolution::Unavailable { reason }
}

impl ReviewDraftProvider for ProviderService {
    fn connected_account_identity<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> ReviewProviderFuture<'a, ConnectedAccountIdentity> {
        Box::pin(self.connected_account_identity_from_connection(connection_id))
    }

    fn submit_review(
        &self,
        repository: ProviderRepository,
        submission: ReviewSubmission,
    ) -> ReviewProviderFuture<'_, ProviderReviewReceipt> {
        Box::pin(submit_review_to_provider(self, repository, submission))
    }

    fn server_clock_seconds(
        &self,
        repository: ProviderRepository,
    ) -> ReviewProviderFuture<'_, Option<i64>> {
        Box::pin(server_clock_seconds_from_provider(self, repository))
    }

    fn reconcile_review(
        &self,
        repository: ProviderRepository,
        submission: ReviewSubmission,
        server_started_at: Option<i64>,
    ) -> ReviewProviderFuture<'_, ReviewPresence> {
        Box::pin(reconcile_review_with_provider(self, repository, submission, server_started_at))
    }
}
