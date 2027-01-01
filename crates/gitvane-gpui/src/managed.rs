use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::NaiveDate;
use gitvane_core::ai_help::{
    self, AiHelpAskResponse, AiHelpOverview, AiHelpPreparedRequest, AiHelpTestReport,
    LocalAiHelpSearch, MaterialCandidate, RepositoryClone,
};
use gitvane_core::antigravity;
use gitvane_core::app_update::RELEASE_TAG;
use gitvane_core::code_meaning;
use gitvane_core::commit_suggestion::{self, CommitSuggestionMaterial};
use gitvane_core::companion::{PairingStage, allow_companion};
use gitvane_core::explain::{self, ExplainMaterial, PreparedExplainRequest};
use gitvane_core::fit_suggestions::{
    CheckedSuggestions, PreparedFitRequest, prepare_fit_suggestions, save_fit_suggestions,
    saved_fit_suggestions, send_fit_suggestions,
};
use gitvane_core::gitvane_account::GitVaneAccountRelay;
use gitvane_core::issue_trackers::{
    TrackerPersistence, TrackerService, bindings_from_sources, connect_impl, connect_jira_impl,
    disconnect_impl, jira_email_impl, list_connections_impl, put_binding_admitted,
    put_binding_impl, remove_binding_admitted, remove_binding_impl,
    remove_leftover_credentials_impl, source_prefixes, suggested_first, update_connection_impl,
};
use gitvane_core::model_providers::{
    self, LoginTarget, ModelProviderLoginPhase, ModelProviderLoginStatus, NewKeyAccount,
    SignInPlace,
};
use gitvane_core::oauth::{SystemBrowser, sign_in_registry};
use gitvane_core::provider_accounts::{self, SavedAccounts};
use gitvane_core::provider_service::ProviderService;
use gitvane_core::snapshot_quota;
use gitvane_core::split_suggestion::{self, PreparedSplitSuggestion, SplitSuggestion};
use gitvane_core::team_document_endpoint::local_key_vault;
use gitvane_core::vm_sign_in;
use providers::oauth::attempt::{ConnectFuture, SignInCompletion, SignInRegistry, SignInSink};
use shared_errors::{Error, Result};
use shared_types::account_registry::{AccountId, AccountToolKind, KeyAccountUse};
use shared_types::commit_suggestion::SuggestedCommitMessage;
use shared_types::companion::CompanionActionRecord;
use shared_types::endpoint::RepositoryEndpoint;
use shared_types::explain::StoredExplainAnswer;
use shared_types::gitvane_account::GitVaneAccountStatus;
use shared_types::provider::{
    ProviderAccount, ProviderConnectRequest, ProviderKind, ProviderScopeProfile,
    ProviderSignInStatus, ProviderTokenKind,
};
use shared_types::settings_schema::SettingScope;
use shared_types::user_guest_layer::UserLayerBuildRequest;
use shared_types::{
    AgentSettingsStatus, RepositoryCommandOptions, RepositoryTrackerBinding, TrackerConnection,
    TrackerProject, TrackerSource, derive_tracker_connection,
};
use shared_types::{CodeMeaningChoice, FitTarget, StoredFitSuggestions};
use store::{AccountRegistryMutation, ExplainAnswerKey, SqlStore, StoreHandle};
use tokio::runtime::Handle;
use tokio::sync::broadcast;
use tokio::sync::watch;
use workspace_runtime::agent_run_launch::cli_search_paths_without_shell;
use workspace_runtime::agent_runs::show_repository_choice;
use workspace_runtime::explain_answers::ExplainAnswers;
use workspace_runtime::gitvane_account::{GitVaneAccountService, WatchHints};
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotUsage;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::space_presence::SpacePresence;
use workspace_runtime::transport::TransportResult;
use workspace_runtime::{guest_layers, user_layers};

use crate::agent_run_backend::AgentRunBackend;
use crate::copy;
use crate::flow_backend::FlowBackend;
use crate::instrumentation::StartupClock;
use crate::model::{
    AccountRequest, CommandKind, CommandReport, CommandsModel, DetectedTrackerBindings,
    EngineOutcome, ManagedCommand, ManagedPage, ManagedRow, ModelLogin, TrackerRequest, about_rows,
    companion_rows, consent_rows, failure_line, fetch_outcome_rows, git_account_rows,
    guest_layer_rows, layer_rows, model_provider_rows, note_token_expiry, push_outcome_rows,
    repository_engine_rows, token_expiry_warning, tracker_rows,
};
use crate::remote::RemoteRuntime;
use crate::runtime::companion::CompanionRuntime;
use crate::runtime::{RepositoryRuntime, RuntimeFuture, run_on};
use crate::space_backend::SpaceBackend;
use crate::theme::PROVIDER_REFERENCE_TIMEOUT;

pub(crate) const BUILD_ACCOUNT_RELAY_URL: Option<&str> =
    option_env!("GITVANE_ACCOUNT_RELAY_URL_BUILD");
const BUILD_COMMIT: Option<&str> = option_env!("GITVANE_BUILD_COMMIT");

#[derive(Debug, Clone)]
pub struct AgentStatuses {
    pub everywhere: AgentSettingsStatus,
    pub repository: Option<(PathBuf, AgentSettingsStatus)>,
}

fn core_agent_status(
    store: Arc<SqlStore>,
    data_dir: PathBuf,
    common: Option<PathBuf>,
) -> RuntimeFuture<AgentStatuses> {
    Box::pin(async move {
        let repository = match common {
            Some(common) => {
                let choice = show_repository_choice(&store, &common)?;
                let status = model_providers::agent_settings_status(&data_dir, choice).await?;
                Some((common, status))
            }
            None => None,
        };
        let everywhere = model_providers::agent_settings_status(&data_dir, None).await?;
        Ok(AgentStatuses { everywhere, repository })
    })
}

fn core_snapshot_usage(
    store: Arc<SqlStore>,
    data_dir: PathBuf,
) -> RuntimeFuture<PullRequestSnapshotUsage> {
    Box::pin(async move { snapshot_quota::total_snapshot_usage(&store, &data_dir).await })
}

struct AccountSink {
    provider: Arc<ProviderService>,
}

impl SignInSink for AccountSink {
    fn connect(&self, completion: SignInCompletion) -> ConnectFuture<'_> {
        Box::pin(self.provider.connect_oauth(completion))
    }
}

pub struct TokenExpiryWarning {
    pub login: String,
    pub summary: &'static str,
    pub step: String,
}

type TokenExpiries = HashMap<String, (Option<NaiveDate>, Option<NaiveDate>)>;

const REFUSED_TOKEN_STATUS: u16 = 401;

fn expiring_accounts(listing: &SavedAccounts) -> impl Iterator<Item = &ProviderAccount> {
    listing
        .accounts
        .iter()
        .filter(|saved| {
            saved.account.kind == ProviderKind::GitLab
                && saved.token_kind == ProviderTokenKind::PersonalAccess
        })
        .map(|saved| &saved.account)
}

async fn read_token_expiry(
    store: &Arc<SqlStore>,
    connection_id: &str,
) -> Result<Option<NaiveDate>> {
    let read = async {
        let session = provider_accounts::Session::open(Arc::clone(store), connection_id, None);
        session.await?.token_expiry().await
    };
    tokio::time::timeout(PROVIDER_REFERENCE_TIMEOUT, read)
        .await
        .map_err(|_| Error::Ipc { detail: copy::TOKEN_EXPIRY_UNREAD.to_owned() })?
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Error::Ipc { detail: format!("{}: {error}", copy::MANAGED_TASK_FAILED) })?
}

fn account(id: String) -> Result<AccountId> {
    AccountId::try_from(id).map_err(|reason| Error::AccountRegistry { reason })
}

async fn change_model_accounts(
    store: Arc<SqlStore>,
    root: &Path,
    revision: String,
    mutation: AccountRegistryMutation,
) -> Result<Option<EngineOutcome>> {
    model_providers::mutate_with_probe(store, root, revision, mutation).await.map(|_| None)
}

fn engine_runtime(engine: Option<RepositoryRuntime>) -> Result<RepositoryRuntime> {
    engine.ok_or(Error::RepositoryNotInSession { path: None })
}

fn companion_runtime(companion: Option<CompanionRuntime>) -> Result<CompanionRuntime> {
    companion.ok_or_else(|| Error::Validation { reason: copy::COMPANION_UNAVAILABLE.to_owned() })
}

fn engine_remote(runtime: &RepositoryRuntime) -> Result<Arc<RemoteRuntime>> {
    runtime.remote().cloned().ok_or(Error::RemoteSessionUnavailable)
}

fn transport_rows(result: &TransportResult) -> Result<Vec<ManagedRow>> {
    match result {
        TransportResult::Fetch(outcome) => Ok(fetch_outcome_rows(outcome)),
        TransportResult::Push(outcome) | TransportResult::PushRefspec(outcome) => {
            Ok(push_outcome_rows(outcome))
        }
        TransportResult::Pull(_)
        | TransportResult::UpdateSubmodule(_)
        | TransportResult::AddSubmodule(_)
        | TransportResult::FetchMissing(_)
        | TransportResult::PushSubtree(_)
        | TransportResult::AddSubtree(_)
        | TransportResult::PullSubtree(_)
        | TransportResult::DeleteRemoteBranch(_)
        | TransportResult::RemoteTip(_)
        | TransportResult::RemoteRefs(_)
        | TransportResult::TeamDocumentSync(_) => {
            Err(Error::Validation { reason: copy::COMMAND_OUTCOME_INVALID.to_owned() })
        }
    }
}

async fn transport(
    engine: Option<RepositoryRuntime>,
    repository: Option<PathBuf>,
    kind: CommandKind,
    choose_remote: impl FnOnce(&mut RepositoryCommandOptions),
) -> Result<EngineOutcome> {
    let runtime = engine_runtime(engine)?;
    let path = repository.ok_or(Error::RepositoryNotInSession { path: None })?;
    let data = runtime.load(path.clone(), StartupClock::start()).await?;
    let mut options = runtime.command_options(path.clone()).await?;
    choose_remote(&mut options);
    let mut commands = CommandsModel::default();
    let chosen = options.push_remote.clone().filter(|_| kind == CommandKind::Push);
    commands.set_options(options);
    let planned = match (chosen, data.current_branch()) {
        (Some(remote), Some(branch)) => commands.push_to(&remote, &data.remotes, branch),
        _ => commands.run(kind, &data.remotes, data.current_branch()),
    };
    let plan =
        planned.map_err(|refusal| Error::Validation { reason: refusal.line().to_owned() })?;
    let settlement = runtime.transport(path, plan.operation.clone(), None).await?;
    let result = settlement.result?;
    let rows = transport_rows(&result)?;
    let report: CommandReport = plan.report(result)?;
    Ok(EngineOutcome { report, warning: settlement.warning, rows })
}

#[derive(Default)]
pub struct SetupFollowUps {
    pub reports: Vec<(&'static str, Error)>,
    pub partial: Option<TrackerConnection>,
    pub connected: Option<TrackerConnection>,
}

fn settled(persistence: TrackerPersistence) -> SetupFollowUps {
    match persistence {
        TrackerPersistence::Connected(connection) => {
            SetupFollowUps { connected: Some(connection), ..SetupFollowUps::default() }
        }
        TrackerPersistence::Partial {
            connection,
            previously_configured,
            metadata_error,
            cleanup_error,
        } => SetupFollowUps {
            reports: std::iter::once((copy::TRACKER_PARTIAL_METADATA.as_str(), *metadata_error))
                .chain(cleanup_error.map(|error| (copy::TRACKER_PARTIAL_CLEANUP.as_str(), *error)))
                .collect(),
            partial: (!previously_configured).then_some(connection),
            connected: None,
        },
    }
}

#[derive(Clone)]
pub struct ManagedBackend {
    handle: Handle,
    store: Arc<SqlStore>,
    provider: Arc<ProviderService>,
    trackers: Arc<TrackerService>,
    data_dir: PathBuf,
    engine: Option<RepositoryRuntime>,
    companion: Option<CompanionRuntime>,
    cache: Option<Arc<StoreHandle>>,
    sign_in: Option<Arc<SignInRegistry>>,
    gitvane_account: Option<std::result::Result<SpaceBackend, String>>,
    logins: Arc<LoginBook>,
    token_expiries: Arc<tokio::sync::Mutex<TokenExpiries>>,
}

#[derive(Default)]
pub struct LoginBook(Mutex<Vec<ModelLogin>>);

impl LoginBook {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Vec<ModelLogin>>> {
        self.0.lock().map_err(|_| Error::ModelProviderLoginFailed)
    }

    pub fn snapshot(&self) -> Result<Vec<ModelLogin>> {
        Ok(self.lock()?.clone())
    }

    pub fn forget(&self, account: &str) -> Result<()> {
        self.lock()?.retain(|login| login.account_id != account);
        Ok(())
    }

    pub fn settle(
        &self,
        started: Option<(AccountToolKind, bool, SignInPlace)>,
        status: &ModelProviderLoginStatus,
    ) -> Result<()> {
        let Some(id) = status.account_id.as_ref() else {
            return Ok(());
        };
        let mut logins = self.lock()?;
        let position = logins.iter().position(|login| &login.account_id == id);
        match (position, started, status.phase) {
            (Some(position), _, ModelProviderLoginPhase::Running) => {
                logins[position].terminal_fallback = status.terminal_fallback;
                logins[position].sign_in_url.clone_from(&status.sign_in_url);
                logins[position].sign_in_step = status.sign_in_step;
                logins[position].page_url.clone_from(&status.page_url);
            }
            (None, Some((tool, new_account, place)), ModelProviderLoginPhase::Running) => logins
                .push(ModelLogin {
                    account_id: id.clone(),
                    tool,
                    new_account,
                    place,
                    terminal_fallback: status.terminal_fallback,
                    sign_in_url: status.sign_in_url.clone(),
                    sign_in_step: status.sign_in_step,
                    page_url: status.page_url.clone(),
                }),
            (Some(position), _, _) => {
                logins.remove(position);
            }
            (None, _, _) => {}
        }
        Ok(())
    }
}

impl ManagedBackend {
    pub fn new(
        handle: Handle,
        store: Arc<SqlStore>,
        provider: Arc<ProviderService>,
        data_dir: PathBuf,
    ) -> Self {
        Self {
            handle,
            trackers: Arc::new(TrackerService::new(Arc::clone(&store))),
            store,
            provider,
            data_dir,
            engine: None,
            companion: None,
            cache: None,
            sign_in: None,
            gitvane_account: None,
            logins: Arc::default(),
            token_expiries: Arc::default(),
        }
    }

    pub fn flow_backend(&self) -> FlowBackend {
        FlowBackend::new(self.handle.clone(), Arc::clone(&self.store), self.engine.clone())
    }

    pub fn agent_run_backend(&self) -> AgentRunBackend {
        AgentRunBackend::new(self.handle.clone(), Arc::clone(&self.store), self.engine.clone())
    }

    pub fn engine(&self) -> Option<&RepositoryRuntime> {
        self.engine.as_ref()
    }

    pub fn with_engine(mut self, engine: RepositoryRuntime) -> Self {
        self.engine = Some(engine);
        self
    }

    pub fn with_companion(mut self, companion: CompanionRuntime) -> Self {
        self.companion = Some(companion);
        self
    }

    pub fn companion_actions(&self) -> Option<broadcast::Receiver<CompanionActionRecord>> {
        self.companion.as_ref().map(CompanionRuntime::acted)
    }

    pub fn companion_pairing_remaining(&self) -> Option<Duration> {
        self.companion.as_ref().and_then(CompanionRuntime::pairing_remaining)
    }

    pub fn resume_companion(&self) -> RuntimeFuture<()> {
        let companion = companion_runtime(self.companion.clone());
        let account = self.space_backend().map(|spaces| spaces.relay);
        run_on(&self.handle, async move {
            let companion = companion?;
            match account {
                Ok(account) => companion.keep_phones_registered(account),
                Err(error) => tracing::warn!(%error, "phones reach this computer without a relay"),
            }
            companion.resume().await
        })
    }

    pub fn next_companion_pairing(
        &self,
        seen: Option<PairingStage>,
    ) -> RuntimeFuture<Option<PairingStage>> {
        let companion = companion_runtime(self.companion.clone());
        run_on(&self.handle, async move { Ok(companion?.next_pairing(seen).await) })
    }

    pub fn with_cache(mut self, cache: Arc<StoreHandle>) -> Self {
        self.cache = Some(cache);
        self
    }

    pub fn agent_status(&self, common: Option<PathBuf>) -> RuntimeFuture<AgentStatuses> {
        run_on(
            &self.handle,
            core_agent_status(Arc::clone(&self.store), self.data_dir.clone(), common),
        )
    }

    pub fn snapshot_usage(&self) -> RuntimeFuture<PullRequestSnapshotUsage> {
        run_on(&self.handle, core_snapshot_usage(Arc::clone(&self.store), self.data_dir.clone()))
    }

    pub fn profile_changes(&self) -> store::ProfileChangeFeed {
        self.store.profile_change_feed()
    }

    pub fn profile_changed_within(
        &self,
        mut changes: store::ProfileChangeFeed,
        limit: std::time::Duration,
    ) -> RuntimeFuture<(store::ProfileChangeFeed, bool)> {
        run_on(&self.handle, async move {
            let changed = changes.changed_within(limit).await?;
            Ok((changes, changed))
        })
    }

    pub fn ai_help_off(&self) -> RuntimeFuture<bool> {
        run_on(&self.handle, ai_help::ai_help_off(Arc::clone(&self.store)))
    }

    pub fn ai_help_overview(&self) -> RuntimeFuture<AiHelpOverview> {
        run_on(&self.handle, ai_help::ai_help_overview(Arc::clone(&self.store)))
    }

    pub fn code_meaning_models(&self) -> RuntimeFuture<Vec<String>> {
        run_on(&self.handle, code_meaning::code_meaning_models(Arc::clone(&self.store)))
    }

    pub fn code_meaning_consent_question(
        &self,
        repository: PathBuf,
    ) -> RuntimeFuture<Option<ai_help::AiHelpConsentQuestion>> {
        run_on(
            &self.handle,
            code_meaning::code_meaning_consent_question(Arc::clone(&self.store), repository),
        )
    }

    pub fn switch_code_meaning(
        &self,
        model: Option<String>,
    ) -> RuntimeFuture<Option<CodeMeaningChoice>> {
        run_on(&self.handle, code_meaning::switch_code_meaning(Arc::clone(&self.store), model))
    }

    pub fn ai_help_find_local(
        &self,
        address: Option<String>,
        cancel: watch::Receiver<bool>,
    ) -> RuntimeFuture<LocalAiHelpSearch> {
        run_on(&self.handle, ai_help::find_local_ai_help_service(address, cancel))
    }

    pub fn ai_help_test(
        &self,
        settings: shared_types::ai_help::AiHelpSettings,
        cancel: watch::Receiver<bool>,
    ) -> RuntimeFuture<AiHelpTestReport> {
        run_on(
            &self.handle,
            ai_help::test_ai_help_connection_with_settings(
                Arc::clone(&self.store),
                settings,
                cancel,
            ),
        )
    }

    pub fn set_ai_help_consent(
        &self,
        question: ai_help::AiHelpConsentQuestion,
        granted: bool,
    ) -> RuntimeFuture<()> {
        run_on(
            &self.handle,
            ai_help::set_ai_help_consent(Arc::clone(&self.store), question, granted),
        )
    }

    pub fn repository_clone(&self, path: PathBuf) -> RuntimeFuture<RepositoryClone> {
        run_on(&self.handle, ai_help::repository_clone(RepositoryEndpoint::Local { path }))
    }

    pub fn commit_suggestion_prepare(
        &self,
        collected_from: RepositoryClone,
        suggestion: CommitSuggestionMaterial,
    ) -> RuntimeFuture<AiHelpPreparedRequest> {
        run_on(
            &self.handle,
            commit_suggestion::prepare_commit_suggestion(
                Arc::clone(&self.store),
                collected_from,
                suggestion,
            ),
        )
    }

    pub fn commit_suggestion_send(
        &self,
        prepared: AiHelpPreparedRequest,
        cancel: watch::Receiver<bool>,
    ) -> RuntimeFuture<(SuggestedCommitMessage, AiHelpAskResponse)> {
        run_on(
            &self.handle,
            commit_suggestion::send_commit_suggestion(Arc::clone(&self.store), prepared, cancel),
        )
    }

    pub fn split_suggestion_prepare(
        &self,
        collected_from: RepositoryClone,
        path: PathBuf,
        conventions: Vec<MaterialCandidate>,
    ) -> RuntimeFuture<PreparedSplitSuggestion> {
        run_on(
            &self.handle,
            split_suggestion::prepare_split_suggestion(
                Arc::clone(&self.store),
                collected_from,
                path,
                conventions,
            ),
        )
    }

    pub fn split_suggestion_send(
        &self,
        prepared: PreparedSplitSuggestion,
        cancel: watch::Receiver<bool>,
    ) -> RuntimeFuture<(SplitSuggestion, AiHelpAskResponse)> {
        run_on(
            &self.handle,
            split_suggestion::send_split_suggestion(Arc::clone(&self.store), prepared, cancel),
        )
    }

    pub fn fit_suggestions_prepare(
        &self,
        collected_from: RepositoryClone,
        repository: PathBuf,
        target: FitTarget,
    ) -> RuntimeFuture<PreparedFitRequest> {
        let store = Arc::clone(&self.store);
        let preparing = prepare_fit_suggestions(store, collected_from, repository, target);
        run_on(&self.handle, preparing)
    }

    pub fn fit_suggestions_send(
        &self,
        prepared: PreparedFitRequest,
        cancel: watch::Receiver<bool>,
    ) -> RuntimeFuture<(CheckedSuggestions, AiHelpAskResponse)> {
        run_on(&self.handle, send_fit_suggestions(Arc::clone(&self.store), prepared, cancel))
    }

    pub fn fit_suggestions_saved(
        &self,
        repository: PathBuf,
        head_oid: String,
    ) -> RuntimeFuture<Option<StoredFitSuggestions>> {
        let cache = self.explain_cache();
        run_on(&self.handle, async move {
            match cache {
                Some(cache) => saved_fit_suggestions(cache, repository, head_oid).await,
                None => Ok(None),
            }
        })
    }

    pub fn fit_suggestions_save(
        &self,
        repository: PathBuf,
        head_oid: String,
        suggestions: StoredFitSuggestions,
    ) -> RuntimeFuture<()> {
        let cache = self.explain_cache();
        run_on(&self.handle, async move {
            match cache {
                Some(cache) => save_fit_suggestions(cache, repository, head_oid, suggestions).await,
                None => Ok(()),
            }
        })
    }

    pub fn explain_prepare(
        &self,
        collected_from: RepositoryClone,
        material: ExplainMaterial,
    ) -> RuntimeFuture<PreparedExplainRequest> {
        run_on(
            &self.handle,
            explain::prepare_explain(Arc::clone(&self.store), collected_from, material),
        )
    }

    pub fn explain_send(
        &self,
        prepared: PreparedExplainRequest,
        cancel: watch::Receiver<bool>,
    ) -> RuntimeFuture<(StoredExplainAnswer, AiHelpAskResponse)> {
        run_on(&self.handle, explain::send_explain(Arc::clone(&self.store), prepared, cancel))
    }

    fn explain_cache(&self) -> Option<Arc<store::engine::Engine>> {
        self.engine.as_ref().and_then(RepositoryRuntime::cache_engine)
    }

    fn explain_answers(&self) -> ExplainAnswers {
        match self.explain_cache() {
            Some(engine) => ExplainAnswers::Open(engine),
            None => ExplainAnswers::File(self.data_dir.clone()),
        }
    }

    pub fn explain_saved(
        &self,
        key: ExplainAnswerKey,
    ) -> RuntimeFuture<Option<StoredExplainAnswer>> {
        match self.explain_cache() {
            Some(cache) => run_on(&self.handle, explain::saved_explain_answer(cache, key)),
            None => Box::pin(std::future::ready(Ok(None))),
        }
    }

    pub fn explain_used(&self, key: ExplainAnswerKey) -> RuntimeFuture<()> {
        match self.explain_cache() {
            Some(cache) => run_on(&self.handle, explain::record_explain_use(cache, key)),
            None => Box::pin(std::future::ready(Ok(()))),
        }
    }

    pub fn explain_save(
        &self,
        prepared: PreparedExplainRequest,
        answer: StoredExplainAnswer,
    ) -> RuntimeFuture<()> {
        match self.explain_cache() {
            Some(cache) => run_on(
                &self.handle,
                explain::save_explain_answer(Arc::clone(&self.store), cache, prepared, answer),
            ),
            None => Box::pin(std::future::ready(Ok(()))),
        }
    }

    pub fn with_sign_in(mut self) -> Result<Self> {
        let sink = Arc::new(AccountSink { provider: Arc::clone(&self.provider) });
        self.sign_in = Some(sign_in_registry(Arc::new(SystemBrowser), sink)?);
        Ok(self)
    }

    pub fn with_gitvane_account(mut self) -> Self {
        let account = GitVaneAccountRelay::from_environment(BUILD_ACCOUNT_RELAY_URL)
            .map(|relay| {
                SpaceBackend::new(
                    self.handle.clone(),
                    Arc::new(relay),
                    Arc::clone(&self.store),
                    Arc::new(local_key_vault()),
                    cli_search_paths_without_shell(),
                )
            })
            .map_err(|error| error.to_string());
        self.gitvane_account = Some(account);
        self
    }

    pub fn offers_gitvane_account(&self) -> bool {
        self.gitvane_account.is_some()
    }

    pub fn carry_presence(&self, room: Arc<SpacePresence>) -> Result<()> {
        self.gitvane_service()?.carry_presence(room);
        Ok(())
    }

    fn gitvane_service(&self) -> Result<Arc<GitVaneAccountService>> {
        self.space_backend().map(|spaces| spaces.account)
    }

    pub fn space_backend(&self) -> Result<SpaceBackend> {
        match &self.gitvane_account {
            Some(account) => account.clone(),
            None => Err(copy::ACCOUNT_GITVANE_UNAVAILABLE.to_owned()),
        }
        .map_err(|reason| Error::Validation { reason })
    }

    pub fn gitvane_watch(&self) -> RuntimeFuture<(RepositoryRuntime, WatchHints)> {
        let spaces = self.space_backend();
        let engine = self.engine.clone();
        run_on(&self.handle, async move {
            let runtime = engine_runtime(engine)?;
            let spaces = spaces?;
            let hints = runtime.start_watch(spaces.account, spaces.live).await?;
            Ok((runtime, hints))
        })
    }

    pub fn gitvane_stop_watch(&self) -> RuntimeFuture<()> {
        let service = self.gitvane_service();
        run_on(&self.handle, async move { service?.stop_watch().await })
    }

    pub fn gitvane_begin(&self) -> RuntimeFuture<GitVaneAccountStatus> {
        let service = self.gitvane_service();
        run_on(&self.handle, async move {
            let service = service?;
            service.begin().await?;
            service.status().await
        })
    }

    pub fn gitvane_status(&self) -> RuntimeFuture<GitVaneAccountStatus> {
        let service = self.gitvane_service();
        run_on(&self.handle, async move { service?.status().await })
    }

    pub fn gitvane_cancel(&self, attempt: String) -> RuntimeFuture<GitVaneAccountStatus> {
        let service = self.gitvane_service();
        run_on(&self.handle, async move { service?.cancel(&attempt).await })
    }

    pub fn gitvane_disconnect(&self) -> RuntimeFuture<()> {
        let service = self.gitvane_service();
        let companion = self.companion.clone();
        run_on(&self.handle, async move {
            service?.disconnect().await?;
            if let Some(companion) = companion
                && let Err(error) = companion.reconnect().await
            {
                tracing::warn!(code = error.code(), "companion listener failed");
            }
            Ok(())
        })
    }

    fn registry(&self) -> Result<Arc<SignInRegistry>> {
        self.sign_in.clone().ok_or_else(|| Error::Validation {
            reason: copy::ACCOUNT_SIGN_IN_UNAVAILABLE.to_owned(),
        })
    }

    pub fn sign_in_begin(
        &self,
        kind: ProviderKind,
        scope: ProviderScopeProfile,
    ) -> RuntimeFuture<ProviderSignInStatus> {
        let registry = self.registry();
        run_on(&self.handle, async move { registry?.begin(kind, scope).await })
    }

    pub fn sign_in_poll(&self, attempt: String) -> RuntimeFuture<ProviderSignInStatus> {
        let registry = self.registry();
        run_on(&self.handle, async move { registry?.status(&attempt).await })
    }

    pub fn sign_in_cancel(&self, attempt: String) -> RuntimeFuture<ProviderSignInStatus> {
        let registry = self.registry();
        run_on(&self.handle, async move { registry?.cancel(&attempt).await })
    }

    pub fn sign_in_open(&self, attempt: String) -> RuntimeFuture<()> {
        let registry = self.registry();
        run_on(&self.handle, async move { registry?.reopen_verification(&attempt).await })
    }

    pub fn model_login_begin(
        &self,
        target: LoginTarget,
        accepts_terms: bool,
    ) -> RuntimeFuture<ModelProviderLoginStatus> {
        let store = Arc::clone(&self.store);
        let root = model_providers::model_provider_profile_root(&self.data_dir);
        let logins = Arc::clone(&self.logins);
        run_on(&self.handle, async move {
            let helper = std::env::current_exe().map_err(|_| Error::ModelProviderLoginFailed)?;
            let started = (target.tool, target.existing.is_none(), target.place);
            if accepts_terms {
                antigravity::confirm_terms(&store)?;
            }
            let status = model_providers::begin_login(store, &root, target, &helper).await?;
            logins.settle(Some(started), &status)?;
            Ok(status)
        })
    }

    pub fn model_login_poll(&self, account: String) -> RuntimeFuture<ModelProviderLoginStatus> {
        let logins = Arc::clone(&self.logins);
        run_on(&self.handle, async move {
            let polled = model_providers::poll_login(&account);
            if polled.is_err() {
                logins.forget(&account)?;
            }
            let status = polled?;
            logins.settle(None, &status)?;
            Ok(status)
        })
    }

    pub fn model_login_forget(&self, account: &str) -> Result<()> {
        self.logins.forget(account)
    }

    pub fn delete_old_sign_in_copies(&self) -> RuntimeFuture<Vec<String>> {
        let store = Arc::clone(&self.store);
        let root = model_providers::model_provider_profile_root(&self.data_dir);
        run_on(&self.handle, vm_sign_in::delete_old_copies(store, root))
    }

    pub fn logins(&self) -> Arc<LoginBook> {
        Arc::clone(&self.logins)
    }

    pub fn model_login_cancel(&self, account: String) -> RuntimeFuture<ModelProviderLoginStatus> {
        run_on(&self.handle, async move { model_providers::cancel_login(&account) })
    }

    pub fn connect(&self, request: ProviderConnectRequest) -> RuntimeFuture<()> {
        let provider = Arc::clone(&self.provider);
        let expiries = Arc::clone(&self.token_expiries);
        run_on(&self.handle, async move {
            let transport = provider_accounts::connect_transport(&request)?;
            let connected = provider.connect_with_transport(request, transport).await?;
            expiries.lock().await.remove(&connected.connection_id);
            Ok(())
        })
    }

    pub fn tracker_email(&self, tracker: TrackerConnection) -> RuntimeFuture<Option<String>> {
        let service = Arc::clone(&self.trackers);
        run_on(&self.handle, async move { jira_email_impl(&service, &tracker).await })
    }

    pub fn trackers(&self) -> RuntimeFuture<Vec<TrackerConnection>> {
        let service = Arc::clone(&self.trackers);
        run_on(&self.handle, async move { list_connections_impl(&service).await })
    }

    pub fn connect_account(
        &self,
        request: AccountRequest,
    ) -> (RuntimeFuture<SetupFollowUps>, &'static str) {
        match request {
            AccountRequest::Provider(request) => {
                let connecting = self.connect(request);
                (
                    Box::pin(async move { connecting.await.map(|()| SetupFollowUps::default()) }),
                    copy::ACCOUNT_CONNECT_FAILED.as_str(),
                )
            }
            AccountRequest::Tracker(request) => {
                (self.connect_tracker(request), copy::TRACKER_CONNECT_FAILED.as_str())
            }
        }
    }

    fn connect_tracker(&self, request: TrackerRequest) -> RuntimeFuture<SetupFollowUps> {
        let service = Arc::clone(&self.trackers);
        run_on(&self.handle, async move {
            let TrackerRequest { source, base_url, email, token, label, connection_id } = request;
            let mut connection = derive_tracker_connection(source, &base_url)?;
            if let Some(label) = label {
                connection.label = label;
            }
            let editing = connection_id.is_some();
            if let Some(connection_id) = connection_id {
                connection.connection_id = connection_id;
            }
            let persistence = if editing {
                update_connection_impl(&service, connection, email, token).await?
            } else {
                match (source, email, token) {
                    (TrackerSource::YouTrack, _, Some(token)) => {
                        connect_impl(&service, connection, token).await?
                    }
                    (TrackerSource::Jira, Some(email), Some(token)) => {
                        connect_jira_impl(&service, connection, email, token).await?
                    }
                    (TrackerSource::Jira, None, _) => {
                        return Err(Error::Validation {
                            reason: copy::TRACKER_EMAIL_REQUIRED.to_owned(),
                        });
                    }
                    (_, _, None) => {
                        return Err(Error::Validation {
                            reason: copy::TRACKER_TOKEN_REQUIRED.to_owned(),
                        });
                    }
                }
            };
            let mut follow_ups = settled(persistence);
            follow_ups.connected = follow_ups.connected.filter(|_| !editing);
            Ok(follow_ups)
        })
    }

    pub fn tracker_bindings(
        &self,
        repository: PathBuf,
    ) -> RuntimeFuture<Vec<RepositoryTrackerBinding>> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            blocking(move || store::get_repository_tracker_bindings(&store, &repository)).await
        })
    }

    pub fn tracker_projects(
        &self,
        repository: PathBuf,
        connection_id: String,
    ) -> RuntimeFuture<(Vec<TrackerProject>, usize)> {
        let service = Arc::clone(&self.trackers);
        let engine = self.engine.clone();
        run_on(&self.handle, async move {
            let projects = service
                .list_projects(&connection_id)
                .await?
                .map_err(|reason| Error::Validation { reason: failure_line(&reason) })?;
            let sources = engine_runtime(engine)?
                .session
                .read(repository, ReadOperation::IssuePrefixSources {})
                .await?
                .into_issue_prefix_sources()?;
            blocking(move || Ok(suggested_first(projects, &source_prefixes(&sources)))).await
        })
    }

    pub fn detected_tracker_bindings(
        &self,
        repository: PathBuf,
        refresh: bool,
    ) -> RuntimeFuture<DetectedTrackerBindings> {
        let store = Arc::clone(&self.store);
        let service = Arc::clone(&self.trackers);
        let engine = self.engine.clone();
        run_on(&self.handle, async move {
            let session = engine_runtime(engine)?.session;
            let path = crate::runtime::path_text(&repository)?.to_owned();
            let scanned = path.clone();
            let sources_store = Arc::clone(&store);
            let has_connections =
                blocking(move || Ok(!store::list_tracker_connections(&sources_store)?.is_empty()))
                    .await?;
            let candidates = if has_connections {
                let sources = session
                    .read(repository, ReadOperation::IssuePrefixSources {})
                    .await?
                    .into_issue_prefix_sources()?;
                blocking(move || bindings_from_sources(&store, &scanned, &sources)).await?
            } else {
                Vec::new()
            };
            if candidates.is_empty() {
                return Ok(DetectedTrackerBindings::default());
            }
            if refresh {
                service.refresh_project_lists(&candidates).await?;
            }
            let outcome = service.verify_detected_bindings(&path, candidates, false).await?;
            Ok(DetectedTrackerBindings {
                detected: outcome.bindings,
                lookup_failures: outcome.lookup_failures,
            })
        })
    }

    pub fn bind_tracker(&self, binding: RepositoryTrackerBinding) -> RuntimeFuture<()> {
        let service = Arc::clone(&self.trackers);
        let engine = self.engine.clone();
        run_on(&self.handle, async move {
            let runtime = engine_runtime(engine)?;
            let path = PathBuf::from(&binding.repository_path);
            runtime
                .with_repository_lease(path, move || async move {
                    put_binding_admitted(&service, binding, |store, binding| async move {
                        blocking(move || put_binding_impl(&store, &binding)).await
                    })
                    .await
                })
                .await
        })
    }

    pub fn unbind_tracker(&self, repository: String, connection_id: String) -> RuntimeFuture<()> {
        let service = Arc::clone(&self.trackers);
        let engine = self.engine.clone();
        run_on(&self.handle, async move {
            let runtime = engine_runtime(engine)?;
            let path = PathBuf::from(&repository);
            runtime
                .with_repository_lease(path, move || async move {
                    remove_binding_admitted(
                        &service,
                        repository,
                        connection_id,
                        |store, repository, connection_id| async move {
                            blocking(move || {
                                remove_binding_impl(&store, &repository, &connection_id)
                            })
                            .await
                        },
                    )
                    .await
                })
                .await
        })
    }

    pub fn disconnect_tracker(&self, connection: TrackerConnection) -> RuntimeFuture<()> {
        let service = Arc::clone(&self.trackers);
        run_on(&self.handle, async move { disconnect_impl(&service, connection).await })
    }

    pub fn remove_leftover_credentials(&self, connection: TrackerConnection) -> RuntimeFuture<()> {
        let service = Arc::clone(&self.trackers);
        run_on(
            &self.handle,
            async move { remove_leftover_credentials_impl(&service, connection).await },
        )
    }

    pub fn disconnect_accounts(&self, connection_ids: Vec<String>) -> RuntimeFuture<()> {
        let provider = Arc::clone(&self.provider);
        run_on(&self.handle, async move {
            for id in connection_ids {
                provider.disconnect(&id).await?;
            }
            Ok(())
        })
    }

    pub fn load_trackers(&self) -> RuntimeFuture<Vec<ManagedRow>> {
        let trackers = Arc::clone(&self.trackers);
        run_on(&self.handle, async move {
            list_connections_impl(&trackers).await.map(|connected| tracker_rows(&connected))
        })
    }

    pub fn token_expiry_warnings(&self) -> RuntimeFuture<Vec<TokenExpiryWarning>> {
        let store = Arc::clone(&self.store);
        let expiries = Arc::clone(&self.token_expiries);
        run_on(&self.handle, async move {
            let today = chrono::Local::now().date_naive();
            let listing = provider_accounts::list(&store)?;
            expiries
                .lock()
                .await
                .retain(|id, _| expiring_accounts(&listing).any(|one| one.connection_id == *id));
            let mut warnings = Vec::new();
            for account in expiring_accounts(&listing) {
                let id = &account.connection_id;
                if expiries.lock().await.get(id).is_some_and(|(checked, _)| *checked == Some(today))
                {
                    continue;
                }
                let expires = match read_token_expiry(&store, id).await {
                    Ok(day) => day,
                    Err(Error::ProviderResponse { status_code: REFUSED_TOKEN_STATUS, .. }) => {
                        Some(today)
                    }
                    Err(error) => {
                        tracing::warn!(%error, "token expiry not read");
                        expiries.lock().await.insert(id.clone(), (None, None));
                        continue;
                    }
                };
                let before = expiries.lock().await.insert(id.clone(), (Some(today), expires));
                if before.is_some_and(|(checked, _)| checked == Some(today)) {
                    continue;
                }
                if let Some(day) = expires
                    && let Some(summary) = token_expiry_warning(day, today)
                {
                    let step = if day > today {
                        format!("{}. {}", copy::token_expires(day), copy::TOKEN_REPLACE_STEP)
                    } else {
                        copy::TOKEN_REPLACE_STEP.to_owned()
                    };
                    let login = account.login.clone();
                    warnings.push(TokenExpiryWarning { login, summary: summary.as_str(), step });
                }
            }
            Ok(warnings)
        })
    }

    pub fn load_recorded_layers(&self) -> RuntimeFuture<Vec<ManagedRow>> {
        let data_dir = self.data_dir.clone();
        run_on(&self.handle, async move {
            let layers = guest_layers::recorded_status(&data_dir).await?;
            guest_layer_rows(&layers, false)
        })
    }

    pub fn load(
        &self,
        page: ManagedPage,
        repository: Option<&Path>,
        scope: SettingScope,
    ) -> RuntimeFuture<Vec<ManagedRow>> {
        let store = Arc::clone(&self.store);
        let data_dir = self.data_dir.clone();
        let engine = self.engine.clone();
        let companion = self.companion.clone();
        let cache = self.cache.clone();
        let logins = Arc::clone(&self.logins);
        let expiries = Arc::clone(&self.token_expiries);
        let repository = repository.map(Path::to_path_buf);
        run_on(&self.handle, async move {
            match page {
                ManagedPage::GitAccounts => {
                    let listed = Arc::clone(&store);
                    let listing = blocking(move || provider_accounts::list(&listed)).await?;
                    let mut rows = git_account_rows(&listing);
                    let today = chrono::Local::now().date_naive();
                    for (id, (checked, expires)) in expiries.lock().await.iter() {
                        if checked.is_none() || expires.is_some() {
                            note_token_expiry(&mut rows, id, *expires, today);
                        }
                    }
                    Ok(rows)
                }
                ManagedPage::TeamSpace => Ok(Vec::new()),
                ManagedPage::AiHelp | ManagedPage::RepositoryAccess => Ok(Vec::new()),
                ManagedPage::ModelProviders => {
                    let root = model_providers::model_provider_profile_root(&data_dir);
                    let snapshot = model_providers::snapshot_with_probe(store, &root).await?;
                    model_provider_rows(&snapshot, &logins.snapshot()?)
                }
                ManagedPage::GuestImage => guest_layers::status(&data_dir)
                    .await
                    .and_then(|layers| guest_layer_rows(&layers, true)),
                ManagedPage::UserLayers => {
                    user_layers::status(&data_dir).await.map(|layers| layer_rows(&layers))
                }
                ManagedPage::Companion => {
                    Ok(companion_rows(&companion_runtime(companion)?.readout().await?))
                }
                ManagedPage::EngineRemotes => {
                    let runtime = engine_runtime(engine)?;
                    match scope {
                        SettingScope::Global => {
                            let remote = runtime.remote();
                            let grants = match remote {
                                Some(remote) => Some(remote.consent_grants().await?),
                                None => None,
                            };
                            let refused = remote.and_then(|remote| remote.known_hosts_failure());
                            Ok(consent_rows(grants.as_ref(), refused))
                        }
                        SettingScope::Repository => {
                            let data = match &repository {
                                Some(path) => {
                                    Some(runtime.load(path.clone(), StartupClock::start()).await?)
                                }
                                None => None,
                            };
                            Ok(repository_engine_rows(repository.as_deref().zip(data.as_ref())))
                        }
                    }
                }
                ManagedPage::About => {
                    let cache = cache.ok_or_else(|| Error::Validation {
                        reason: copy::STORAGE_UNAVAILABLE.to_owned(),
                    })?;
                    blocking(move || {
                        let settings_file = store::global_settings_path(&store)?;
                        let identity = store::store_identity(&cache, &store)?;
                        Ok(about_rows(
                            copy::APPLICATION_NAME.as_str(),
                            &gitvane_core::build_identity::product_version(
                                RELEASE_TAG,
                                BUILD_COMMIT,
                            ),
                            &data_dir,
                            &settings_file,
                            &identity,
                        ))
                    })
                    .await
                }
            }
        })
    }

    pub fn run(
        &self,
        command: ManagedCommand,
        repository: Option<&Path>,
    ) -> RuntimeFuture<Option<EngineOutcome>> {
        let store = Arc::clone(&self.store);
        let provider = Arc::clone(&self.provider);
        let trackers = Arc::clone(&self.trackers);
        let data_dir = self.data_dir.clone();
        let answers = self.explain_answers();
        let engine = self.engine.clone();
        let companion = self.companion.clone();
        let repository = repository.map(Path::to_path_buf);
        run_on(&self.handle, async move {
            let root = model_providers::model_provider_profile_root(&data_dir);
            match command {
                ManagedCommand::Disconnect(id) => provider.disconnect(&id).await.map(|()| None),
                ManagedCommand::RemoveTracker(connection) => {
                    disconnect_impl(&trackers, connection).await.map(|_| None)
                }
                ManagedCommand::RemoveLeftoverCredentials(connection) => {
                    remove_leftover_credentials_impl(&trackers, connection).await.map(|_| None)
                }
                ManagedCommand::SetModelEnabled { account: id, enabled, revision } => {
                    let mutation =
                        AccountRegistryMutation::SetEnabled { account: account(id)?, enabled };
                    change_model_accounts(store, &root, revision, mutation).await
                }
                ManagedCommand::RenameModel { account: id, label, revision } => {
                    let mutation = AccountRegistryMutation::Rename { account: account(id)?, label };
                    change_model_accounts(store, &root, revision, mutation).await
                }
                ManagedCommand::SetModelConcurrency { account: id, cap, revision } => {
                    let mutation = AccountRegistryMutation::SetConcurrency {
                        account: account(id)?,
                        concurrency_cap: cap,
                    };
                    change_model_accounts(store, &root, revision, mutation).await
                }
                ManagedCommand::ReorderModels { order, revision } => {
                    let order = order.into_iter().map(account).collect::<Result<Vec<_>>>()?;
                    let mutation = AccountRegistryMutation::Reorder(order);
                    change_model_accounts(store, &root, revision, mutation).await
                }
                ManagedCommand::AddModel { service, label, key, cap } => {
                    let account = NewKeyAccount {
                        service,
                        label,
                        secret: key.secret()?,
                        concurrency_cap: cap,
                    };
                    let id = model_providers::add_key_account(Arc::clone(&store), &root, account)
                        .await?;
                    model_providers::check_account_key(store, id).await.map(|_| None)
                }
                ManagedCommand::ReplaceModelKey { account: id, key } => {
                    model_providers::replace_account_key(
                        Arc::clone(&store),
                        id.clone(),
                        key.secret()?,
                    )
                    .await?;
                    model_providers::check_account_key(store, id).await.map(|_| None)
                }
                ManagedCommand::TestModelKey(id) => {
                    model_providers::check_account_key(store, id).await.map(|_| None)
                }
                ManagedCommand::SetModelAutomatic { account: id, automatic_use, revision } => {
                    let key_account_use = if automatic_use {
                        KeyAccountUse::WhenNeeded
                    } else {
                        KeyAccountUse::OnlyWhenChosen
                    };
                    let mutation = AccountRegistryMutation::SetKeyAccountUse {
                        account: account(id)?,
                        key_account_use,
                    };
                    change_model_accounts(store, &root, revision, mutation).await
                }
                ManagedCommand::SetModelLimit { account: id, limit, revision } => {
                    let mutation = AccountRegistryMutation::SetRunLimit {
                        account: account(id)?,
                        limit: limit.amount(),
                    };
                    change_model_accounts(store, &root, revision, mutation).await
                }
                ManagedCommand::BeginRenameModel { .. }
                | ManagedCommand::BeginRemoveModel { .. }
                | ManagedCommand::BeginReplaceModelKey(_)
                | ManagedCommand::BeginModelLimit { .. }
                | ManagedCommand::BeginRemoveTracker(_)
                | ManagedCommand::BeginEditTracker(_)
                | ManagedCommand::BeginRevokeConsent { .. }
                | ManagedCommand::BeginRevokeCompanion { .. }
                | ManagedCommand::ManageCompanion(_)
                | ManagedCommand::ShowCompanionPairing(_)
                | ManagedCommand::ShowCompanionDetails(_)
                | ManagedCommand::ConnectModel(_)
                | ManagedCommand::SignInModel { .. }
                | ManagedCommand::CancelModelLogin(_)
                | ManagedCommand::BeginAntigravityTerms { .. }
                | ManagedCommand::ConfirmAntigravityTerms { .. }
                | ManagedCommand::OpenLink(_)
                | ManagedCommand::BeginAddModelKey
                | ManagedCommand::SetModelMenu(_)
                | ManagedCommand::CopyText(..) => {
                    Err(Error::Validation { reason: copy::MANAGED_COMMAND_VIEW_ONLY.to_owned() })
                }
                ManagedCommand::SubmitModelCode { account, code } => {
                    model_providers::submit_login_code(&account, code.as_str()).map(|()| None)
                }
                ManagedCommand::SignOutModel(id) => {
                    vm_sign_in::sign_out(store, &root, &account(id)?).await.map(|()| None)
                }
                ManagedCommand::AcceptAntigravityTerms => {
                    antigravity::confirm_terms(&store).map(|()| None)
                }
                ManagedCommand::DownloadAntigravity => {
                    antigravity::download(store, &data_dir).await.map(|()| None)
                }
                ManagedCommand::RemoveModel { account: id, revision } => {
                    let mutation = AccountRegistryMutation::Remove(account(id)?);
                    change_model_accounts(store, &root, revision, mutation).await
                }
                ManagedCommand::ActivateLayer(name) => {
                    user_layers::activate(&data_dir, &name).await.map(|_| None)
                }
                ManagedCommand::RemoveLayer(name) => {
                    user_layers::remove(&data_dir, &name).await.map(|()| None)
                }
                ManagedCommand::BuildLayer { name, packages, flake_ref } => {
                    let resource_dir =
                        gitvane_core::agent_run_setup::discover_packaged_resource_directory()?
                            .ok_or_else(|| Error::Validation {
                                reason: copy::LAYER_RESOURCES_UNAVAILABLE.to_owned(),
                            })?;
                    let request = UserLayerBuildRequest { name, packages, flake_ref };
                    gitvane_core::user_layers::build(&resource_dir, &data_dir, request)
                        .await
                        .map(|_| None)
                }
                ManagedCommand::RefreshLayers => Ok(None),
                ManagedCommand::RevokeConsent(key) => {
                    let remote = engine_remote(&engine_runtime(engine)?)?;
                    remote.revoke_consent(key).await.map(|()| None)
                }
                ManagedCommand::PairCompanion => {
                    companion_runtime(companion)?.pair().await.map(|()| None)
                }
                ManagedCommand::AllowCompanion { device, capabilities, allowed } => {
                    blocking(move || allow_companion(&store, &device, &capabilities, allowed))
                        .await
                        .map(|_| None)
                }
                ManagedCommand::SettleCompanion { device, confirmed } => {
                    companion_runtime(companion)?.settle(&device, confirmed).await.map(|()| None)
                }
                ManagedCommand::RevokeCompanion(device) => {
                    companion_runtime(companion)?.revoke(device).await.map(|()| None)
                }
                ManagedCommand::Fetch(remote) => {
                    transport(engine, repository, CommandKind::Fetch, move |options| {
                        options.fetch_remote = Some(remote)
                    })
                    .await
                    .map(Some)
                }
                ManagedCommand::Push(remote) => {
                    transport(engine, repository, CommandKind::Push, move |options| {
                        options.push_remote = Some(remote)
                    })
                    .await
                    .map(Some)
                }
                ManagedCommand::FetchGuestLayer(name) => {
                    crate::preview_host::fetch_guest_layer(&data_dir, &name).await.map(|()| None)
                }
                ManagedCommand::RemoveGuestLayer(name) => {
                    guest_layers::remove(&data_dir, Some(name)).await.map(|_| None)
                }
                ManagedCommand::RemoveAllGuestLayers => {
                    guest_layers::remove(&data_dir, None).await.map(|_| None)
                }
                ManagedCommand::PruneGuestLayers => {
                    guest_layers::prune(&data_dir).await.map(|_| None)
                }
                ManagedCommand::RefreshGuestLayers => {
                    guest_layers::status(&data_dir).await.map(|_| None)
                }
                ManagedCommand::RefreshStorage => Ok(None),
                ManagedCommand::SetAiHelpSettings(settings) => {
                    explain::save_ai_help_settings(store, answers, settings).await.map(|()| None)
                }
                ManagedCommand::RevokeAiHelpConsent { id } => {
                    explain::withdraw_ai_help_consent(store, answers, id).await.map(|_| None)
                }
            }
        })
    }
}
