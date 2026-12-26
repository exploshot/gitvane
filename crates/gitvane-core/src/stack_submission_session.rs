use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use providers::contract::auth::{ApiCredentialStore, ApiToken, OsApiCredentialStore};
use providers::contract::identity::AccountScope;
use providers::git_config_credentials::{GitConfigCredentialSource, GitConfigCredentials};
use providers::token_credentials::{
    StoredAccount, StoredProviderCredentialSource, account_answers,
};
use providers::transport::SpendCaller;
use shared_errors::{Error, Result};
use shared_types::automatic_fetch::AutomaticFetchChoice;
use shared_types::provider::{
    ProviderAccountListing, ProviderAccountView, ProviderProfile, ProviderTokenKind,
};
use shared_types::{
    ProviderRepositoryKey, StackOperation, StackOperationKind, StackStepAction, StackStepState,
};
use workspace_runtime::app_data::DataDirectory;
use workspace_runtime::dashboard_session::DashboardSession;

use crate::cli_provider::{
    HeadlessConnection, LinkedAccount, LinkedAccountLookup, find_linked_account,
    persisted_link_profile,
};
use crate::provider_commands::ProviderFuture;
use crate::repository_provider_links;
use crate::stack_commands::{STACK_SERVICES, list_recoverable_stack_operation_candidates_impl};
use crate::stack_journal::block_on;
use crate::stack_submission::{SubmissionConnection, SubmissionProvider};
use crate::stack_submission_recovery;

const UNCERTAIN_SUBMISSION_MISSING: &str = "no uncertain submission exists for this stack";
const UNCERTAIN_SUBMISSION_AMBIGUOUS: &str =
    "more than one uncertain submission exists for this stack";
const CREDENTIAL_STATE_UNAVAILABLE: &str = "provider credential selection state is unavailable";
const SCHEME_SEPARATOR: &str = "://";
const PATH_SEPARATOR: char = '/';
const CONNECTION_MISMATCH: &str = "stack submission connection names another account";

pub type CredentialWarningSink = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Clone, serde::Serialize)]
pub struct LinkedAccountMutation {
    #[serde(skip)]
    pub linked: LinkedAccount,
}

#[derive(Clone, serde::Serialize)]
pub struct LinkedAccountLookupMutation {
    #[serde(skip)]
    pub lookup: LinkedAccountLookup,
}

pub fn find_linked_account_blocking(
    sql: &Arc<store::SqlStore>,
    canonical: &Path,
    common: &Path,
) -> Result<LinkedAccountLookupMutation> {
    let discovery = repository_provider_links::repository_link_discovery(canonical, common)?;
    let lookup = block_on(find_linked_account(sql, discovery))?;
    Ok(LinkedAccountLookupMutation { lookup })
}

pub fn resolve_linked_account_blocking(
    sql: &Arc<store::SqlStore>,
    canonical: &Path,
    common: &Path,
) -> Result<LinkedAccountMutation> {
    let linked = find_linked_account_blocking(sql, canonical, common)?.lookup.into_linked()?;
    Ok(LinkedAccountMutation { linked })
}

pub struct LinkedSubmissionProvider {
    account: ProviderAccountView,
    connection: Arc<HeadlessConnection>,
    repository: ProviderRepositoryKey,
    warnings: CredentialWarningSink,
}

impl LinkedSubmissionProvider {
    pub async fn open(
        linked: LinkedAccount,
        store: &Arc<store::SqlStore>,
        token: Option<ApiToken>,
        warnings: CredentialWarningSink,
    ) -> Result<Arc<dyn SubmissionProvider>> {
        let connection = Arc::new(linked.connect(store, token, SpendCaller::Cli)?);
        connection.refresh_sign_in().await?;
        let repository = linked.cached_repository(store).await?;
        let key = ProviderRepositoryKey {
            provider: linked.profile.account.kind,
            remote_repository_id: repository.remote_repository_id,
        };
        let account =
            ProviderAccountView::new(linked.profile.account, linked.account.id.as_str().to_owned());
        Ok(Arc::new(Self { account, connection, repository: key, warnings }))
    }
}

impl SubmissionProvider for LinkedSubmissionProvider {
    fn accounts(&self) -> ProviderFuture<'_, ProviderAccountListing> {
        Box::pin(async {
            Ok(ProviderAccountListing {
                accounts: vec![self.account.clone()],
                unavailable: Vec::new(),
            })
        })
    }

    fn connection<'a>(&'a self, id: &'a str) -> ProviderFuture<'a, Arc<dyn SubmissionConnection>> {
        Box::pin(async move {
            if id != self.account.connection_id {
                return Err(Error::Validation { reason: CONNECTION_MISMATCH.to_owned() });
            }
            let connection: Arc<dyn SubmissionConnection> = self.connection.clone();
            Ok(connection)
        })
    }

    fn report_credential_warning(&self, warning: String) {
        (self.warnings)(warning);
    }

    fn creation_target(&self) -> Option<(String, ProviderRepositoryKey)> {
        Some((self.account.provider_account_id.clone(), self.repository.clone()))
    }
}

pub struct SingleSourceCredentials(pub Arc<dyn git_engine::CredentialSource>);

impl git_engine::RepositoryCredentials for SingleSourceCredentials {
    fn for_repository(
        &self,
        _repository: &Path,
        _: Arc<AtomicBool>,
    ) -> Arc<dyn git_engine::CredentialSource> {
        Arc::clone(&self.0)
    }
}

pub fn git_config_source(repository: &Path) -> Arc<dyn git_engine::CredentialSource> {
    Arc::new(GitConfigCredentialSource::with_interaction(repository.to_path_buf(), false))
}

struct HelperAfterFailure {
    helper: Arc<dyn git_engine::CredentialSource>,
    cause: Error,
}

impl git_engine::CredentialSource for HelperAfterFailure {
    fn credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<git_engine::GitCredential> {
        self.helper.credential(request).map_err(|_| self.cause.clone())
    }

    fn stored_credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<git_engine::GitCredential> {
        self.helper.stored_credential(request).map_err(|_| self.cause.clone())
    }

    fn interactive_credentials(&self) -> bool {
        self.helper.interactive_credentials()
    }

    fn ssh_transport(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<git_engine::SshTransport> {
        self.helper.ssh_transport(request)
    }

    fn authenticated(&self) {
        self.helper.authenticated();
    }

    fn rejected(&self) {
        self.helper.rejected();
    }

    fn take_warning(&self) -> Option<String> {
        self.helper.take_warning()
    }
}

pub type StoreOpener = Box<dyn Fn() -> Result<Arc<store::SqlStore>> + Send + Sync>;

struct ProviderFirstSource {
    open_store: StoreOpener,
    helper: Arc<dyn git_engine::CredentialSource>,
    bound_account: Option<AccountScope>,
    linked_directory: Option<PathBuf>,
    selected: std::sync::Mutex<Option<(String, Arc<dyn git_engine::CredentialSource>)>>,
}

impl ProviderFirstSource {
    fn resolve(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<Arc<dyn git_engine::CredentialSource>> {
        let mut selected = self
            .selected
            .lock()
            .map_err(|_| Error::Validation { reason: CREDENTIAL_STATE_UNAVAILABLE.to_owned() })?;
        if let Some((cached, source)) = selected.as_ref()
            && cached == request.url()
        {
            return Ok(Arc::clone(source));
        }
        let source = match self.account_source(request) {
            Ok(source) => source,
            Err(cause) => Arc::new(HelperAfterFailure { helper: Arc::clone(&self.helper), cause }),
        };
        *selected = Some((request.url().to_owned(), Arc::clone(&source)));
        Ok(source)
    }

    fn account_source(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<Arc<dyn git_engine::CredentialSource>> {
        let store = (self.open_store)()?;
        let accounts = self.accounts(&store, request)?;
        if accounts.is_empty() {
            return Ok(Arc::clone(&self.helper));
        }
        let accounts = accounts
            .into_iter()
            .map(|profile| {
                let store = Arc::clone(&store);
                let signed_in = profile.clone();
                StoredAccount {
                    profile,
                    token: Box::new(move || account_token(&store, &signed_in)),
                }
            })
            .collect();
        Ok(Arc::new(StoredProviderCredentialSource::new(
            request.remote().clone(),
            accounts,
            Arc::clone(&self.helper),
        )))
    }

    fn accounts(
        &self,
        store: &store::SqlStore,
        request: &git_engine::CredentialRequest,
    ) -> Result<Vec<ProviderProfile>> {
        let linked = match &self.linked_directory {
            Some(directory) => wait_for(persisted_link_profile(store, directory))?
                .filter(|profile| account_answers(profile, request)),
            None => None,
        };
        let linked_scope =
            linked.as_ref().map(crate::provider_commands::profile_scope).transpose()?;
        let mut accounts = Vec::new();
        for profile in store::list_provider_profiles(store)?.profiles {
            if !account_answers(&profile, request) {
                continue;
            }
            let scope = crate::provider_commands::profile_scope(&profile)?;
            if self.bound_account.as_ref().is_none_or(|bound| *bound == scope)
                && linked_scope.as_ref() != Some(&scope)
            {
                accounts.push(profile);
            }
        }
        let owner = repository_owner(request.url());
        accounts.sort_by_key(|profile| {
            !owner.is_some_and(|owner| owner.eq_ignore_ascii_case(&profile.account.login))
        });
        Ok(linked.into_iter().chain(accounts).collect())
    }
}

fn repository_owner(url: &str) -> Option<&str> {
    let (_, remainder) = url.split_once(SCHEME_SEPARATOR)?;
    remainder.split(PATH_SEPARATOR).nth(1)
}

fn wait_for<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return block_on(future);
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Error::Ipc { detail: error.to_string() })?
        .block_on(future)
}

fn account_token(store: &Arc<store::SqlStore>, profile: &ProviderProfile) -> Result<ApiToken> {
    match profile.token_kind {
        ProviderTokenKind::OAuth => wait_for(async {
            HeadlessConnection::connect(store, profile, None, SpendCaller::Cli)?.oauth_token().await
        }),
        ProviderTokenKind::PersonalAccess => {
            OsApiCredentialStore.load(&crate::provider_commands::profile_scope(profile)?)
        }
    }
}

impl git_engine::CredentialSource for ProviderFirstSource {
    fn unattended(&self) -> bool {
        self.helper.unattended()
    }

    fn automatic_fetch_choice(&self, remote_name: &str) -> Option<AutomaticFetchChoice> {
        self.helper.automatic_fetch_choice(remote_name)
    }

    fn interactive_credentials(&self) -> bool {
        self.helper.interactive_credentials()
    }

    fn credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<git_engine::GitCredential> {
        if request.remote().scheme() != git_engine::RemoteScheme::Https {
            return self.helper.credential(request);
        }
        self.resolve(request)?.credential(request)
    }

    fn stored_credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<git_engine::GitCredential> {
        if request.remote().scheme() != git_engine::RemoteScheme::Https {
            return self.helper.stored_credential(request);
        }
        self.resolve(request)?.stored_credential(request)
    }

    fn credential_after_refusal(
        &self,
        request: &git_engine::CredentialRequest,
        refusal: shared_errors::AccessRefusal,
    ) -> Result<Option<git_engine::GitCredential>> {
        self.resolve(request)?.credential_after_refusal(request, refusal)
    }

    fn ssh_transport(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<git_engine::SshTransport> {
        self.helper.ssh_transport(request)
    }

    fn authenticated(&self) {
        match self.selected.lock() {
            Ok(mut selected) => *selected = None,
            Err(poisoned) => *poisoned.into_inner() = None,
        }
        self.helper.authenticated();
    }

    fn rejected(&self) {
        self.helper.rejected();
    }

    fn take_warning(&self) -> Option<String> {
        self.helper.take_warning()
    }
}

pub fn provider_first_credentials(
    store: &Arc<store::SqlStore>,
    repository: &Path,
    profile: &ProviderProfile,
) -> Result<Arc<dyn git_engine::RepositoryCredentials>> {
    let scope = crate::provider_commands::profile_scope(profile)?;
    Ok(provider_first_credentials_for_account(store, repository, Some(scope)))
}

pub fn recovery_credentials(
    lookup: LinkedAccountLookup,
    store: &Arc<store::SqlStore>,
    repository: &Path,
) -> Result<Arc<dyn git_engine::RepositoryCredentials>> {
    match lookup {
        LinkedAccountLookup::Linked(linked) => {
            provider_first_credentials(store, repository, &linked.profile)
        }
        LinkedAccountLookup::NoProviderAccount | LinkedAccountLookup::NoRepositoryBinding => {
            Ok(Arc::new(SingleSourceCredentials(git_config_source(repository))))
        }
    }
}

struct CloneCredentials {
    open_store: Arc<StoreOpener>,
    account: Option<AccountScope>,
}

impl git_engine::RepositoryCredentials for CloneCredentials {
    fn for_repository(
        &self,
        repository: &Path,
        cancelled: Arc<AtomicBool>,
    ) -> Arc<dyn git_engine::CredentialSource> {
        let open_store = Arc::clone(&self.open_store);
        provider_first_over(
            Box::new(move || (*open_store)()),
            GitConfigCredentials.for_repository(repository, cancelled),
            self.account.clone(),
        )
    }
}

pub fn clone_credentials(open_store: StoreOpener) -> Arc<dyn git_engine::RepositoryCredentials> {
    Arc::new(CloneCredentials { open_store: Arc::new(open_store), account: None })
}

pub fn account_clone_credentials(
    store: &Arc<store::SqlStore>,
    connection_id: &str,
) -> Result<Arc<dyn git_engine::RepositoryCredentials>> {
    let profile = store::get_provider_profile(store, connection_id)?
        .ok_or(Error::ProviderAccountNotConnected)?;
    let account = Some(crate::provider_commands::profile_scope(&profile)?);
    let store = Arc::clone(store);
    let open_store: StoreOpener = Box::new(move || Ok(Arc::clone(&store)));
    Ok(Arc::new(CloneCredentials { open_store: Arc::new(open_store), account }))
}

pub fn peer_store_opener(data_dir: DataDirectory) -> StoreOpener {
    Box::new(move || Ok(Arc::new(store::open_peer_sql_store(data_dir.path()?)?)))
}

pub fn session_credentials(
    session: &DashboardSession,
    path: &Path,
    unattended: bool,
) -> Result<Arc<dyn git_engine::CredentialSource>> {
    if crate::remote_routing::is_remote(&crate::stack_commands::path_to_utf8_owned(path)?)? {
        return Ok(git_config_source(path));
    }
    let store = session.store();
    let common = session.granted_common(path)?;
    let helper: Arc<dyn git_engine::CredentialSource> = if unattended {
        let choices = store::automatic_fetch_choices(&store, &common)?;
        Arc::new(GitConfigCredentialSource::unattended(path.to_path_buf(), choices))
    } else {
        git_config_source(path)
    };
    Ok(linked_repository_source(Box::new(move || Ok(Arc::clone(&store))), common, helper))
}

pub(crate) fn provider_first_credentials_for_account(
    store: &Arc<store::SqlStore>,
    repository: &Path,
    bound_account: Option<AccountScope>,
) -> Arc<dyn git_engine::RepositoryCredentials> {
    let store = Arc::clone(store);
    Arc::new(SingleSourceCredentials(provider_first_over(
        Box::new(move || Ok(Arc::clone(&store))),
        git_config_source(repository),
        bound_account,
    )))
}

pub fn linked_repository_source(
    open_store: StoreOpener,
    common_directory: PathBuf,
    helper: Arc<dyn git_engine::CredentialSource>,
) -> Arc<dyn git_engine::CredentialSource> {
    Arc::new(ProviderFirstSource {
        open_store,
        helper,
        bound_account: None,
        linked_directory: Some(common_directory),
        selected: std::sync::Mutex::new(None),
    })
}

fn provider_first_over(
    open_store: StoreOpener,
    helper: Arc<dyn git_engine::CredentialSource>,
    bound_account: Option<AccountScope>,
) -> Arc<dyn git_engine::CredentialSource> {
    Arc::new(ProviderFirstSource {
        open_store,
        helper,
        bound_account,
        linked_directory: None,
        selected: std::sync::Mutex::new(None),
    })
}

pub struct UncertainSubmission {
    pub operation_id: String,
    pub ordinal: u32,
    pub action: StackStepAction,
}

impl UncertainSubmission {
    pub fn needs_provider(&self) -> Result<bool> {
        match &self.action {
            StackStepAction::LeasePush { .. } => Ok(false),
            StackStepAction::CreateChangeRequest { .. }
            | StackStepAction::SubmissionRetargetBase { .. } => Ok(true),
            _ => Err(Error::Validation { reason: UNCERTAIN_SUBMISSION_MISSING.to_owned() }),
        }
    }
}

pub async fn find_uncertain_submission(
    store: &store::SqlStore,
    canonical: PathBuf,
    stack_id: &str,
) -> Result<UncertainSubmission> {
    let candidates =
        list_recoverable_stack_operation_candidates_impl(&STACK_SERVICES, store, canonical).await?;
    let mut matching = candidates.into_iter().filter(|candidate| {
        candidate.operation.stack_id.as_str() == stack_id
            && candidate.operation.kind == StackOperationKind::Submit
            && candidate.operation.steps.iter().any(|step| step.state == StackStepState::Uncertain)
    });
    let candidate = matching
        .next()
        .ok_or_else(|| Error::Validation { reason: UNCERTAIN_SUBMISSION_MISSING.to_owned() })?;
    if matching.next().is_some() {
        return Err(Error::Validation { reason: UNCERTAIN_SUBMISSION_AMBIGUOUS.to_owned() });
    }
    let step = candidate
        .operation
        .steps
        .iter()
        .find(|step| step.state == StackStepState::Uncertain)
        .ok_or_else(|| Error::Validation { reason: UNCERTAIN_SUBMISSION_MISSING.to_owned() })?;
    Ok(UncertainSubmission {
        operation_id: candidate.operation.id.as_str().to_owned(),
        ordinal: step.ordinal,
        action: step.action.clone(),
    })
}

pub fn recover_submission_step(
    store: &store::SqlStore,
    canonical: &Path,
    operation_id: &str,
    source: &dyn git_engine::CredentialSource,
    provider: Option<&dyn SubmissionProvider>,
) -> Result<StackOperation> {
    match provider {
        Some(provider) => stack_submission_recovery::recover_uncertain_submission_with_provider(
            store,
            canonical,
            operation_id,
            source,
            provider,
        ),
        None => stack_submission_recovery::recover_uncertain_submission(
            store,
            canonical,
            operation_id,
            source,
        ),
    }
}
