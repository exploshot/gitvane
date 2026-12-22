use std::path::{Path, PathBuf};
use std::sync::Arc;

use providers::contract::auth::ApiToken;
use providers::contract::identity::AccountScope;
use providers::token_credentials::StoredProviderCredentialSource;
use providers::transport::SpendCaller;
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderAccountListing, ProviderAccountView, ProviderProfile};
use shared_types::{
    ProviderRepositoryKey, StackOperation, StackOperationKind, StackStepAction, StackStepState,
};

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
    fn for_repository(&self, _repository: &Path) -> Arc<dyn git_engine::CredentialSource> {
        Arc::clone(&self.0)
    }
}

pub fn git_config_source(repository: &Path) -> Arc<dyn git_engine::CredentialSource> {
    Arc::new(providers::git_config_credentials::GitConfigCredentialSource::with_interaction(
        repository.to_path_buf(),
        false,
    ))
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
    // see NGG-4270
    bound_account: Option<AccountScope>,
    linked_directory: Option<PathBuf>,
    selected: std::sync::Mutex<
        Option<(git_engine::RemoteIdentity, Arc<dyn git_engine::CredentialSource>)>,
    >,
}

impl ProviderFirstSource {
    fn resolve(
        &self,
        remote: &git_engine::RemoteIdentity,
    ) -> Result<Arc<dyn git_engine::CredentialSource>> {
        let mut selected = self
            .selected
            .lock()
            .map_err(|_| Error::Validation { reason: CREDENTIAL_STATE_UNAVAILABLE.to_owned() })?;
        if let Some((cached, source)) = selected.as_ref()
            && cached == remote
        {
            return Ok(Arc::clone(source));
        }
        let source = match self.account_source(remote) {
            Ok(source) => source,
            Err(cause) => Arc::new(HelperAfterFailure { helper: Arc::clone(&self.helper), cause }),
        };
        *selected = Some((remote.clone(), Arc::clone(&source)));
        Ok(source)
    }

    fn account_source(
        &self,
        remote: &git_engine::RemoteIdentity,
    ) -> Result<Arc<dyn git_engine::CredentialSource>> {
        let store = (self.open_store)()?;
        if let Some(directory) = &self.linked_directory
            && let Some(profile) = block_on(persisted_link_profile(&store, directory))?
            && git_engine::RemoteIdentity::parse(&profile.account.web_origin)
                .is_ok_and(|origin| origin == *remote)
        {
            let helper = Arc::clone(&self.helper);
            return block_on(refreshed_account_source(&store, &profile, helper));
        }
        for profile in store::list_provider_profiles(&store)?.profiles {
            if !git_engine::RemoteIdentity::parse(&profile.account.web_origin)
                .is_ok_and(|origin| origin == *remote)
            {
                continue;
            }
            let scope = crate::provider_commands::profile_scope(&profile)?;
            if self.bound_account.as_ref().is_some_and(|bound| *bound != scope) {
                continue;
            }
            return Ok(Arc::new(StoredProviderCredentialSource::new(
                remote.clone(),
                scope,
                profile,
                Arc::clone(&self.helper),
            )));
        }
        Ok(Arc::clone(&self.helper))
    }
}

impl git_engine::CredentialSource for ProviderFirstSource {
    fn credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<git_engine::GitCredential> {
        self.resolve(request.remote())?.credential(request)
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

pub async fn recovery_credentials(
    lookup: LinkedAccountLookup,
    store: &Arc<store::SqlStore>,
    repository: &Path,
) -> Result<Arc<dyn git_engine::RepositoryCredentials>> {
    match lookup {
        LinkedAccountLookup::Linked(linked) => {
            let helper = git_config_source(repository);
            let source = refreshed_account_source(store, &linked.profile, helper).await?;
            Ok(Arc::new(SingleSourceCredentials(source)))
        }
        LinkedAccountLookup::NoProviderAccount | LinkedAccountLookup::NoRepositoryBinding => {
            Ok(Arc::new(SingleSourceCredentials(git_config_source(repository))))
        }
    }
}

async fn refreshed_account_source(
    store: &Arc<store::SqlStore>,
    profile: &ProviderProfile,
    helper: Arc<dyn git_engine::CredentialSource>,
) -> Result<Arc<dyn git_engine::CredentialSource>> {
    let refreshed: Result<()> = async {
        HeadlessConnection::connect(store, profile, None, SpendCaller::Cli)?
            .refresh_sign_in()
            .await?;
        Ok(())
    }
    .await;
    if let Err(cause) = refreshed {
        return Ok(Arc::new(HelperAfterFailure { helper, cause }));
    }
    let scope = crate::provider_commands::profile_scope(profile)?;
    let store = Arc::clone(store);
    Ok(provider_first_over(Box::new(move || Ok(Arc::clone(&store))), helper, Some(scope)))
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

pub fn provider_first_source(
    open_store: StoreOpener,
    helper: Arc<dyn git_engine::CredentialSource>,
) -> Arc<dyn git_engine::CredentialSource> {
    provider_first_over(open_store, helper, None)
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
