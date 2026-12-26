use std::sync::Arc;

use providers::contract::dto::ForgeRepositoryListing;
use providers::contract::time::{Clock, SystemClock};
use providers::contract::{
    auth::{ApiCredentialStore, ApiToken, AuthScheme, BoundCredential, OsApiCredentialStore},
    identity,
};
use providers::oauth::attempt::{SignInCommitGuard, SignInCompletion, SignInPublication};
use providers::oauth::config::{OAuthClientConfig, api_origin, scopes_for, web_origin};
use providers::oauth::secret::{
    OAuthCredentialEnvelope, OAuthCredentialStore, OsOAuthCredentialStore,
};
use providers::oauth::session::{
    MetadataFuture, OAuthMetadataSink, OAuthRefreshLock, OAuthSession, OAuthSessionParts,
    RefreshLockFuture,
};
use providers::transport::{
    ApiClient, HttpTransport, ReqwestTransport, SpendCaller, TransportConfig,
    diagnostics::CredentialSource, origin::InstanceOrigin,
};
use shared_errors::{Error, PROVIDER_NOT_FOUND_STATUS, Result};
use shared_types::forge_repository::ForgeRepositoryQuery;
use shared_types::provider::{
    ProviderAccount, ProviderCompatibility, ProviderConnectRequest, ProviderIssue,
    ProviderIssueCommentOutcome, ProviderIssuePage, ProviderIssueState, ProviderIssueTransition,
    ProviderProfile, ProviderRepository, ProviderTokenKind,
};
use shared_types::{MappedProviderRepository, RemoteEntry};

use crate::forge_repositories::ForgeRepositorySource;
use crate::provider_adapter::{
    Adapter, AdapterCredential, ProviderTransportFactory, SessionDependencies,
    SystemProviderTransportFactory, VerifiedConnection, oauth_refresh_limiter,
    restore_adapter_with_transport, scope_identity,
};
use crate::provider_commands::{
    ProviderFuture, ProviderIssueBrowserSource, ProviderIssueListSource, map_account_repository,
    page_cursor, persist_repository_rename, profile_scope, provider_issue_page,
    repository_identity,
};

const ACCOUNT_TABLE: &str = "provider profiles";
const ACCOUNT_MISSING: &str = "provider account is not configured";
const PROFILE_MISSING: &str = "Provider profile does not exist";
const PROFILE_NOT_OAUTH: &str = "Provider profile no longer uses OAuth";
const PENDING_ACCOUNT: &str = "pending";
const PROFILE_TABLE: &str = "provider_profiles_v1";
const REFRESH_LOCK_TASK_FAILED: &str = "Provider refresh lock task failed";
const CREDENTIAL_TASK_FAILED: &str =
    "Provider credential task failed; reconnect to inspect saved state";
const PROVIDER_PROJECT_ACCESS_DENIED_STATUS: u16 = 403;

pub fn refuse_oauth_replacement(
    database: &store::SqlStore,
    profile: &ProviderProfile,
) -> Result<()> {
    if store::get_provider_profile(database, &profile.account.connection_id)?
        .is_some_and(|current| current.oauth.is_some())
    {
        return Err(Error::ProviderAccountInUse {
            connection_id: profile.account.connection_id.clone(),
        });
    }
    Ok(())
}

pub fn admit_provider_issue_repository(
    profile: &ProviderProfile,
    repository: &str,
    remotes: &[RemoteEntry],
) -> Result<()> {
    let requested = identity::RepositoryLocator::parse(repository)?.full_path();
    let origin = InstanceOrigin::parse(&profile.account.web_origin)?;
    let (identities, _) = crate::repository_provider_links::partition_remote_identities(remotes);
    let matching_host: Vec<_> = identities
        .iter()
        .filter(|identity| {
            identity.host.eq_ignore_ascii_case(origin.host())
                && crate::repository_provider_links::ports_match(
                    identity.port,
                    origin.port(),
                    identity.is_ssh,
                )
        })
        .collect();
    if matching_host.is_empty()
        || matching_host.iter().any(|identity| !identity.full_path.eq_ignore_ascii_case(&requested))
    {
        return Err(Error::ProviderRepositoryNotAdmitted { repository: requested });
    }
    Ok(())
}

struct StoreOAuthRefreshLock {
    lock: store::ProviderRefreshLock,
}

impl OAuthRefreshLock for StoreOAuthRefreshLock {
    fn acquire(&self, scope: &identity::AccountScope) -> RefreshLockFuture<'_> {
        let lock = self.lock.clone();
        let connection_id = scope.id();
        Box::pin(async move {
            let guard =
                tokio::task::spawn_blocking(move || lock.acquire(&connection_id)).await.map_err(
                    |_| Error::Validation { reason: REFRESH_LOCK_TASK_FAILED.to_owned() },
                )??;
            Ok(Box::new(guard) as Box<dyn Send>)
        })
    }
}

struct ProfileMetadataSink {
    database: Arc<store::SqlStore>,
}

impl OAuthMetadataSink for ProfileMetadataSink {
    fn record(
        &self,
        scope: identity::AccountScope,
        record: shared_types::provider::ProviderOAuthGrantRecord,
    ) -> MetadataFuture<'_> {
        let database = Arc::clone(&self.database);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let connection_id = scope.id();
                with_account_refresh_lock(&database, &connection_id, || {
                    let mut profile = store::get_provider_profile(&database, &connection_id)?
                        .ok_or_else(|| Error::Validation { reason: PROFILE_MISSING.to_owned() })?;
                    if profile.oauth.is_none() {
                        return Err(Error::Validation { reason: PROFILE_NOT_OAUTH.to_owned() });
                    }
                    profile.oauth = Some(record);
                    store::validate_provider_profile(&profile)?;
                    store::put_provider_profile(&database, &profile)
                })
            })
            .await
            .map_err(|_| Error::Validation {
                reason: "Provider OAuth metadata task failed".to_owned(),
            })?
        })
    }
}

pub fn session_dependencies(
    database: Arc<store::SqlStore>,
    oauth_credentials: Arc<dyn OAuthCredentialStore>,
) -> Result<Arc<SessionDependencies>> {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    session_dependencies_with_clock(database, oauth_credentials, clock)
}

fn session_dependencies_with_clock(
    database: Arc<store::SqlStore>,
    oauth_credentials: Arc<dyn OAuthCredentialStore>,
    clock: Arc<dyn Clock>,
) -> Result<Arc<SessionDependencies>> {
    Ok(Arc::new(SessionDependencies {
        oauth_credentials,
        refresh_lock: Arc::new(StoreOAuthRefreshLock { lock: database.provider_refresh_lock() }),
        metadata: Arc::new(ProfileMetadataSink { database }),
        refresh_limiter: oauth_refresh_limiter(Arc::clone(&clock))?,
        clock,
    }))
}

pub struct PreparedConnection {
    pub compatibility: Option<ProviderCompatibility>,
    pub account: ProviderAccount,
    pub profile: ProviderProfile,
    pub adapter: Adapter,
}

pub struct PreparedOAuthConnection {
    pub compatibility: Option<ProviderCompatibility>,
    pub account: ProviderAccount,
    pub profile: ProviderProfile,
    pub adapter: Adapter,
    pub session: Arc<OAuthSession>,
    pub envelope: OAuthCredentialEnvelope,
    pub scope: identity::AccountScope,
    pub publication: SignInPublication,
}

pub async fn prepare_oauth_connection(
    completion: SignInCompletion,
    transport: Arc<dyn HttpTransport>,
    sessions: &SessionDependencies,
    caller: SpendCaller,
) -> Result<PreparedOAuthConnection> {
    let kind = completion.kind;
    let api = InstanceOrigin::parse(api_origin(kind))?;
    let web = InstanceOrigin::parse(web_origin(kind))?;
    let instance =
        identity::ProviderInstance::new(kind, identity::Deployment::Cloud, api.clone(), web);
    let pending = identity::AccountScope::new(instance, identity::AccountId::new(PENDING_ACCOUNT)?);
    let token = completion.token.access.to_api_token()?;
    let credential = BoundCredential::new(pending, api, AuthScheme::Bearer, token)?;
    let (client, login) =
        ApiClient::new(credential, Arc::clone(&transport), caller)?.authenticate().await?;
    let scope = client.scope().clone();
    let prepared = OAuthSession::prepare(
        OAuthSessionParts {
            scope: scope.clone(),
            config: OAuthClientConfig::new(kind, &completion.client_id)?,
            grant: completion.grant,
            scopes: scopes_for(kind, completion.scope_profile),
            credentials: Arc::clone(&sessions.oauth_credentials),
            metadata: Arc::clone(&sessions.metadata),
            transport: Arc::clone(&transport),
            clock: Arc::clone(&sessions.clock),
            refresh_limiter: Arc::clone(&sessions.refresh_limiter),
            refresh_lock: Some(Arc::clone(&sessions.refresh_lock)),
        },
        completion.token,
    )?;
    let adapter = Adapter::for_kind(kind, client)?;
    let VerifiedConnection { version, compatibility } = adapter.verify_compatibility().await?;
    let account = ProviderAccount {
        connection_id: scope.id(),
        kind,
        deployment: shared_types::provider::ProviderDeployment::Cloud,
        account_id: scope.account().as_str().to_owned(),
        login,
        api_origin: scope.instance().origin().canonical(),
        web_origin: scope.instance().web_origin().canonical(),
        server_version: version.release().map(str::to_owned),
    };
    let session = Arc::new(prepared.session);
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        prepared.token,
    )?;
    let client = ApiClient::new(credential, transport, caller)?
        .with_credential_source(CredentialSource::Stored)?
        .with_session(Arc::clone(&session))?;
    let adapter = Adapter::for_kind(kind, client)?;
    let profile = ProviderProfile {
        account: account.clone(),
        token_kind: ProviderTokenKind::OAuth,
        proxy: None,
        trusted_root_pem: None,
        oauth: Some(prepared.record),
    };
    store::validate_provider_profile(&profile)?;
    Ok(PreparedOAuthConnection {
        compatibility,
        account,
        profile,
        adapter,
        session,
        envelope: prepared.envelope,
        scope,
        publication: completion.publication,
    })
}

pub async fn begin_oauth_publication(
    database: &store::SqlStore,
    profile: &ProviderProfile,
    publication: SignInPublication,
) -> Result<SignInCommitGuard> {
    store::preflight_provider_profile(database, profile)?;
    publication.acquire().await
}

pub async fn publish_oauth_connection(
    database: Arc<store::SqlStore>,
    credentials: Arc<dyn OAuthCredentialStore>,
    profile: ProviderProfile,
    scope: identity::AccountScope,
    envelope: OAuthCredentialEnvelope,
    guard: SignInCommitGuard,
    refuse_existing_oauth: bool,
) -> Result<SignInCommitGuard> {
    tokio::task::spawn_blocking(move || {
        persist_oauth_profile_with_credential(&database, &profile, refuse_existing_oauth, || {
            credentials.save(&scope, &envelope)
        })
    })
    .await
    .map_err(|_| Error::Validation { reason: CREDENTIAL_TASK_FAILED.to_owned() })??;
    Ok(guard)
}

pub fn persist_oauth_profile_with_credential(
    database: &store::SqlStore,
    profile: &ProviderProfile,
    refuse_existing_oauth: bool,
    save_credential: impl FnOnce() -> Result<()>,
) -> Result<()> {
    with_account_refresh_lock(database, &profile.account.connection_id, || {
        if refuse_existing_oauth {
            refuse_oauth_replacement(database, profile)?;
        }
        persist_profile_with_credential(database, profile, save_credential)
    })
}

pub fn connect_transport(request: &ProviderConnectRequest) -> Result<Arc<dyn HttpTransport>> {
    let config = TransportConfig {
        proxy: request.proxy.clone(),
        trusted_root_pem: request
            .trusted_root_pem
            .iter()
            .map(|pem| pem.as_bytes().to_vec())
            .collect(),
        ..TransportConfig::default()
    };
    Ok(Arc::new(ReqwestTransport::new(config)?))
}

pub async fn prepare_connection(
    mut request: ProviderConnectRequest,
    transport: Arc<dyn HttpTransport>,
    caller: SpendCaller,
) -> Result<PreparedConnection> {
    let api = InstanceOrigin::parse(&request.api_origin)?;
    let web = InstanceOrigin::parse(&request.web_origin)?;
    let instance =
        identity::ProviderInstance::new(request.kind, request.deployment, api.clone(), web);
    let scope = identity::AccountScope::new(instance, identity::AccountId::new(PENDING_ACCOUNT)?);
    let scheme = match (request.kind, request.token_kind) {
        (identity::ProviderKind::GitLab, ProviderTokenKind::PersonalAccess) => {
            AuthScheme::GitLabPrivateToken
        }
        _ => AuthScheme::Bearer,
    };
    let token = ApiToken::from_secret(std::mem::take(&mut *request.token).into_bytes())?;
    let credential = BoundCredential::new(scope, api, scheme, token)?;
    let (client, login) = ApiClient::new(credential, transport, caller)?.authenticate().await?;
    let adapter =
        Adapter::for_kind(request.kind, client.with_credential_source(CredentialSource::Stored)?)?;
    let VerifiedConnection { version, compatibility } = adapter.verify_compatibility().await?;
    let scope = adapter.scope();
    let account = ProviderAccount {
        connection_id: scope.id(),
        kind: request.kind,
        deployment: request.deployment,
        account_id: scope.account().as_str().to_owned(),
        login,
        api_origin: scope.instance().origin().canonical(),
        web_origin: scope.instance().web_origin().canonical(),
        server_version: version.release().map(str::to_owned),
    };
    let profile = ProviderProfile {
        account: account.clone(),
        token_kind: request.token_kind,
        proxy: request.proxy,
        trusted_root_pem: request.trusted_root_pem,
        oauth: None,
    };
    store::validate_provider_profile(&profile)?;
    Ok(PreparedConnection { compatibility, account, profile, adapter })
}

pub fn persist_pat_profile_with_credential(
    database: &store::SqlStore,
    profile: &ProviderProfile,
    oauth_credentials: &dyn OAuthCredentialStore,
    save_credential: impl FnOnce() -> Result<()>,
) -> Result<()> {
    with_account_refresh_lock(database, &profile.account.connection_id, || {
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
                    table: PROFILE_TABLE.into(),
                    detail: "New credential saved, but previous OAuth credential removal failed; reconnect or disconnect to retry".into(),
                })?;
            }
            Ok(())
        })
    })
}

fn with_account_refresh_lock<T>(
    database: &store::SqlStore,
    id: &str,
    operation: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let _lock = database.provider_refresh_lock().acquire(id)?;
    operation()
}

pub fn persist_profile_with_credential(
    database: &store::SqlStore,
    profile: &ProviderProfile,
    save_credential: impl FnOnce() -> Result<()>,
) -> Result<()> {
    store::preflight_provider_profile(database, profile)?;
    save_credential()?;
    store::put_provider_profile(database, profile).map_err(|error| Error::Store {
        operation: "save_provider_profile_after_credential",
        table: PROFILE_TABLE.into(),
        detail: format!(
            "Credential saved, but profile persistence failed; reconnect to retry: {error}"
        ),
    })
}

pub fn disconnect_profile(
    database: &store::SqlStore,
    id: &str,
    credentials: &dyn ApiCredentialStore,
    oauth_credentials: &dyn OAuthCredentialStore,
) -> Result<()> {
    with_account_refresh_lock(database, id, || {
        let profile = store::get_provider_profile(database, id)?
            .ok_or_else(|| Error::Validation { reason: PROFILE_MISSING.to_owned() })?;
        let scope = profile_scope(&profile)?;
        credentials.disconnect(&scope)?;
        if profile.oauth.is_some() {
            oauth_credentials.disconnect(&scope)?;
        }
        store::remove_provider_profile(database, id).map_err(|error| Error::Store {
            operation: "remove_provider_profile_after_credential",
            table: PROFILE_TABLE.into(),
            detail: format!(
                "Credential removed, but profile removal failed; retry disconnect: {error}"
            ),
        })
    })
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedAccount {
    pub account: ProviderAccount,
    pub compatibility: Option<ProviderCompatibility>,
    pub token_kind: ProviderTokenKind,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedAccounts {
    pub accounts: Vec<SavedAccount>,
    pub unavailable: Vec<SavedAccountUnavailable>,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedAccountUnavailable {
    pub connection_id: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_store_reason: Option<shared_errors::CredentialStoreUnavailableReason>,
}

pub fn account_compatibility(account: &ProviderAccount) -> Result<Option<ProviderCompatibility>> {
    match account.kind {
        identity::ProviderKind::GitHub | identity::ProviderKind::Forgejo => Ok(None),
        identity::ProviderKind::GitLab => providers::gitlab::account_compatibility(
            account.deployment,
            account.server_version.as_deref(),
        )
        .map(Some),
    }
}

pub fn list(store: &store::SqlStore) -> Result<SavedAccounts> {
    let loaded = store::list_provider_profiles(store)?;
    Ok(SavedAccounts {
        accounts: loaded
            .profiles
            .into_iter()
            .map(|profile| {
                Ok(SavedAccount {
                    compatibility: account_compatibility(&profile.account)?,
                    account: profile.account,
                    token_kind: profile.token_kind,
                })
            })
            .collect::<Result<Vec<_>>>()?,
        unavailable: loaded
            .unavailable
            .into_iter()
            .map(|failure| SavedAccountUnavailable {
                connection_id: failure.connection_id,
                detail: failure.error.to_string(),
                credential_store_reason: match &failure.error {
                    Error::CredentialStoreUnavailable { reason } => Some(*reason),
                    _ => None,
                },
            })
            .collect(),
    })
}

pub struct Session {
    store: Arc<store::SqlStore>,
    adapter: Adapter,
}

impl ForgeRepositorySource for Session {
    fn list_forge_repositories<'a>(
        &'a self,
        _connection_id: &'a str,
        query: &'a ForgeRepositoryQuery,
    ) -> ProviderFuture<'a, ForgeRepositoryListing> {
        Box::pin(async move { self.adapter.list_forge_repositories(query).await })
    }
}

impl Session {
    pub async fn open(
        store: Arc<store::SqlStore>,
        connection_id: &str,
        supplied: Option<ApiToken>,
    ) -> Result<Self> {
        Self::open_with_dependencies(
            store,
            connection_id,
            supplied,
            &OsApiCredentialStore,
            Arc::new(OsOAuthCredentialStore),
            Arc::new(SystemClock),
            &SystemProviderTransportFactory,
        )
        .await
    }

    pub async fn open_with_dependencies(
        store: Arc<store::SqlStore>,
        connection_id: &str,
        supplied: Option<ApiToken>,
        credentials: &dyn ApiCredentialStore,
        oauth_credentials: Arc<dyn OAuthCredentialStore>,
        clock: Arc<dyn Clock>,
        transport_factory: &dyn ProviderTransportFactory,
    ) -> Result<Self> {
        let profile = store::get_provider_profile(&store, connection_id)?.ok_or_else(|| {
            Error::RecordNotFound { table: ACCOUNT_TABLE, detail: ACCOUNT_MISSING.to_owned() }
        })?;
        let sessions =
            session_dependencies_with_clock(Arc::clone(&store), oauth_credentials, clock)?;
        let credential = match supplied {
            Some(token) => AdapterCredential::Supplied(token),
            None => AdapterCredential::Stored { credentials, sessions: &sessions },
        };
        let restored = restore_adapter_with_transport(
            &profile,
            credential,
            transport_factory.for_profile(&profile)?,
            SpendCaller::Cli,
        )?;
        restored.adapter.verify_connection().await?;
        Ok(Self { store, adapter: restored.adapter })
    }

    pub async fn token_expiry(&self) -> Result<Option<providers::gitlab::TokenExpiryDay>> {
        self.adapter.token_expiry().await
    }

    pub async fn map(&self, full_path: &str) -> Result<ProviderRepository> {
        self.adapter.mapped_repository_within_token_scope(full_path).await
    }

    pub async fn map_linked_with_remote_id(
        &self,
        full_path: &str,
        supplied_remote_id: Option<&str>,
    ) -> Result<MappedProviderRepository> {
        let locator = identity::RepositoryLocator::parse(full_path)?;
        let account = scope_identity(self.adapter.scope())?;
        let record = self
            .store
            .find_provider_account_by_natural_key(
                account.provider_kind,
                account.host,
                account.origin.canonical(),
                account.remote_account_id,
            )
            .await?;
        let cached = match &record {
            Some(record) => {
                self.store
                    .find_provider_repository_by_full_path(record.id.clone(), full_path.to_owned())
                    .await?
            }
            None => None,
        };
        let remote_id = supplied_remote_id
            .or_else(|| cached.as_ref().map(|record| record.remote_repository_id.as_str()));
        if let (Some(supplied), Some(cached)) = (supplied_remote_id, &cached)
            && supplied != cached.remote_repository_id.as_str()
        {
            return Err(Error::ProviderRepositoryIdentityChanged {
                full_path: full_path.to_owned(),
            });
        }
        if supplied_remote_id.is_some()
            && self.adapter.scope().instance().kind() != identity::ProviderKind::GitLab
        {
            return Err(Error::Validation {
                reason: "numeric project id is only supported for GitLab".to_owned(),
            });
        }
        let mapped = map_account_repository(
            &self.adapter.scope().id(),
            self.adapter.scope().instance().kind(),
            &locator,
            remote_id,
            || self.adapter.repository_within_token_scope(&locator),
            |id| async move { self.adapter.repository_by_remote_id_within_token_scope(&id).await },
        )
        .await?;
        if let (Some(account), Some(cached)) = (&record, &cached)
            && cached.remote_repository_id != mapped.repository.remote_id
        {
            let previous_id = identity::RemoteRepositoryId::new(&cached.remote_repository_id)?;
            let previous =
                match self.adapter.repository_by_remote_id_within_token_scope(&previous_id).await {
                    Ok(previous) => previous,
                    Err(Error::ProviderResponse { status_code, .. })
                        if [PROVIDER_NOT_FOUND_STATUS, PROVIDER_PROJECT_ACCESS_DENIED_STATUS]
                            .contains(&status_code) =>
                    {
                        self.store
                            .supersede_provider_repository_path(
                                cached.clone(),
                                mapped.repository.remote_id.clone(),
                                mapped.repository.full_path.clone(),
                            )
                            .await?;
                        return Ok(mapped);
                    }
                    Err(error) => return Err(error),
                };
            if previous.full_path.eq_ignore_ascii_case(full_path) {
                return Err(Error::ProviderRepositoryIdentityChanged {
                    full_path: full_path.to_owned(),
                });
            }
            self.store
                .rename_provider_repository(
                    account.id.clone(),
                    cached.remote_repository_id.clone(),
                    previous.full_path,
                )
                .await?;
            self.store
                .register_pull_request_cache(store::PullRequestCacheRegistration {
                    provider_kind: account.provider_kind,
                    deployment: account.deployment,
                    host: account.host.clone(),
                    origin: account.origin.clone(),
                    remote_account_id: account.remote_account_id.clone(),
                    credential_reference: account.credential_reference.clone(),
                    login: account.login.clone(),
                    remote_repository_id: mapped.repository.remote_id.clone(),
                    display_name: mapped.repository.full_path.clone(),
                    full_path: mapped.repository.full_path.clone(),
                })
                .await?;
        }
        if let Some(cached) = &cached {
            persist_repository_rename(&self.store, &cached.provider_account_id, &mapped).await?;
        }
        Ok(mapped)
    }

    pub async fn issue(
        &self,
        repository: ProviderRepository,
        number: u64,
    ) -> Result<ProviderIssue> {
        let identity = repository_identity(self.adapter.scope(), &repository)?;
        self.adapter.issue(&identity, number, &|_| Ok(())).await
    }

    pub async fn transition_issue(
        &self,
        repository: ProviderRepository,
        number: u64,
        transition: ProviderIssueTransition,
    ) -> Result<ProviderIssue> {
        let identity = repository_identity(self.adapter.scope(), &repository)?;
        self.adapter.transition_issue(&identity, number, transition).await
    }

    pub async fn comment_on_issue(
        &self,
        repository: ProviderRepository,
        number: u64,
        body: String,
    ) -> Result<ProviderIssueCommentOutcome> {
        let identity = repository_identity(self.adapter.scope(), &repository)?;
        let outcome = self.adapter.comment_on_issue(&identity, number, &body).await?;
        Ok(crate::provider_adapter::issue_comment_outcome(outcome))
    }
}

impl ProviderIssueListSource for Session {
    fn list_issue_page<'a>(
        &'a self,
        repository: &'a ProviderRepository,
        cursor: Option<String>,
        state: ProviderIssueState,
    ) -> ProviderFuture<'a, ProviderIssuePage> {
        Box::pin(async move {
            let identity = repository_identity(self.adapter.scope(), repository)?;
            let page = self.adapter.list_issues(&identity, page_cursor(cursor)?, state).await?;
            Ok(provider_issue_page(page))
        })
    }
}

impl ProviderIssueBrowserSource for Session {
    fn issue_browser_repository<'a>(
        &'a self,
        repository: &'a ProviderRepository,
    ) -> ProviderFuture<'a, (identity::AccountScope, providers::contract::dto::RepositorySummary)>
    {
        Box::pin(async move {
            let identity = repository_identity(self.adapter.scope(), repository)?;
            let mapped = self.adapter.repository_within_token_scope(identity.locator()).await?;
            Ok((self.adapter.scope().clone(), mapped))
        })
    }
}
