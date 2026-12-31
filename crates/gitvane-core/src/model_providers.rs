use agents::{
    AccountPool, CoolingUntil, PoolAccountStatus, SystemAccountPoolClock, executable_file,
};
use providers::egress::{PinnedHttpsTransport, SystemResolver};
use providers::model_keys::{
    ModelKeyCheck, ModelKeychain, ModelSecret, OsModelKeychain, check_model_key, delete_model_key,
    model_key_handle, model_key_stored, store_model_key,
};
use serde::Serialize;
use shared_errors::{
    AccountRegistryRejection, AgentHistoryRejection, AgentRunError, Error, MicroVmRefusal,
    MicroVmStage, ModelKeyRefusal, Result,
};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
    DEFAULT_ACCOUNT_CONCURRENCY_CAP, KeyAccountUse, LoginEmail, RunSpendingLimit,
};
use shared_types::agent_runtime::{AgentRunId, IsolationClass};
use shared_types::model_pool_history::ModelPoolObservability;
use shared_types::{AgentSettingsStatus, RepositoryAgentChoice};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
#[cfg(not(target_os = "linux"))]
use std::os::fd::AsRawFd;
use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use store::account_disk::{AccountDisk, signed_in_numbers};
use store::{AccountRegistryMutation, SqlStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
pub use workspace_runtime::agent_run_accounts::openai_keys_enabled;
use workspace_runtime::agent_run_accounts::{
    account_usable, model_accounts, model_accounts_for_tool,
};
pub use workspace_runtime::agent_run_launch::{
    cli_launch_paths, cli_search_paths, cli_search_paths_in, cli_search_paths_without_shell,
};
use workspace_runtime::guest_layers::{
    CLAUDE_CODE_LAYER_NAME, CODEX_LAYER_NAME, GuestLayerStatus, status as guest_layer_status,
};

use crate::antigravity::{self, AntigravityAvailability};
use crate::vm_sign_in::{self, SignIn, SignInControls, SignInNotice, SignInStep};

const MODEL_PROVIDER_PROFILE_DIRECTORY: &str = "model-provider-profiles";
const MODEL_PROVIDER_PROBE_CONCURRENCY: usize = 8;
const MODEL_PROVIDER_SNAPSHOT_DEADLINE: Duration = Duration::from_secs(4);
const MODEL_PROVIDER_SNAPSHOT_TASK_FAILED: &str = "model provider snapshot task failed";
const UNKNOWN_ACCOUNT_FIELD: &str = "accounts";
const KEY_HANDLE_FIELD: &str = "accounts.credential.handle";
const MODEL_PROVIDER_SNAPSHOT_REVISION_ATTEMPTS: usize = 8;
const CLAUDE_PROGRAM: &str = "claude";
const CODEX_PROGRAM: &str = "codex";
const LOGIN_OUTPUT_LIMIT: usize = 65_536;
const LOGIN_TIMEOUT: Duration = Duration::from_secs(900);
const LOGIN_OUTPUT_DRAIN: Duration = Duration::from_secs(2);
const LOGIN_REFUSAL_PREFIXES: [&str; 2] = ["Login failed: ", "Error logging in: "];
const LOGIN_REFUSAL_LIMIT: usize = 200;
const LOGIN_REFUSAL_WORD_LIMIT: usize = 40;
const LINK_MARKER: &str = "://";
const LOGIN_CODE_QUEUE: usize = 1;
const LOGIN_CREDENTIAL_POLL: Duration = Duration::from_secs(1);
const LOGIN_BROWSER_MESSAGE_TIMEOUT: Duration = Duration::from_secs(3);
const LOGIN_BROWSER_URL_MAX_BYTES: usize = 8_192;
const LOGIN_BROWSER_SOCKET_ENV: &str = "GITVANE_BROWSER_SOCKET";
const LOGIN_BROWSER_SOCKET_NAME: &str = "s";
const LOGIN_BROWSER_DIRECTORY_MODE: u32 = 0o700;
const LOGIN_BROWSER_SOCKET_MAX_BYTES: usize = 103;
const LOGIN_HOSTS: [&str; 6] = [
    "claude.ai",
    "claude.com",
    "console.anthropic.com",
    "platform.claude.com",
    "auth.openai.com",
    "chatgpt.com",
];
const CLAUDE_AUTHORIZE_PATH: &str = "/cai/oauth/authorize";
const CLAUDE_CALLBACK_PATH: &str = "/callback";
const CODEX_AUTHORIZE_PATH: &str = "/oauth/authorize";
const CODEX_CALLBACK_PATH: &str = "/auth/callback";
const CODEX_LOGIN_PATH: &str = "/auth/login";
const LOCAL_CALLBACK_ORIGIN: &str = "http://localhost:";
const LOOPBACK_CALLBACK_ORIGIN: &str = "http://127.0.0.1:";
const DEFAULT_CLAUDE_LABEL: &str = "Claude Code";
const DEFAULT_CODEX_LABEL: &str = "Codex";
const DEFAULT_ANTIGRAVITY_LABEL: &str = "Antigravity";

pub fn model_provider_profile_root(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(MODEL_PROVIDER_PROFILE_DIRECTORY)
}

fn data_directory(profile_root: &Path) -> Result<&Path> {
    profile_root.parent().ok_or_else(login_error)
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelProviderAvailability {
    Ready,
    SignedIn,
    SignedOut,
    Unreachable,
    Unavailable,
    Checking,
    ExperimentalOff,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelProviderLane {
    Subscription,
    ApiKey,
    Service,
    Local,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderCooling {
    pub until_ms: i64,
    pub estimated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderAccount {
    pub id: String,
    pub tool: AccountToolKind,
    pub label: String,
    pub lane: ModelProviderLane,
    pub enabled: bool,
    pub concurrency_cap: usize,
    pub model_families: Vec<String>,
    pub running: usize,
    pub cooling: Option<ModelProviderCooling>,
    pub availability: ModelProviderAvailability,
    pub on_this_computer: Option<ModelProviderAvailability>,
    pub vm_sign_ins: Option<usize>,
    pub vm_sign_ins_in_use: usize,
    pub login_command: Option<String>,
    pub login_email: LoginEmail,
    pub automatic_use: bool,
    pub key_account_use: KeyAccountUse,
    pub run_limit: Option<RunSpendingLimit>,
    pub service_url: Option<String>,
    pub model: Option<String>,
    pub key_check: Option<ModelKeyCheck>,
    pub key_refusal: Option<ModelKeyRefusal>,
}

impl ModelProviderAccount {
    pub fn paid_by_key(&self) -> bool {
        matches!(self.lane, ModelProviderLane::ApiKey | ModelProviderLane::Service)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderSnapshot {
    pub revision: String,
    pub accounts: Vec<ModelProviderAccount>,
    pub available_capacity: usize,
    pub cooling_capacity: usize,
    pub claude_available: Option<bool>,
    pub codex_available: Option<bool>,
    pub antigravity: AntigravityAvailability,
    pub antigravity_terms_confirmed: bool,
}

struct PreparedSnapshot {
    snapshot: ModelProviderSnapshot,
    probes: Vec<(usize, String)>,
}

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

pub fn snapshot(store: Arc<SqlStore>, profile_root: &Path) -> Result<ModelProviderSnapshot> {
    prepare_snapshot(store, profile_root).map(|prepared| prepared.snapshot)
}

fn prepare_snapshot(store: Arc<SqlStore>, profile_root: &Path) -> Result<PreparedSnapshot> {
    let cli_availability = cli_availability_for_settings()?;
    for _ in 0..MODEL_PROVIDER_SNAPSHOT_REVISION_ATTEMPTS {
        let (registry, revision) = store.load_configured_account_registry_revision()?;
        let prepared = snapshot_from_registry(
            Arc::clone(&store),
            profile_root,
            &registry,
            revision.clone(),
            true,
            cli_availability,
        );
        let (_, current_revision) = store.load_configured_account_registry_revision()?;
        if current_revision == revision {
            return prepared;
        }
    }
    Err(unavailable())
}

fn snapshot_from_registry(
    store: Arc<SqlStore>,
    profile_root: &Path,
    registry: &AccountRegistry,
    revision: String,
    include_pool: bool,
    cli_availability: (Option<bool>, Option<bool>),
) -> Result<PreparedSnapshot> {
    let (claude_available, codex_available) = cli_availability;
    let antigravity_terms_confirmed = antigravity::terms_confirmed(&store)?;
    if registry.accounts().is_empty() {
        return Ok(PreparedSnapshot {
            snapshot: ModelProviderSnapshot {
                revision,
                accounts: Vec::new(),
                available_capacity: 0,
                cooling_capacity: 0,
                claude_available,
                codex_available,
                antigravity: antigravity::availability(data_directory(profile_root)?)?,
                antigravity_terms_confirmed,
            },
            probes: Vec::new(),
        });
    }
    let statuses = if include_pool {
        match AccountPool::load_existing(store, Arc::new(SystemAccountPoolClock))? {
            Some(pool) => pool.snapshot()?,
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let statuses =
        if pool_configuration_matches(registry, &statuses) { statuses } else { Vec::new() };
    let mut accounts = Vec::with_capacity(registry.accounts().len());
    let mut probes = Vec::new();
    for profile in registry.accounts() {
        let status = statuses.iter().find(|entry| entry.id == profile.id);
        let lane = match &profile.credential {
            AccountCredentialReference::SubscriptionProfile => ModelProviderLane::Subscription,
            AccountCredentialReference::ApiKey { .. } => ModelProviderLane::ApiKey,
            AccountCredentialReference::OpenAiCompatible { .. } => ModelProviderLane::Service,
            AccountCredentialReference::Endpoint { .. } => ModelProviderLane::Local,
        };
        let account = account_view(profile, status, lane, profile_root)?;
        if let (Some(_), AccountCredentialReference::Endpoint { url }) =
            (status, &profile.credential)
        {
            probes.push((accounts.len(), url.clone()));
        }
        accounts.push(account);
    }
    let (available_capacity, cooling_capacity) = capacity(&accounts)?;
    Ok(PreparedSnapshot {
        snapshot: ModelProviderSnapshot {
            revision,
            accounts,
            available_capacity,
            cooling_capacity,
            claude_available,
            codex_available,
            antigravity: antigravity::availability(data_directory(profile_root)?)?,
            antigravity_terms_confirmed,
        },
        probes,
    })
}

fn pool_configuration_matches(registry: &AccountRegistry, statuses: &[PoolAccountStatus]) -> bool {
    statuses.len() == registry.accounts().len()
        && model_accounts(registry).iter().all(|account| {
            statuses.iter().any(|status| {
                status.id == account.id
                    && status.enabled == account.enabled
                    && status.concurrency_cap == account.concurrency_cap
                    && status.model_families == account.model_families
            })
        })
}

pub async fn snapshot_with_probe(
    store: Arc<SqlStore>,
    profile_root: &Path,
) -> Result<ModelProviderSnapshot> {
    let profile_root = profile_root.to_path_buf();
    let prepared = tokio::task::spawn_blocking(move || {
        let prepared = prepare_snapshot(Arc::clone(&store), &profile_root)?;
        ask_sign_ins_in_background(store, profile_root)?;
        Ok::<_, Error>(prepared)
    })
    .await
    .map_err(|_| snapshot_task_failed())??;
    probe_availability(prepared).await
}

pub async fn mutate_with_probe(
    store: Arc<SqlStore>,
    profile_root: &Path,
    expected_revision: String,
    mutation: AccountRegistryMutation,
) -> Result<ModelProviderSnapshot> {
    let profile_root = profile_root.to_path_buf();
    let prepared = tokio::task::spawn_blocking(move || {
        let prepared =
            mutate_prepared(Arc::clone(&store), &profile_root, expected_revision, mutation)?;
        ask_sign_ins_in_background(store, profile_root)?;
        Ok::<_, Error>(prepared)
    })
    .await
    .map_err(|_| snapshot_task_failed())??;
    probe_availability(prepared).await
}

pub async fn pool_observability(
    store: Arc<SqlStore>,
    run_id: AgentRunId,
) -> Result<ModelPoolObservability> {
    let unavailable = || Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable };
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| unavailable())?;
    let now_ms = i64::try_from(elapsed.as_millis()).map_err(|_| unavailable())?;
    store.get_model_pool_observability(run_id, now_ms).await
}

async fn probe_availability(prepared: PreparedSnapshot) -> Result<ModelProviderSnapshot> {
    let PreparedSnapshot { mut snapshot, probes } = prepared;
    for (index, _) in &probes {
        snapshot.accounts[*index].availability = ModelProviderAvailability::Unreachable;
    }
    let deadline = tokio::time::Instant::now() + MODEL_PROVIDER_SNAPSHOT_DEADLINE;
    let mut tasks = tokio::task::JoinSet::new();
    let mut pending = probes.into_iter();
    loop {
        while tasks.len() < MODEL_PROVIDER_PROBE_CONCURRENCY {
            let Some((index, url)) = pending.next() else { break };
            tasks.spawn(async move {
                let ready = Ok(providers::model_provider_status::endpoint_reachable(&url).await);
                (index, ready)
            });
        }
        match providers::model_provider_status::next_probe_result(&mut tasks, deadline).await? {
            Some((index, Ok(true))) => {
                snapshot.accounts[index].availability = ModelProviderAvailability::Ready;
            }
            Some((index, Err(_))) => {
                snapshot.accounts[index].availability = ModelProviderAvailability::Unavailable;
            }
            Some((index, Ok(false))) => {
                snapshot.accounts[index].availability = ModelProviderAvailability::Unreachable;
            }
            None => break,
        }
    }
    let (available_capacity, cooling_capacity) = capacity(&snapshot.accounts)?;
    snapshot.available_capacity = available_capacity;
    snapshot.cooling_capacity = cooling_capacity;
    Ok(snapshot)
}

fn capacity(accounts: &[ModelProviderAccount]) -> Result<(usize, usize)> {
    let mut available = 0usize;
    let mut cooling = 0usize;
    for account in accounts {
        if !account.enabled
            || !matches!(
                account.availability,
                ModelProviderAvailability::Ready | ModelProviderAvailability::SignedIn
            )
        {
            continue;
        }
        if account.cooling.is_some() {
            cooling = cooling.checked_add(account.concurrency_cap).ok_or_else(unavailable)?;
        } else {
            available = available
                .checked_add(account.concurrency_cap.saturating_sub(account.running))
                .ok_or_else(unavailable)?;
        }
    }
    Ok((available, cooling))
}

fn snapshot_task_failed() -> Error {
    Error::Ipc { detail: MODEL_PROVIDER_SNAPSHOT_TASK_FAILED.to_owned() }
}

pub fn mutate(
    store: Arc<SqlStore>,
    profile_root: &Path,
    expected_revision: String,
    mutation: AccountRegistryMutation,
) -> Result<ModelProviderSnapshot> {
    mutate_prepared(store, profile_root, expected_revision, mutation)
        .map(|prepared| prepared.snapshot)
}

fn mutate_prepared(
    store: Arc<SqlStore>,
    profile_root: &Path,
    expected_revision: String,
    mutation: AccountRegistryMutation,
) -> Result<PreparedSnapshot> {
    if let AccountRegistryMutation::Add(profile) = &mutation
        && let Some(handle) = profile.credential.key_handle()
    {
        if handle != model_key_handle(profile.id.as_str()) {
            return Err(Error::AccountRegistry {
                reason: AccountRegistryRejection::InvalidCredentialReference {
                    field: KEY_HANDLE_FIELD,
                },
            });
        }
        if !account_usable(profile) {
            return Err(Error::OpenAiKeysDisabled);
        }
    }
    let sign_ins = match &mutation {
        AccountRegistryMutation::Remove(account) => {
            let sign_ins = stored_sign_ins(&store, profile_root, account)?;
            remove_stored_key(&store, expected_revision.clone(), account)?;
            sign_out_claude_account(&store, profile_root, account)?;
            sign_ins
        }
        _ => None,
    };
    let (registry, revision) =
        store.mutate_configured_account_registry(expected_revision, mutation)?;
    if let Some((disks, profile)) = sign_ins
        && let Err(error) = vm_sign_in::delete_disks(disks)
    {
        return Err(
            match store
                .mutate_configured_account_registry(revision, AccountRegistryMutation::Add(profile))
            {
                Ok(_) => error,
                Err(restore) => error.with_cleanup(restore),
            },
        );
    }
    prepare_applied_mutation(store, profile_root, &registry, revision)
}

fn stored_sign_ins(
    store: &SqlStore,
    profile_root: &Path,
    account: &AccountId,
) -> Result<Option<(Vec<AccountDisk>, AccountProfile)>> {
    let registry = store.load_configured_account_registry()?;
    let Some(profile) = registry.accounts().iter().find(|profile| {
        &profile.id == account
            && profile.credential == AccountCredentialReference::SubscriptionProfile
    }) else {
        return Ok(None);
    };
    let directory = profile_root.join(profile.directory_name());
    let disks = vm_sign_in::stored_disks(&directory, profile.tool)?;
    Ok((!disks.is_empty()).then(|| (disks, profile.clone())))
}

fn sign_out_claude_account(
    store: &SqlStore,
    profile_root: &Path,
    account: &AccountId,
) -> Result<()> {
    let registry = store.load_configured_account_registry()?;
    let Some(profile) = registry.accounts().iter().find(|profile| {
        &profile.id == account
            && profile.tool == AccountToolKind::ClaudeCode
            && matches!(&profile.credential, AccountCredentialReference::SubscriptionProfile)
    }) else {
        return Ok(());
    };
    let Some(program) = tool_executable(profile.tool)? else {
        return Ok(());
    };
    let directory = profile_root.join(profile.directory_name());
    agents::claude_sign_out(&program, profile_root, &directory)?;
    sign_in_answers()?.remove(&directory);
    Ok(())
}

fn remove_stored_key(store: &SqlStore, revision: String, account: &AccountId) -> Result<()> {
    store.require_removable_model_account(revision, account.clone())?;
    key_checks()?.remove(account.as_str());
    let registry = store.load_configured_account_registry()?;
    let own = |profile: &&AccountProfile| &profile.id == account;
    let Some(handle) =
        registry.accounts().iter().find(own).and_then(|profile| profile.credential.key_handle())
    else {
        return Ok(());
    };
    let shared = registry
        .accounts()
        .iter()
        .any(|profile| &profile.id != account && profile.credential.key_handle() == Some(handle));
    if shared {
        return Ok(());
    }
    delete_model_key(handle).map_err(|_| Error::ModelKeyRemovalFailed)
}

fn prepare_applied_mutation(
    store: Arc<SqlStore>,
    profile_root: &Path,
    registry: &AccountRegistry,
    revision: String,
) -> Result<PreparedSnapshot> {
    let (_, current_revision) = store.load_configured_account_registry_revision()?;
    let include_pool = if current_revision == revision {
        reconcile_pool(Arc::clone(&store), registry, revision.clone())?
    } else {
        false
    };
    snapshot_from_registry(
        store,
        profile_root,
        registry,
        revision,
        include_pool,
        cli_availability_for_settings()?,
    )
}

fn reconcile_pool(
    store: Arc<SqlStore>,
    registry: &AccountRegistry,
    revision: String,
) -> Result<bool> {
    if registry.accounts().is_empty() {
        return Ok(false);
    }
    let accounts = model_accounts(registry);
    let pool = AccountPool::new_durable_at_revision(
        registry,
        accounts,
        Arc::new(SystemAccountPoolClock),
        store,
        revision,
    )?;
    Ok(pool.is_some())
}

fn account_view(
    profile: &AccountProfile,
    status: Option<&PoolAccountStatus>,
    lane: ModelProviderLane,
    profile_root: &Path,
) -> Result<ModelProviderAccount> {
    let cooling = status.and_then(|status| status.cooling).map(|until| match until {
        CoolingUntil::Stated(at) => ModelProviderCooling { until_ms: at.value(), estimated: false },
        CoolingUntil::Estimated(at) => {
            ModelProviderCooling { until_ms: at.value(), estimated: true }
        }
    });
    let mut login_email = LoginEmail::Absent;
    let mut on_this_computer = None;
    let mut vm_sign_ins = None;
    let mut availability = match &profile.credential {
        AccountCredentialReference::SubscriptionProfile => {
            let directory = profile_root.join(profile.directory_name());
            if profile.tool != AccountToolKind::Antigravity {
                on_this_computer = Some(match stored_sign_in(&directory)? {
                    Some(Ok(sign_in)) if sign_in.signed_in => {
                        login_email = sign_in.email;
                        ModelProviderAvailability::SignedIn
                    }
                    Some(Ok(_)) => ModelProviderAvailability::SignedOut,
                    Some(Err(_)) => ModelProviderAvailability::Unavailable,
                    None => ModelProviderAvailability::Checking,
                });
            }
            let numbers = signed_in_numbers(&directory, profile.tool)?;
            vm_sign_ins = Some(numbers.len());
            match on_this_computer {
                Some(state) if numbers.is_empty() => state,
                None if numbers.is_empty() => ModelProviderAvailability::SignedOut,
                Some(_) | None => ModelProviderAvailability::SignedIn,
            }
        }
        AccountCredentialReference::ApiKey { handle }
        | AccountCredentialReference::OpenAiCompatible { handle, .. } => {
            match model_key_stored(handle) {
                Ok(true) => ModelProviderAvailability::Ready,
                Ok(false) => ModelProviderAvailability::SignedOut,
                Err(_) => ModelProviderAvailability::Unavailable,
            }
        }
        AccountCredentialReference::Endpoint { .. } => ModelProviderAvailability::SignedOut,
    };
    if status.is_none() {
        availability = ModelProviderAvailability::Unavailable;
    }
    if !account_usable(profile) {
        availability = ModelProviderAvailability::ExperimentalOff;
    }
    let login_command = match &profile.credential {
        AccountCredentialReference::SubscriptionProfile
            if profile.tool != AccountToolKind::Antigravity =>
        {
            match providers::model_provider_status::terminal_login_command(
                profile.tool,
                &profile_root.join(profile.directory_name()),
            ) {
                Ok(command) => Some(command),
                Err(_) => {
                    availability = ModelProviderAvailability::Unavailable;
                    None
                }
            }
        }
        _ => None,
    };
    let last_check = key_checks()?.get(profile.id.as_str()).copied();
    Ok(ModelProviderAccount {
        id: profile.id.as_str().to_owned(),
        tool: profile.tool,
        label: profile.label.clone(),
        lane,
        enabled: profile.enabled,
        concurrency_cap: profile.concurrency_cap,
        model_families: model_accounts_for_tool(profile.tool),
        running: status.map_or(0, |status| status.running),
        cooling,
        availability,
        on_this_computer,
        vm_sign_ins,
        vm_sign_ins_in_use: status.map_or(0, |status| status.sign_ins_in_use),
        login_command,
        login_email,
        automatic_use: matches!(
            profile.key_account_use,
            KeyAccountUse::WhenNeeded | KeyAccountUse::First
        ),
        key_account_use: profile.key_account_use,
        run_limit: profile
            .run_spending_limit()
            .map_err(|reason| Error::AccountRegistry { reason })?,
        service_url: profile.credential.service_url(profile.tool).map(str::to_owned),
        model: profile.credential.endpoint_model().map(str::to_owned),
        key_check: last_check.and_then(std::result::Result::ok),
        key_refusal: last_check.and_then(std::result::Result::err),
    })
}

struct SignInAnswer {
    round: u64,
    file: agents::SignInFileState,
    answer: Result<agents::VendorSignIn>,
}

static SIGN_IN_ROUND: AtomicU64 = AtomicU64::new(0);
static SIGN_INS_ASKED: AtomicBool = AtomicBool::new(false);
static SIGN_IN_ANSWERS: OnceLock<Mutex<HashMap<PathBuf, SignInAnswer>>> = OnceLock::new();

fn sign_in_answers() -> Result<std::sync::MutexGuard<'static, HashMap<PathBuf, SignInAnswer>>> {
    SIGN_IN_ANSWERS.get_or_init(|| Mutex::new(HashMap::new())).lock().map_err(|_| login_error())
}

pub fn forget_sign_ins() {
    SIGN_IN_ROUND.fetch_add(1, Ordering::Relaxed);
}

fn stored_sign_in(directory: &Path) -> Result<Option<Result<agents::VendorSignIn>>> {
    Ok(sign_in_answers()?.get(directory).map(|known| known.answer.clone()))
}

pub async fn ask_sign_ins(store: Arc<SqlStore>, profile_root: &Path) -> Result<()> {
    let profile_root = profile_root.to_path_buf();
    tokio::task::spawn_blocking(move || refresh_sign_ins(&store, &profile_root))
        .await
        .map_err(|_| snapshot_task_failed())?
}

fn ask_sign_ins_in_background(store: Arc<SqlStore>, profile_root: PathBuf) -> Result<()> {
    if SIGN_INS_ASKED.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    std::thread::Builder::new()
        .spawn(move || {
            if let Err(error) = refresh_sign_ins(&store, &profile_root) {
                eprintln!("model provider sign-in check failed: {error}");
            }
            SIGN_INS_ASKED.store(false, Ordering::Release);
        })
        .map(drop)
        .map_err(|_| {
            SIGN_INS_ASKED.store(false, Ordering::Release);
            snapshot_task_failed()
        })
}

fn refresh_sign_ins(store: &SqlStore, profile_root: &Path) -> Result<()> {
    let round = SIGN_IN_ROUND.load(Ordering::Relaxed);
    let signing_in: Vec<String> = login_lock()?
        .iter()
        .filter(|(_, job)| job.status.phase == ModelProviderLoginPhase::Running)
        .map(|(account, _)| account.clone())
        .collect();
    let registry = store.load_configured_account_registry()?;
    let due: Vec<(AccountToolKind, PathBuf, agents::SignInFileState)> = {
        let answers = sign_in_answers()?;
        registry
            .accounts()
            .iter()
            .filter(|profile| {
                profile.tool != AccountToolKind::Antigravity
                    && profile.credential == AccountCredentialReference::SubscriptionProfile
                    && !signing_in.iter().any(|account| account == profile.id.as_str())
            })
            .map(|profile| {
                let directory = profile_root.join(profile.directory_name());
                let file = agents::sign_in_file_state(profile_root, &directory, profile.tool);
                (profile.tool, directory, file)
            })
            .filter(|(_, directory, file)| {
                answers
                    .get(directory)
                    .is_none_or(|known| known.round != round || known.file != *file)
            })
            .collect()
    };
    for batch in due.chunks(MODEL_PROVIDER_PROBE_CONCURRENCY) {
        std::thread::scope(|scope| {
            let asking: Vec<_> = batch
                .iter()
                .map(|(tool, directory, file)| {
                    scope.spawn(move || {
                        let answer = ask_sign_in(*tool, profile_root, directory);
                        let file = *file;
                        sign_in_answers().map(|mut answers| {
                            answers.insert(directory.clone(), SignInAnswer { round, file, answer });
                        })
                    })
                })
                .collect();
            asking.into_iter().try_for_each(|job| {
                job.join().map_err(|_| snapshot_task_failed()).and_then(std::convert::identity)
            })
        })?;
    }
    Ok(())
}

fn ask_sign_in(
    tool: AccountToolKind,
    profile_root: &Path,
    directory: &Path,
) -> Result<agents::VendorSignIn> {
    let program = tool_executable(tool)?.ok_or(Error::ModelProviderLoginUnavailable)?;
    match tool {
        AccountToolKind::ClaudeCode => agents::claude_sign_in(&program, profile_root, directory),
        AccountToolKind::Codex => agents::codex_sign_in(&program, profile_root, directory),
        AccountToolKind::Antigravity => Err(Error::ModelProviderLoginUnavailable),
    }
}

fn signed_in_here(tool: AccountToolKind, profile_root: &Path, directory: &Path) -> Result<bool> {
    match tool {
        AccountToolKind::ClaudeCode => match tool_executable(tool)? {
            Some(program) => {
                Ok(agents::claude_sign_in(&program, profile_root, directory)?.signed_in)
            }
            None => Ok(false),
        },
        AccountToolKind::Codex => Ok(agents::codex_login_stamp(profile_root, directory)?.is_some()),
        AccountToolKind::Antigravity => Ok(false),
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ModelProviderLoginPhase {
    Running,
    SignedIn,
    Failed,
    Cancelled,
    Unavailable,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderLoginStatus {
    pub account_id: Option<String>,
    pub phase: ModelProviderLoginPhase,
    pub code: Option<String>,
    pub terminal_command: Option<String>,
    pub terminal_fallback: bool,
    pub sign_in_url: Option<String>,
    pub device_code: Option<String>,
    pub sign_in_step: Option<SignInStep>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<String>,
    #[serde(skip)]
    pub page_url: Option<String>,
    #[serde(skip)]
    pub page_failed: bool,
    #[serde(skip)]
    pub failure: Option<Error>,
}

impl ModelProviderLoginStatus {
    fn starting(account_id: Option<String>, terminal_command: Option<String>) -> Self {
        Self {
            account_id,
            phase: ModelProviderLoginPhase::Running,
            code: None,
            terminal_command,
            terminal_fallback: false,
            sign_in_url: None,
            device_code: None,
            sign_in_step: None,
            plans: Vec::new(),
            page_url: None,
            page_failed: false,
            failure: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInPlace {
    ThisComputer,
    VirtualMachine { another: bool },
}

impl SignInPlace {
    pub fn usual(tool: AccountToolKind) -> Self {
        match tool {
            AccountToolKind::ClaudeCode | AccountToolKind::Codex => Self::ThisComputer,
            AccountToolKind::Antigravity => Self::VirtualMachine { another: false },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginTarget {
    pub tool: AccountToolKind,
    pub existing: Option<String>,
    pub place: SignInPlace,
}

struct LoginJob {
    tool: AccountToolKind,
    status: ModelProviderLoginStatus,
    cancel: watch::Sender<bool>,
    codes: Option<mpsc::Sender<String>>,
}

static LOGIN_JOBS: OnceLock<Mutex<HashMap<String, LoginJob>>> = OnceLock::new();

fn login_jobs() -> &'static Mutex<HashMap<String, LoginJob>> {
    LOGIN_JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn login_error() -> Error {
    Error::ModelProviderLoginFailed
}

fn login_lock() -> Result<std::sync::MutexGuard<'static, HashMap<String, LoginJob>>> {
    login_jobs().lock().map_err(|_| login_error())
}

fn login_program(tool: AccountToolKind) -> Result<(&'static str, &'static [&'static str])> {
    match tool {
        AccountToolKind::ClaudeCode => Ok((CLAUDE_PROGRAM, &["auth", "login"])),
        AccountToolKind::Codex => Ok((CODEX_PROGRAM, &["login"])),
        AccountToolKind::Antigravity => Err(Error::ModelProviderLoginUnavailable),
    }
}

pub fn tool_available(tool: AccountToolKind) -> Result<bool> {
    tool_available_from_resolution(tool_executable(tool))
}

pub fn tool_available_from_resolution(resolution: Result<Option<PathBuf>>) -> Result<bool> {
    resolution.map(|executable| executable.is_some())
}

fn cli_availability_for_settings() -> Result<(Option<bool>, Option<bool>)> {
    let known = cli_search_paths_without_shell();
    let [claude, codex] =
        [CLAUDE_PROGRAM, CODEX_PROGRAM].map(|program| resolve_cli_in(program, &known).is_some());
    if claude && codex {
        return Ok((Some(true), Some(true)));
    }
    match cli_search_paths() {
        Ok(paths) => Ok((
            Some(resolve_cli_in(CLAUDE_PROGRAM, &paths).is_some()),
            Some(resolve_cli_in(CODEX_PROGRAM, &paths).is_some()),
        )),
        Err(Error::MicroVmRefused {
            reason: MicroVmRefusal::LaunchPathDiscoveryFailed(_), ..
        }) => Ok((claude.then_some(true), codex.then_some(true))),
        Err(error) => Err(error),
    }
}

pub async fn agent_settings_status(
    data_dir: &Path,
    repository_choice: Option<RepositoryAgentChoice>,
) -> Result<AgentSettingsStatus> {
    let (effective_backend, fallback_reason, layers) = match repository_choice {
        Some(RepositoryAgentChoice::OnThisComputer) => {
            (Some(IsolationClass::Host), None, Vec::new())
        }
        Some(RepositoryAgentChoice::NotAllowed) => (None, None, Vec::new()),
        Some(RepositoryAgentChoice::InMicroVm) | None => match guest_layer_status(data_dir).await {
            Ok(layers) => match host_refusal(data_dir).await? {
                Some(reason) => (None, Some(reason), Vec::new()),
                None => (Some(IsolationClass::MicroVm), None, layers),
            },
            Err(error) => (None, Some(recoverable_guest_refusal(error)?), Vec::new()),
        },
    };
    let antigravity_installed = match effective_backend {
        Some(IsolationClass::MicroVm) => {
            Some(antigravity::availability(data_dir)? == AntigravityAvailability::Ready)
        }
        _ => None,
    };
    let (codex_installed, claude_code_installed) = match effective_backend {
        Some(IsolationClass::MicroVm) => (
            Some(guest_cli_layer_available(CODEX_LAYER_NAME, &layers)?),
            Some(guest_cli_layer_available(CLAUDE_CODE_LAYER_NAME, &layers)?),
        ),
        None if repository_choice == Some(RepositoryAgentChoice::InMicroVm) => (None, None),
        Some(IsolationClass::Host) | None => {
            blocking_account_task(move || {
                let (claude, codex) = cli_availability_for_settings()?;
                Ok((codex, claude))
            })
            .await?
        }
    };
    Ok(AgentSettingsStatus {
        codex_installed,
        claude_code_installed,
        antigravity_installed,
        effective_backend,
        fallback_reason,
        mcp_endpoint_enabled: false,
        mcp_endpoint_address: None,
    })
}

#[cfg(target_os = "macos")]
async fn host_refusal(data_dir: &Path) -> Result<Option<MicroVmRefusal>> {
    let data_dir = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        workspace_runtime::agent_run_microvm::scratch_root_refusal(&data_dir)
    })
    .await
    .map_err(|_| Error::Ipc { detail: MODEL_PROVIDER_SNAPSHOT_TASK_FAILED.to_owned() })?
}

#[cfg(target_os = "linux")]
async fn host_refusal(_data_dir: &Path) -> Result<Option<MicroVmRefusal>> {
    tokio::task::spawn_blocking(crate::agent_run_setup::linux_host_refusal)
        .await
        .map_err(|_| Error::Ipc { detail: MODEL_PROVIDER_SNAPSHOT_TASK_FAILED.to_owned() })?
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
async fn host_refusal(_data_dir: &Path) -> Result<Option<MicroVmRefusal>> {
    Ok(None)
}

fn recoverable_guest_refusal(error: Error) -> Result<MicroVmRefusal> {
    use MicroVmRefusal::{GuestLayerUnavailable, WrongArchitecture};
    match error {
        Error::MicroVmRefused {
            reason: reason @ (GuestLayerUnavailable | WrongArchitecture),
            ..
        } => Ok(reason),
        error => Err(error),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSetupGap {
    ModelProvider,
    GuestImage,
    AgentLayer,
    HostCli,
}

async fn host_cli_availability(
    status: &AgentSettingsStatus,
) -> Result<(Option<bool>, Option<bool>)> {
    if status.effective_backend == Some(IsolationClass::MicroVm) {
        return blocking_account_task(cli_availability_for_settings).await;
    }
    Ok((status.claude_code_installed, status.codex_installed))
}

pub async fn agent_setup_gaps(
    registry: &AccountRegistry,
    status: &AgentSettingsStatus,
    repository_choice: Option<RepositoryAgentChoice>,
) -> Result<Vec<AgentSetupGap>> {
    if repository_choice == Some(RepositoryAgentChoice::NotAllowed) {
        return Ok(Vec::new());
    }
    let usable: Vec<&AccountProfile> = registry
        .accounts()
        .iter()
        .filter(|account| {
            account.enabled
                && account_usable(account)
                && account.tool != AccountToolKind::Antigravity
                && !matches!(account.credential, AccountCredentialReference::Endpoint { .. })
        })
        .collect();
    let mut gaps = Vec::new();
    if usable.is_empty() {
        gaps.push(AgentSetupGap::ModelProvider);
    }
    match repository_choice {
        Some(RepositoryAgentChoice::InMicroVm) => {
            let guest = status.effective_backend == Some(IsolationClass::MicroVm);
            let agent =
                [status.codex_installed, status.claude_code_installed].contains(&Some(true));
            if !guest {
                gaps.push(AgentSetupGap::GuestImage);
            } else if !agent {
                gaps.push(AgentSetupGap::AgentLayer);
            }
        }
        Some(RepositoryAgentChoice::OnThisComputer) => {
            if !usable.is_empty() {
                let (claude, codex) = host_cli_availability(status).await?;
                let installed = |tool: AccountToolKind| match tool {
                    AccountToolKind::ClaudeCode => claude == Some(true),
                    AccountToolKind::Codex => codex == Some(true),
                    AccountToolKind::Antigravity => false,
                };
                if !usable.iter().any(|account| installed(account.tool)) {
                    gaps.push(AgentSetupGap::HostCli);
                }
            }
        }
        Some(RepositoryAgentChoice::NotAllowed) | None => {}
    }
    Ok(gaps)
}

fn guest_cli_layer_available(name: &str, statuses: &[GuestLayerStatus]) -> Result<bool> {
    let layer =
        statuses.iter().find(|status| status.name == name).ok_or(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })?;
    Ok(layer.installed && !layer.corrupt)
}

fn tool_executable(tool: AccountToolKind) -> Result<Option<PathBuf>> {
    let (program, _) = login_program(tool)?;
    resolve_cli(program)
}

pub fn resolve_cli_in(program: &str, directories: &[PathBuf]) -> Option<PathBuf> {
    if Path::new(program).components().count() != 1 {
        return None;
    }
    directories
        .iter()
        .map(|directory| directory.join(program))
        .find(|candidate| executable_file(candidate))
}

fn resolve_cli(program: &str) -> Result<Option<PathBuf>> {
    if let Some(executable) = resolve_cli_in(program, &cli_search_paths_without_shell()) {
        return Ok(Some(executable));
    }
    Ok(resolve_cli_in(program, &cli_search_paths()?))
}

pub fn login_environment(
    tool: AccountToolKind,
    profile: &Path,
    program: &Path,
    browser_socket: &Path,
    helper: &Path,
) -> Result<Vec<(OsString, OsString)>> {
    login_program(tool)?;
    if !executable_file(program) {
        return Err(Error::ModelProviderLoginUnavailable);
    }
    let directory = program.parent().ok_or(Error::ModelProviderLoginUnavailable)?;
    let path =
        std::env::join_paths(std::iter::once(directory.to_path_buf()).chain(cli_launch_paths()?))
            .map_err(|_| Error::ModelProviderLoginUnavailable)?;
    let mut environment = vec![(OsString::from("PATH"), path)];
    if tool == AccountToolKind::ClaudeCode {
        environment.extend(agents::claude_account_environment(profile)?);
    } else {
        environment.extend(agents::codex_account_environment(profile)?);
    }
    if executable_file(helper)
        && helper.to_str().is_some_and(|path| {
            !path
                .chars()
                .any(|character| character.is_whitespace() || matches!(character, ':' | '%'))
        })
    {
        environment.extend([
            (OsString::from("BROWSER"), helper.as_os_str().to_os_string()),
            (OsString::from(LOGIN_BROWSER_SOCKET_ENV), browser_socket.as_os_str().to_os_string()),
        ]);
    }
    Ok(environment)
}

pub struct LoginBrowserHandoff {
    listener: UnixListener,
    directory: tempfile::TempDir,
}

impl LoginBrowserHandoff {
    pub async fn new(directory_root: &Path) -> Result<Self> {
        let directory = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(LOGIN_BROWSER_DIRECTORY_MODE))
            .tempdir_in(directory_root)
            .map_err(|_| login_error())?;
        let socket = directory.path().join(LOGIN_BROWSER_SOCKET_NAME);
        if socket.as_os_str().as_bytes().len() > LOGIN_BROWSER_SOCKET_MAX_BYTES {
            return Err(Error::ModelProviderLoginSocketPathTooLong);
        }
        let listener = UnixListener::bind(socket).map_err(|_| login_error())?;
        Ok(Self { listener, directory })
    }

    pub fn socket_path(&self) -> PathBuf {
        self.directory.path().join(LOGIN_BROWSER_SOCKET_NAME)
    }

    pub async fn take_url(self) -> Result<String> {
        let (stream, _) = self.listener.accept().await.map_err(|_| login_error())?;
        if peer_user(&stream) != Some(unsafe { libc::geteuid() }) {
            return Err(login_error());
        }
        let mut raw = String::new();
        tokio::time::timeout(
            LOGIN_BROWSER_MESSAGE_TIMEOUT,
            stream.take((LOGIN_BROWSER_URL_MAX_BYTES + 1) as u64).read_to_string(&mut raw),
        )
        .await
        .map_err(|_| login_error())?
        .map_err(|_| login_error())?;
        if raw.len() > LOGIN_BROWSER_URL_MAX_BYTES || !allowed_login_url(&raw) {
            return Err(login_error());
        }
        Ok(raw)
    }
}

#[cfg(target_os = "linux")]
fn peer_user(stream: &UnixStream) -> Option<libc::uid_t> {
    stream.peer_cred().ok().map(|peer| peer.uid())
}

#[cfg(not(target_os = "linux"))]
fn peer_user(stream: &UnixStream) -> Option<libc::uid_t> {
    let (mut user, mut group) = (0, 0);
    let known = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut user, &mut group) } == 0;
    known.then_some(user)
}

async fn deliver_login_url(socket: &std::ffi::OsStr, raw: &str) -> std::io::Result<()> {
    let mut stream = UnixStream::connect(socket).await?;
    stream.write_all(raw.as_bytes()).await?;
    stream.shutdown().await?;
    stream.read_to_end(&mut Vec::new()).await?;
    Ok(())
}

pub fn model_login_browser_helper() {
    let Some(socket) = std::env::var_os(LOGIN_BROWSER_SOCKET_ENV) else { return };
    let mut arguments = std::env::args_os().skip(1);
    let Some(raw) = arguments.next() else { return };
    let Some(raw) = raw.to_str() else { return };
    if arguments.next().is_some() || url::Url::parse(raw).is_err() {
        return;
    }
    if raw.len() > LOGIN_BROWSER_URL_MAX_BYTES || !allowed_login_url(raw) {
        std::process::exit(1);
    }
    let result = (|| -> Result<()> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| login_error())?
            .block_on(async {
                tokio::time::timeout(LOGIN_BROWSER_MESSAGE_TIMEOUT, deliver_login_url(&socket, raw))
                    .await
                    .map_err(|_| login_error())?
                    .map_err(|_| login_error())
            })
    })();
    std::process::exit(i32::from(result.is_err()));
}

pub fn allowed_login_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else { return false };
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.host_str().is_some_and(|host| LOGIN_HOSTS.contains(&host))
}

pub fn automatic_login_url(tool: AccountToolKind, raw: &str) -> bool {
    if !allowed_login_url(raw) || raw.chars().any(char::is_whitespace) {
        return false;
    }
    let Ok(url) = url::Url::parse(raw) else { return false };
    match tool {
        AccountToolKind::ClaudeCode => {
            url.host_str() == Some("claude.com")
                && url.path() == CLAUDE_AUTHORIZE_PATH
                && local_callback(&url, CLAUDE_CALLBACK_PATH)
        }
        AccountToolKind::Codex => {
            (url.host_str() == Some("auth.openai.com")
                && url.path() == CODEX_AUTHORIZE_PATH
                && local_callback(&url, CODEX_CALLBACK_PATH))
                || (url.host_str() == Some("chatgpt.com") && url.path() == CODEX_LOGIN_PATH)
        }
        AccountToolKind::Antigravity => false,
    }
}

fn local_callback(url: &url::Url, path: &str) -> bool {
    let mut redirects = url.query_pairs().filter(|(name, _)| name == "redirect_uri");
    let Some((_, redirect)) = redirects.next() else { return false };
    if redirects.next().is_some() {
        return false;
    }
    let Ok(callback) = url::Url::parse(&redirect) else { return false };
    let Some(port) = callback.port() else { return false };
    port != 0
        && (redirect == format!("{LOCAL_CALLBACK_ORIGIN}{port}{path}")
            || (path == CODEX_CALLBACK_PATH
                && redirect == format!("{LOOPBACK_CALLBACK_ORIGIN}{port}{path}")))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginOutput {
    Open(String),
    Untrusted,
    Pending,
}

pub fn classify_login_output(tool: AccountToolKind, output: &str) -> LoginOutput {
    let mut untrusted = false;
    for word in output.split_whitespace() {
        let raw = word.trim_matches(|character: char| {
            matches!(character, '"' | '\'' | '<' | '>' | '(' | ')' | ',' | ';')
        });
        if automatic_login_url(tool, raw) {
            return LoginOutput::Open(raw.to_owned());
        }
        untrusted |= (raw.starts_with("https://") || raw.starts_with("http://"))
            && !loopback_login_server(raw);
    }
    if untrusted { LoginOutput::Untrusted } else { LoginOutput::Pending }
}

fn loopback_login_server(raw: &str) -> bool {
    raw.strip_prefix(LOCAL_CALLBACK_ORIGIN)
        .is_some_and(|port| port.trim_end_matches('.').parse::<u16>().is_ok())
}

fn set_terminal_fallback(account_id: &str, value: bool) -> Result<()> {
    update_login(account_id, |status| {
        status.terminal_fallback = value;
        if value {
            status.page_url = None;
        }
    })
}

fn update_login(
    account_id: &str,
    change: impl FnOnce(&mut ModelProviderLoginStatus),
) -> Result<()> {
    let mut jobs = login_lock()?;
    change(&mut jobs.get_mut(account_id).ok_or_else(login_error)?.status);
    Ok(())
}

fn next_account_id() -> Result<AccountId> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| login_error())?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let id =
        format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]);
    AccountId::try_from(id).map_err(|reason| Error::AccountRegistry { reason })
}

pub(crate) fn tool_label(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => DEFAULT_CLAUDE_LABEL,
        AccountToolKind::Codex => DEFAULT_CODEX_LABEL,
        AccountToolKind::Antigravity => DEFAULT_ANTIGRAVITY_LABEL,
    }
}

fn default_label(registry: &AccountRegistry, tool: AccountToolKind) -> String {
    let base = tool_label(tool);
    if !registry.accounts().iter().any(|profile| profile.label == base) {
        return base.to_owned();
    }
    let mut suffix = 2_usize;
    loop {
        let candidate = format!("{base} {suffix}");
        if !registry.accounts().iter().any(|profile| profile.label == candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

fn new_profile(registry: &AccountRegistry, tool: AccountToolKind) -> Result<AccountProfile> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| login_error())?;
    let now = i64::try_from(now.as_secs()).map_err(|_| login_error())?;
    Ok(AccountProfile {
        id: next_account_id()?,
        tool,
        label: default_label(registry, tool),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: DEFAULT_ACCOUNT_CONCURRENCY_CAP,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        created_at_unix_seconds: now,
        updated_at_unix_seconds: now,
    })
}

type KeyCheckOutcome = std::result::Result<ModelKeyCheck, ModelKeyRefusal>;

static KEY_CHECKS: Mutex<BTreeMap<String, KeyCheckOutcome>> = Mutex::new(BTreeMap::new());

fn key_checks() -> Result<MutexGuard<'static, BTreeMap<String, KeyCheckOutcome>>> {
    KEY_CHECKS.lock().map_err(|_| unavailable())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelKeyService {
    Anthropic,
    OpenAi,
    Gemini,
    Compatible { url: String, model: String },
}

pub struct NewKeyAccount {
    pub service: ModelKeyService,
    pub label: String,
    pub secret: ModelSecret,
    pub concurrency_cap: usize,
}

pub async fn add_key_account(
    store: Arc<SqlStore>,
    profile_root: &Path,
    account: NewKeyAccount,
) -> Result<String> {
    let profile_root = profile_root.to_path_buf();
    blocking_account_task(move || {
        let (registry, revision) = store.load_configured_account_registry_revision()?;
        if account.service == ModelKeyService::Gemini {
            if !antigravity::terms_confirmed(&store)? {
                return Err(Error::AgentRun { reason: AgentRunError::AntigravityTermsUnconfirmed });
            }
            antigravity::require_ready(data_directory(&profile_root)?)?;
        }
        let tool = match &account.service {
            ModelKeyService::Gemini => AccountToolKind::Antigravity,
            ModelKeyService::Anthropic => AccountToolKind::ClaudeCode,
            ModelKeyService::OpenAi | ModelKeyService::Compatible { .. } => AccountToolKind::Codex,
        };
        let mut profile = new_profile(&registry, tool)?;
        let handle = model_key_handle(profile.id.as_str());
        profile.label = account.label;
        profile.concurrency_cap = account.concurrency_cap;
        profile.credential = match account.service {
            ModelKeyService::Anthropic | ModelKeyService::OpenAi | ModelKeyService::Gemini => {
                AccountCredentialReference::ApiKey { handle: handle.clone() }
            }
            ModelKeyService::Compatible { url, model } => {
                AccountCredentialReference::OpenAiCompatible {
                    handle: handle.clone(),
                    url: url.trim_end_matches('/').to_owned(),
                    model,
                }
            }
        };
        profile.validate().map_err(|reason| Error::AccountRegistry { reason })?;
        let id = profile.id.as_str().to_owned();
        store_model_key(&handle, &account.secret)?;
        if let Err(error) =
            mutate(store, &profile_root, revision, AccountRegistryMutation::Add(profile))
        {
            if let Err(cleanup) = delete_model_key(&handle) {
                eprintln!("model key cleanup failed: {cleanup}");
            }
            return Err(error);
        }
        Ok(id)
    })
    .await
}

async fn blocking_account_task<T: Send + 'static>(
    task: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(task).await.map_err(|_| snapshot_task_failed())?
}

fn key_profile(store: &SqlStore, account_id: &str) -> Result<(AccountProfile, String)> {
    let (registry, _) = store.load_configured_account_registry_revision()?;
    let profile =
        registry.accounts().iter().find(|profile| profile.id.as_str() == account_id).ok_or_else(
            || Error::AccountRegistry {
                reason: AccountRegistryRejection::UnknownAccount {
                    field: UNKNOWN_ACCOUNT_FIELD,
                    account: account_id.to_owned(),
                },
            },
        )?;
    let handle = profile.credential.key_handle().ok_or(Error::ModelKeyMissing)?.to_owned();
    if !account_usable(profile) {
        return Err(Error::OpenAiKeysDisabled);
    }
    Ok((profile.clone(), handle))
}

pub async fn replace_account_key(
    store: Arc<SqlStore>,
    account_id: String,
    secret: ModelSecret,
) -> Result<()> {
    blocking_account_task(move || {
        let (_, handle) = key_profile(&store, &account_id)?;
        store_model_key(&handle, &secret)?;
        key_checks()?.remove(&account_id);
        Ok(())
    })
    .await
}

pub async fn check_account_key(store: Arc<SqlStore>, account_id: String) -> Result<ModelKeyCheck> {
    let checked = account_id.clone();
    let (profile, secret) = blocking_account_task(move || {
        let (profile, handle) = key_profile(&store, &checked)?;
        Ok((profile, OsModelKeychain.read(&handle)?))
    })
    .await?;
    let check = check_model_key(
        &profile.credential,
        profile.tool,
        secret,
        &SystemResolver,
        &PinnedHttpsTransport,
    )
    .await;
    let outcome = match &check {
        Ok(check) => Some(Ok(*check)),
        Err(Error::ModelKeyRefused { reason }) => Some(Err(*reason)),
        Err(_) => None,
    };
    if let Some(outcome) = outcome {
        key_checks()?.insert(account_id, outcome);
    }
    check
}

pub async fn begin_login(
    store: Arc<SqlStore>,
    profile_root: &Path,
    LoginTarget { tool, existing, place }: LoginTarget,
    helper: &Path,
) -> Result<ModelProviderLoginStatus> {
    if tool == AccountToolKind::Antigravity {
        if place != (SignInPlace::VirtualMachine { another: false }) {
            return Err(Error::ModelProviderLoginUnavailable);
        }
        if !antigravity::terms_confirmed(&store)? {
            return Err(Error::AgentRun { reason: AgentRunError::AntigravityTermsUnconfirmed });
        }
        antigravity::require_ready(data_directory(profile_root)?)?;
    } else if place == SignInPlace::ThisComputer
        && !blocking_account_task(move || tool_available(tool)).await?
    {
        return Ok(ModelProviderLoginStatus {
            phase: ModelProviderLoginPhase::Unavailable,
            code: Some(Error::ModelProviderLoginUnavailable.code().to_owned()),
            ..ModelProviderLoginStatus::starting(existing, None)
        });
    }
    let (registry, revision) = store.load_configured_account_registry_revision()?;
    let created = existing.is_none();
    let profile = match existing {
        Some(id) => registry
            .accounts()
            .iter()
            .find(|profile| profile.id.as_str() == id)
            .filter(|profile| {
                profile.tool == tool
                    && matches!(
                        &profile.credential,
                        AccountCredentialReference::SubscriptionProfile
                    )
            })
            .cloned()
            .ok_or_else(login_error)?,
        None => new_profile(&registry, tool)?,
    };
    let account_id = profile.id.as_str().to_owned();
    {
        let jobs = login_lock()?;
        if jobs
            .get(&account_id)
            .is_some_and(|job| job.status.phase == ModelProviderLoginPhase::Running)
        {
            return Err(Error::ModelProviderLoginBusy);
        }
    }
    let directory = profile_root.join(profile.directory_name());
    std::fs::create_dir_all(profile_root).map_err(|_| login_error())?;
    if created || !directory.exists() {
        std::fs::create_dir(&directory).map_err(|_| login_error())?;
    }
    let directory = match agents::checked_profile_directory(profile_root, &profile) {
        Ok(directory) => directory,
        Err(error) => {
            if created {
                std::fs::remove_dir(&directory).map_err(|_| login_error())?;
            }
            return Err(error);
        }
    };
    let command = match place {
        SignInPlace::VirtualMachine { .. } => Ok(None),
        SignInPlace::ThisComputer => {
            providers::model_provider_status::terminal_login_command(tool, &directory).map(Some)
        }
    };
    let command = match command {
        Ok(command) => command,
        Err(error) => {
            if created {
                std::fs::remove_dir(&directory).map_err(|_| login_error())?;
            }
            return Err(error);
        }
    };
    if created
        && let Err(error) = mutate(
            Arc::clone(&store),
            profile_root,
            revision,
            AccountRegistryMutation::Add(profile.clone()),
        )
    {
        remove_incomplete_profile(&store, &profile, profile_root, &directory)?;
        return Err(error);
    }
    let status = ModelProviderLoginStatus::starting(Some(account_id.clone()), command);
    let (cancel, receiver) = watch::channel(false);
    let (codes, code_receiver) = mpsc::channel(LOGIN_CODE_QUEUE);
    let codes = vm_sign_in::takes_pasted_code(tool).then_some(codes);
    let mut jobs = login_lock()?;
    if jobs.get(&account_id).is_some_and(|job| job.status.phase == ModelProviderLoginPhase::Running)
    {
        return Err(Error::ModelProviderLoginBusy);
    }
    jobs.retain(|_, job| job.status.phase == ModelProviderLoginPhase::Running);
    jobs.insert(account_id.clone(), LoginJob { tool, status: status.clone(), cancel, codes });
    drop(jobs);
    let profile_root = profile_root.to_path_buf();
    let helper = helper.to_path_buf();
    tokio::spawn(async move {
        let result = match place {
            SignInPlace::VirtualMachine { another } => {
                let controls = SignInControls { codes: code_receiver, cancel: receiver };
                run_vm_login(&store, &directory, &profile, another, controls).await
            }
            SignInPlace::ThisComputer => {
                run_login(tool, &profile_root, &directory, &account_id, receiver, &helper).await
            }
        };
        let (phase, failure) = match result {
            Ok(LoginExit::SignedIn) => (ModelProviderLoginPhase::SignedIn, None),
            Ok(LoginExit::Cancelled) => (ModelProviderLoginPhase::Cancelled, None),
            Err(error) => (ModelProviderLoginPhase::Failed, Some(error)),
        };
        let cleanup = if created && phase != ModelProviderLoginPhase::SignedIn {
            terminal_fallback_active(&account_id).and_then(|active| {
                if active {
                    Ok(())
                } else {
                    remove_incomplete_profile(&store, &profile, &profile_root, &directory)
                }
            })
        } else {
            Ok(())
        };
        let failure = match (failure, cleanup) {
            (Some(login), Err(cleanup)) => {
                eprintln!("model provider login cleanup failed: {cleanup}");
                Some(login)
            }
            (login, cleanup) => login.or(cleanup.err()),
        };
        let phase = if failure.is_some() { ModelProviderLoginPhase::Failed } else { phase };
        match sign_in_answers() {
            Ok(mut answers) => {
                answers.remove(&directory);
            }
            Err(error) => eprintln!("model provider sign-in answer stayed: {error}"),
        }
        match login_lock() {
            Ok(mut jobs) => {
                if let Some(job) = jobs.get_mut(&account_id) {
                    job.status.terminal_fallback = false;
                    job.status.phase = phase;
                    job.status.sign_in_url = None;
                    job.status.device_code = None;
                    job.status.sign_in_step = None;
                    job.status.page_url = None;
                    job.status.code = failure.as_ref().map(|error| error.code().to_owned());
                    job.status.failure = failure;
                }
            }
            Err(error) => eprintln!("model provider login status failed: {error}"),
        }
        if let Err(error) = ask_sign_ins_in_background(store, profile_root) {
            eprintln!("model provider sign-in check did not start: {error}");
        }
    });
    Ok(status)
}

fn remove_incomplete_profile(
    store: &Arc<SqlStore>,
    profile: &AccountProfile,
    profile_root: &Path,
    directory: &Path,
) -> Result<()> {
    if !signed_in_numbers(directory, profile.tool)?.is_empty()
        || signed_in_here(profile.tool, profile_root, directory)?
    {
        return Ok(());
    }
    for _ in 0..MODEL_PROVIDER_SNAPSHOT_REVISION_ATTEMPTS {
        let (registry, revision) = store.load_configured_account_registry_revision()?;
        if !registry.accounts().iter().any(|account| account.id == profile.id) {
            return std::fs::remove_dir_all(directory).map_err(|_| login_error());
        }
        match store.mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Remove(profile.id.clone()),
        ) {
            Ok((registry, revision)) => {
                reconcile_pool(Arc::clone(store), &registry, revision)?;
                return std::fs::remove_dir_all(directory).map_err(|_| login_error());
            }
            Err(Error::AccountRegistry { reason: AccountRegistryRejection::RevisionConflict }) => {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Err(login_error())
}

fn keep_login_output(captured: &mut String, chunk: &[u8]) {
    let remaining = LOGIN_OUTPUT_LIMIT.saturating_sub(captured.len());
    captured.push_str(&String::from_utf8_lossy(&chunk[..chunk.len().min(remaining)]));
}

pub(crate) fn shown_words(said: &str) -> String {
    said.split_whitespace()
        .filter(|word| !word.contains(LINK_MARKER) && word.len() <= LOGIN_REFUSAL_WORD_LIMIT)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|character| !character.is_control())
        .take(LOGIN_REFUSAL_LIMIT)
        .collect()
}

fn login_refusal(captured: &str, exit: std::process::ExitStatus) -> Error {
    let said = captured.lines().rev().find_map(|line| {
        LOGIN_REFUSAL_PREFIXES
            .iter()
            .find_map(|prefix| line.split_once(prefix).map(|(_, said)| said))
    });
    let detail = match said {
        Some(said) => shown_words(said),
        None => exit.to_string(),
    };
    Error::ModelProviderLoginRejected { detail }
}

pub fn login_failure(status: &ModelProviderLoginStatus) -> Error {
    if let Some(error) = &status.failure {
        return error.clone();
    }
    match status.code.as_deref() {
        Some(code) if code == Error::ModelProviderLoginBrowserUnavailable.code() => {
            Error::ModelProviderLoginBrowserUnavailable
        }
        Some(code) if code == Error::ModelProviderLoginSocketPathTooLong.code() => {
            Error::ModelProviderLoginSocketPathTooLong
        }
        _ => Error::ModelProviderLoginFailed,
    }
}

pub fn poll_login(account_id: &str) -> Result<ModelProviderLoginStatus> {
    let mut jobs = login_lock()?;
    let status = jobs.get(account_id).map(|job| job.status.clone()).ok_or_else(login_error)?;
    if status.phase != ModelProviderLoginPhase::Running {
        jobs.remove(account_id);
    }
    Ok(status)
}

pub fn cancel_login(account_id: &str) -> Result<ModelProviderLoginStatus> {
    let jobs = login_lock()?;
    let job = jobs.get(account_id).ok_or_else(login_error)?;
    if job.status.phase == ModelProviderLoginPhase::Running {
        job.cancel.send(true).map_err(|_| login_error())?;
    }
    Ok(job.status.clone())
}

pub fn submit_login_code(account_id: &str, code: &str) -> Result<()> {
    let mut jobs = login_lock()?;
    let job = jobs
        .get_mut(account_id)
        .filter(|job| job.status.sign_in_url.is_some())
        .ok_or_else(login_error)?;
    let codes = job.codes.as_ref().ok_or_else(login_error)?;
    codes
        .try_send(vm_sign_in::checked_code(job.tool, code)?)
        .map_err(|_| Error::ModelProviderLoginBusy)?;
    if job.tool == AccountToolKind::ClaudeCode {
        job.codes = None;
    }
    Ok(())
}

async fn run_vm_login(
    store: &Arc<SqlStore>,
    directory: &Path,
    profile: &AccountProfile,
    another: bool,
    mut controls: SignInControls,
) -> Result<LoginExit> {
    let data_dir = directory.parent().ok_or_else(login_error).and_then(data_directory)?;
    let account_id = profile.id.as_str().to_owned();
    let notice = move |notice| take_sign_in_notice(&account_id, notice);
    notice(SignInNotice::Step(SignInStep::GuestImage))?;
    let prepare = SignIn::prepare(Arc::clone(store), data_dir, directory, profile, another);
    let sign_in = tokio::select! {
        prepared = prepare => prepared?,
        asked = vm_sign_in::cancelled(&mut controls.cancel) => {
            return asked.map(|()| LoginExit::Cancelled);
        }
    };
    let signed_in = sign_in.run(controls, notice).await?;
    Ok(if signed_in { LoginExit::SignedIn } else { LoginExit::Cancelled })
}

pub fn noticed_sign_in(
    status: &mut ModelProviderLoginStatus,
    notice: SignInNotice,
) -> Option<String> {
    match notice {
        SignInNotice::Step(step) => {
            status.sign_in_step = Some(step);
            None
        }
        SignInNotice::DeviceCode(code) => {
            status.device_code = Some(code);
            None
        }
        SignInNotice::Address(url) => {
            status.sign_in_step = None;
            status.sign_in_url = Some(url.clone());
            Some(url)
        }
        SignInNotice::Plans(plans) => {
            status.plans = plans;
            None
        }
    }
}

fn take_sign_in_notice(account_id: &str, notice: SignInNotice) -> Result<()> {
    let mut page = None;
    update_login(account_id, |status| page = noticed_sign_in(status, notice))?;
    if let Some(url) = page {
        let account_id = account_id.to_owned();
        tokio::spawn(async move {
            if let Err(error) = open_sign_in_page(&account_id, url, false).await {
                tracing::warn!(%error, "the sign-in page was not handed to the browser");
            }
        });
    }
    Ok(())
}

enum LoginExit {
    SignedIn,
    Cancelled,
}

struct TerminalLogin {
    initial: Option<agents::LoginStamp>,
    pending: Option<agents::LoginStamp>,
}

impl TerminalLogin {
    fn new(tool: AccountToolKind, profile_root: &Path, profile: &Path) -> Result<Option<Self>> {
        if tool != AccountToolKind::Codex {
            return Ok(None);
        }
        let initial = agents::codex_login_stamp(profile_root, profile)?;
        Ok(Some(Self { initial, pending: None }))
    }

    fn completed(&mut self, profile_root: &Path, profile: &Path) -> Result<bool> {
        let current = agents::codex_login_stamp(profile_root, profile)?;
        let stable = current.is_some() && current != self.initial && current == self.pending;
        self.pending = current;
        Ok(stable)
    }
}

async fn hand_off_login(account_id: &str, url: String, terminal_available: bool) -> Result<bool> {
    update_login(account_id, |status| status.page_url = Some(url.clone()))?;
    open_sign_in_page(account_id, url, terminal_available).await
}

async fn open_sign_in_page(
    account_id: &str,
    url: String,
    terminal_available: bool,
) -> Result<bool> {
    let opened = tokio::task::spawn_blocking(move || crate::browser::open(&url))
        .await
        .map_err(|_| login_error())?
        .is_ok();
    if opened { Ok(false) } else { lost_hand_off(account_id, terminal_available) }
}

fn lost_hand_off(account_id: &str, terminal_available: bool) -> Result<bool> {
    if !terminal_available {
        update_login(account_id, |status| status.page_failed = true)?;
    }
    Ok(terminal_available)
}

fn terminal_fallback_active(account_id: &str) -> Result<bool> {
    Ok(login_lock()?.get(account_id).is_some_and(|job| job.status.terminal_fallback))
}

async fn run_login(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    account_id: &str,
    mut cancel: watch::Receiver<bool>,
    helper: &Path,
) -> Result<LoginExit> {
    let (_, args) = login_program(tool)?;
    let program = tool_executable(tool)?.ok_or(Error::ModelProviderLoginUnavailable)?;
    let mut terminal = TerminalLogin::new(tool, profile_root, profile)?;
    let mut credential_poll = tokio::time::interval(LOGIN_CREDENTIAL_POLL);
    credential_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let socket_root = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(root) => PathBuf::from(root),
        None => std::env::temp_dir(),
    };
    let browser = LoginBrowserHandoff::new(&socket_root).await?;
    let process = agents::start_bounded_host_process(
        &program,
        args,
        profile,
        login_environment(tool, profile, &program, &browser.socket_path(), helper)?,
        true,
    )?;
    let browser_url = browser.take_url();
    tokio::pin!(browser_url);
    let mut child = process.child;
    let mut group = agents::ProcessGroupGuard::new(&child)?;
    let mut output = process.output;
    let mut captured = String::new();
    let mut browser_attempted = false;
    let mut browser_received = false;
    let mut fallback = false;
    let mut output_open = true;
    let mut child_running = true;
    let deadline = tokio::time::sleep(LOGIN_TIMEOUT);
    tokio::pin!(deadline);
    loop {
        if fallback && child_running {
            set_terminal_fallback(account_id, true)?;
            group.kill_now(&mut child).await?;
            child_running = false;
        }
        tokio::select! {
            _ = credential_poll.tick(), if fallback => {
                if let Some(watch) = terminal.as_mut()
                    && watch.completed(profile_root, profile)?
                {
                    return Ok(LoginExit::SignedIn);
                }
            }
            url = &mut browser_url, if !browser_received && !browser_attempted => {
                browser_received = true;
                match url {
                    Ok(url) if automatic_login_url(tool, &url) => {
                        browser_attempted = true;
                        fallback = hand_off_login(account_id, url, terminal.is_some()).await?;
                    }
                    Ok(_) | Err(_) => {
                        fallback = lost_hand_off(account_id, terminal.is_some())?;
                    }
                }
            }
            changed = cancel.changed() => {
                changed.map_err(|_| login_error())?;
                if *cancel.borrow() {
                    return Ok(LoginExit::Cancelled);
                }
            }
            _ = &mut deadline => {
                return Err(Error::ModelProviderLoginTimedOut);
            }
            chunk = output.recv(), if output_open && child_running => {
                if let Some(chunk) = chunk {
                    let chunk = chunk?;
                    if captured.len() < LOGIN_OUTPUT_LIMIT {
                        keep_login_output(&mut captured, &chunk);
                        if !browser_attempted {
                            match classify_login_output(tool, &captured) {
                                LoginOutput::Open(url) => {
                                    browser_attempted = true;
                                    fallback =
                                        hand_off_login(account_id, url, terminal.is_some()).await?;
                                }
                                LoginOutput::Untrusted if !fallback => {
                                    fallback = terminal.is_some();
                                }
                                LoginOutput::Untrusted | LoginOutput::Pending => {}
                            }
                        }
                    }
                } else {
                    output_open = false;
                }
            }
            exit = child.wait(), if child_running => {
                let exit = exit.map_err(|_| login_error())?;
                if !exit.success() {
                    let drained = tokio::time::timeout(LOGIN_OUTPUT_DRAIN, async {
                        while let Some(Ok(chunk)) = output.recv().await {
                            keep_login_output(&mut captured, &chunk);
                        }
                    });
                    if drained.await.is_err() {
                        eprintln!("model provider login output stayed open after it ended");
                    }
                    return Err(login_refusal(&captured, exit));
                }
                return Ok(LoginExit::SignedIn);
            }
        }
    }
}
