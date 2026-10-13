use agents::{AccountPool, CoolingUntil, PoolAccountStatus, SystemAccountPoolClock};
use serde::Serialize;
use shared_errors::{
    AccountRegistryRejection, AgentHistoryRejection, AgentRunError, Error, Result,
};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
    DEFAULT_ACCOUNT_CONCURRENCY_CAP,
};
use shared_types::agent_runtime::AgentRunId;
use shared_types::model_pool_history::ModelPoolObservability;
use specta::Type;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use store::{AccountRegistryMutation, SqlStore};
use tokio::sync::watch;
use workspace_runtime::agent_run_accounts::{model_accounts, model_accounts_for_tool};

const MODEL_PROVIDER_PROFILE_DIRECTORY: &str = "model-provider-profiles";
const MODEL_PROVIDER_PROBE_CONCURRENCY: usize = 8;
const MODEL_PROVIDER_SNAPSHOT_DEADLINE: Duration = Duration::from_secs(4);
const MODEL_PROVIDER_SNAPSHOT_TASK_FAILED: &str = "model provider snapshot task failed";
const MODEL_PROVIDER_SNAPSHOT_REVISION_ATTEMPTS: usize = 8;
const CLAUDE_PROGRAM: &str = "claude";
const CODEX_PROGRAM: &str = "codex";
const LOGIN_SHELL_PATH_COMMAND: &str = "printf %s \"$PATH\"";
const LOGIN_SHELL_PATH_TIMEOUT: Duration = Duration::from_secs(2);
const LOGIN_SHELL_PATH_MAX_BYTES: usize = 16_384;
const EXECUTABLE_PERMISSION_MASK: u32 = 0o111;
const LOGIN_BROWSER_SCRIPT_PERMISSIONS: u32 = 0o700;
const WELL_KNOWN_CLI_DIRECTORIES: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];
const HOME_CLI_DIRECTORIES: [&str; 5] =
    [".local/bin", ".claude/local", ".npm-global/bin", ".bun/bin", ".volta/bin"];
const CLAUDE_CONFIG_DIR: &str = "CLAUDE_CONFIG_DIR";
const CODEX_HOME: &str = "CODEX_HOME";
const LOGIN_OUTPUT_LIMIT: usize = 65_536;
const LOGIN_TIMEOUT: Duration = Duration::from_secs(900);
const LOGIN_BROWSER_POLL: Duration = Duration::from_millis(100);
const LOGIN_BROWSER_URL_MAX_BYTES: usize = 8_192;
const LOGIN_BROWSER_SCRIPT: &str = "#!/bin/sh\nset -eu\nprintf '%s' \"$1\" > \"$GITVANE_BROWSER_URL_FILE.pending\"\nmv \"$GITVANE_BROWSER_URL_FILE.pending\" \"$GITVANE_BROWSER_URL_FILE\"\n";
const LOGIN_BROWSER_SCRIPT_NAME: &str = "open-browser";
const LOGIN_BROWSER_URL_NAME: &str = "browser-url";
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
const DEFAULT_CLAUDE_LABEL: &str = "Claude Code";
const DEFAULT_CODEX_LABEL: &str = "Codex";

pub fn model_provider_profile_root(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(MODEL_PROVIDER_PROFILE_DIRECTORY)
}

#[derive(Clone, Copy, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ModelProviderAvailability {
    Ready,
    SignedIn,
    SignedOut,
    Unreachable,
    Unavailable,
}

#[derive(Clone, Copy, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ModelProviderLane {
    Subscription,
    ApiKey,
    Local,
}

#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderCooling {
    pub until_ms: i64,
    pub estimated: bool,
}

#[derive(Serialize, Type)]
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
    pub login_command: Option<String>,
}

#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderSnapshot {
    pub revision: String,
    pub accounts: Vec<ModelProviderAccount>,
    pub available_capacity: usize,
    pub cooling_capacity: usize,
    pub claude_available: bool,
    pub codex_available: bool,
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
    for _ in 0..MODEL_PROVIDER_SNAPSHOT_REVISION_ATTEMPTS {
        let (registry, revision) = store.load_configured_account_registry_revision()?;
        if let Some(prepared) =
            prepare_snapshot_at_revision(Arc::clone(&store), profile_root, &registry, revision)?
        {
            return Ok(prepared);
        }
    }
    Err(unavailable())
}

fn prepare_snapshot_at_revision(
    store: Arc<SqlStore>,
    profile_root: &Path,
    registry: &AccountRegistry,
    revision: String,
) -> Result<Option<PreparedSnapshot>> {
    let prepared =
        snapshot_from_registry(Arc::clone(&store), profile_root, registry, revision.clone(), true);
    let (_, current_revision) = store.load_configured_account_registry_revision()?;
    if current_revision != revision {
        return Ok(None);
    }
    prepared.map(Some)
}

fn snapshot_from_registry(
    store: Arc<SqlStore>,
    profile_root: &Path,
    registry: &AccountRegistry,
    revision: String,
    include_pool: bool,
) -> Result<PreparedSnapshot> {
    if registry.accounts().is_empty() {
        return Ok(PreparedSnapshot {
            snapshot: ModelProviderSnapshot {
                revision,
                accounts: Vec::new(),
                available_capacity: 0,
                cooling_capacity: 0,
                claude_available: tool_available(AccountToolKind::ClaudeCode),
                codex_available: tool_available(AccountToolKind::Codex),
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
            claude_available: tool_available(AccountToolKind::ClaudeCode),
            codex_available: tool_available(AccountToolKind::Codex),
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
    let prepared = tokio::task::spawn_blocking(move || prepare_snapshot(store, &profile_root))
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
        mutate_prepared(store, &profile_root, expected_revision, mutation)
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
    let (registry, revision) =
        store.mutate_configured_account_registry(expected_revision, mutation)?;
    prepare_applied_mutation(store, profile_root, &registry, revision)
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
    snapshot_from_registry(store, profile_root, registry, revision, include_pool)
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
    let mut availability = match &profile.credential {
        AccountCredentialReference::SubscriptionProfile => {
            match agents::vendor_auth_probe(
                profile.tool,
                profile_root,
                &profile_root.join(profile.directory_name()),
            ) {
                Ok(true) => ModelProviderAvailability::SignedIn,
                Ok(false) => ModelProviderAvailability::SignedOut,
                Err(_) => ModelProviderAvailability::Unavailable,
            }
        }
        AccountCredentialReference::ApiKey { handle } => {
            match providers::model_provider_status::api_key_available(handle) {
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
    let login_command = match &profile.credential {
        AccountCredentialReference::SubscriptionProfile => {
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
        login_command,
    })
}

#[derive(Clone, Copy, Debug, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ModelProviderLoginPhase {
    Running,
    SignedIn,
    Failed,
    Cancelled,
    Unavailable,
}

#[derive(Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderLoginStatus {
    pub account_id: Option<String>,
    pub phase: ModelProviderLoginPhase,
    pub code: Option<String>,
    pub terminal_command: Option<String>,
    pub terminal_fallback: bool,
}

struct LoginJob {
    status: ModelProviderLoginStatus,
    cancel: watch::Sender<bool>,
}

static LOGIN_JOBS: OnceLock<Mutex<HashMap<String, LoginJob>>> = OnceLock::new();
static LOGIN_SHELL_PATH: OnceLock<Vec<PathBuf>> = OnceLock::new();

fn login_jobs() -> &'static Mutex<HashMap<String, LoginJob>> {
    LOGIN_JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn login_error() -> Error {
    Error::ModelProviderLoginFailed
}

fn login_lock() -> Result<std::sync::MutexGuard<'static, HashMap<String, LoginJob>>> {
    login_jobs().lock().map_err(|_| login_error())
}

fn login_program(tool: AccountToolKind) -> (&'static str, &'static [&'static str], &'static str) {
    match tool {
        AccountToolKind::ClaudeCode => (CLAUDE_PROGRAM, &["auth", "login"], CLAUDE_CONFIG_DIR),
        AccountToolKind::Codex => (CODEX_PROGRAM, &["login"], CODEX_HOME),
    }
}

pub fn tool_available(tool: AccountToolKind) -> bool {
    tool_executable(tool).is_some()
}

fn tool_executable(tool: AccountToolKind) -> Option<PathBuf> {
    let (program, _, _) = login_program(tool);
    resolve_cli(program)
}

fn executable_file(path: &Path) -> bool {
    path.is_absolute()
        && std::fs::metadata(path).is_ok_and(|metadata| {
            metadata.is_file() && metadata.permissions().mode() & EXECUTABLE_PERMISSION_MASK != 0
        })
}

fn path_directories(path: Option<&std::ffi::OsStr>) -> Vec<PathBuf> {
    path.map(std::env::split_paths)
        .into_iter()
        .flatten()
        .filter(|directory| directory.is_absolute())
        .collect()
}

fn login_shell_directories() -> Vec<PathBuf> {
    let Some(shell) = std::env::var_os("SHELL").map(PathBuf::from) else {
        return Vec::new();
    };
    if !executable_file(&shell) {
        return Vec::new();
    }
    let Some(directory) = std::env::current_dir().ok() else { return Vec::new() };
    let environment = std::env::vars_os().collect();
    let Some(output) = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
        runtime.block_on(async move {
            tokio::time::timeout(LOGIN_SHELL_PATH_TIMEOUT, async move {
                let process = agents::start_bounded_host_process(
                    &shell,
                    &["-l", "-c", LOGIN_SHELL_PATH_COMMAND],
                    &directory,
                    environment,
                )
                .ok()?;
                let mut child = process.child;
                let mut output = process.output;
                let mut captured = Vec::new();
                let mut status = None;
                let mut output_open = true;
                while status.is_none() || output_open {
                    tokio::select! {
                        exit = child.wait(), if status.is_none() => status = Some(exit.ok()?),
                        chunk = output.recv(), if output_open => match chunk {
                            Some(Ok(bytes)) if bytes.len() <= LOGIN_SHELL_PATH_MAX_BYTES - captured.len() => captured.extend(bytes),
                            Some(Ok(_)) | Some(Err(_)) => return None,
                            None => output_open = false,
                        },
                    }
                }
                status.filter(|exit| exit.success())?;
                Some(captured)
            })
            .await
            .ok()
            .flatten()
        })
    })
    .join()
    .ok()
    .flatten() else { return Vec::new() };
    path_directories(Some(std::ffi::OsStr::from_bytes(&output)))
}

fn cli_directories(
    process_path: Option<&std::ffi::OsStr>,
    shell: &[PathBuf],
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut directories = path_directories(process_path);
    directories.extend_from_slice(shell);
    directories.extend(WELL_KNOWN_CLI_DIRECTORIES.map(PathBuf::from));
    if let Some(home) = home.filter(|path| path.is_absolute()) {
        directories.extend(HOME_CLI_DIRECTORIES.map(|directory| home.join(directory)));
    }
    directories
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

fn resolve_cli(program: &str) -> Option<PathBuf> {
    let process = path_directories(std::env::var_os("PATH").as_deref());
    if let Some(found) = resolve_cli_in(program, &process) {
        return Some(found);
    }
    let shell = LOGIN_SHELL_PATH.get_or_init(login_shell_directories);
    if let Some(found) = resolve_cli_in(program, shell) {
        return Some(found);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let fixed = cli_directories(None, &[], home.as_deref());
    resolve_cli_in(program, &fixed)
}

pub fn login_environment(
    tool: AccountToolKind,
    profile: &Path,
    program: &Path,
    browser_script: &Path,
    browser_url_file: &Path,
) -> Result<Vec<(OsString, OsString)>> {
    let (_, _, config_key) = login_program(tool);
    if !executable_file(program) {
        return Err(Error::ModelProviderLoginUnavailable);
    }
    let directory = program.parent().ok_or(Error::ModelProviderLoginUnavailable)?;
    let shell = LOGIN_SHELL_PATH.get_or_init(login_shell_directories);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut directories = vec![directory.to_path_buf()];
    directories.extend(cli_directories(
        std::env::var_os("PATH").as_deref(),
        shell,
        home.as_deref(),
    ));
    let path =
        std::env::join_paths(directories).map_err(|_| Error::ModelProviderLoginUnavailable)?;
    let profile = profile.as_os_str().to_os_string();
    Ok(vec![
        (OsString::from("PATH"), path),
        (OsString::from("HOME"), profile.clone()),
        (OsString::from("XDG_CONFIG_HOME"), profile.clone()),
        (OsString::from(config_key), profile),
        (OsString::from("BROWSER"), browser_script.as_os_str().to_os_string()),
        (OsString::from("GITVANE_BROWSER_URL_FILE"), browser_url_file.as_os_str().to_os_string()),
    ])
}

struct LoginBrowserHandoff {
    _directory: tempfile::TempDir,
    script: PathBuf,
    url_file: PathBuf,
}

impl LoginBrowserHandoff {
    fn new(profile: &Path) -> Result<Self> {
        let directory = tempfile::tempdir_in(profile).map_err(|_| login_error())?;
        let script = directory.path().join(LOGIN_BROWSER_SCRIPT_NAME);
        let url_file = directory.path().join(LOGIN_BROWSER_URL_NAME);
        std::fs::write(&script, LOGIN_BROWSER_SCRIPT).map_err(|_| login_error())?;
        std::fs::set_permissions(
            &script,
            std::fs::Permissions::from_mode(LOGIN_BROWSER_SCRIPT_PERMISSIONS),
        )
        .map_err(|_| login_error())?;
        Ok(Self { _directory: directory, script, url_file })
    }

    fn take_url(&self) -> Result<Option<String>> {
        let file = match std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&self.url_file)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(login_error()),
        };
        let metadata = file.metadata().map_err(|_| login_error())?;
        if !metadata.is_file() || metadata.len() > LOGIN_BROWSER_URL_MAX_BYTES as u64 {
            return Err(login_error());
        }
        let mut raw = String::new();
        file.take((LOGIN_BROWSER_URL_MAX_BYTES + 1) as u64)
            .read_to_string(&mut raw)
            .map_err(|_| login_error())?;
        if raw.len() > LOGIN_BROWSER_URL_MAX_BYTES {
            return Err(login_error());
        }
        std::fs::remove_file(&self.url_file).map_err(|_| login_error())?;
        Ok(Some(raw))
    }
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
    redirect == format!("{LOCAL_CALLBACK_ORIGIN}{port}{path}")
}

pub fn printed_login_url(output: &str) -> Option<String> {
    output.split_whitespace().find_map(|word| {
        let raw = word.trim_matches(|character: char| {
            matches!(character, '"' | '\'' | '<' | '>' | '(' | ')' | ',' | ';')
        });
        allowed_login_url(raw).then(|| raw.to_owned())
    })
}

fn printed_untrusted_url(tool: AccountToolKind, output: &str) -> bool {
    output.split_whitespace().any(|word| {
        let raw = word.trim_matches(|character: char| {
            matches!(character, '"' | '\'' | '<' | '>' | '(' | ')' | ',' | ';')
        });
        (raw.starts_with("https://") || raw.starts_with("http://"))
            && !automatic_login_url(tool, raw)
    })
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

fn default_label(registry: &AccountRegistry, tool: AccountToolKind) -> String {
    let base = match tool {
        AccountToolKind::ClaudeCode => DEFAULT_CLAUDE_LABEL,
        AccountToolKind::Codex => DEFAULT_CODEX_LABEL,
    };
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
        created_at_unix_seconds: now,
        updated_at_unix_seconds: now,
    })
}

pub async fn add_other_connection(
    store: Arc<SqlStore>,
    profile_root: &Path,
    tool: AccountToolKind,
    label: String,
    credential: AccountCredentialReference,
) -> Result<ModelProviderSnapshot> {
    if matches!(&credential, AccountCredentialReference::SubscriptionProfile) {
        return Err(login_error());
    }
    let (registry, revision) = store.load_configured_account_registry_revision()?;
    let mut profile = new_profile(&registry, tool)?;
    profile.label = label;
    profile.credential = credential;
    mutate_with_probe(store, profile_root, revision, AccountRegistryMutation::Add(profile)).await
}

pub async fn begin_login(
    store: Arc<SqlStore>,
    profile_root: &Path,
    tool: AccountToolKind,
    existing_id: Option<String>,
) -> Result<ModelProviderLoginStatus> {
    if !tool_available(tool) {
        return Ok(ModelProviderLoginStatus {
            account_id: existing_id,
            phase: ModelProviderLoginPhase::Unavailable,
            code: Some(Error::ModelProviderLoginUnavailable.code().to_owned()),
            terminal_command: None,
            terminal_fallback: false,
        });
    }
    let (registry, revision) = store.load_configured_account_registry_revision()?;
    let created = existing_id.is_none();
    let profile = match existing_id {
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
    let command = match providers::model_provider_status::terminal_login_command(tool, &directory) {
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
        remove_incomplete_profile(&store, &profile, &directory)?;
        return Err(error);
    }
    let status = ModelProviderLoginStatus {
        account_id: Some(account_id.clone()),
        phase: ModelProviderLoginPhase::Running,
        code: None,
        terminal_command: Some(command),
        terminal_fallback: false,
    };
    let (cancel, receiver) = watch::channel(false);
    let mut jobs = login_lock()?;
    if jobs.get(&account_id).is_some_and(|job| job.status.phase == ModelProviderLoginPhase::Running)
    {
        return Err(Error::ModelProviderLoginBusy);
    }
    jobs.retain(|_, job| job.status.phase == ModelProviderLoginPhase::Running);
    jobs.insert(account_id.clone(), LoginJob { status: status.clone(), cancel });
    drop(jobs);
    tokio::spawn(async move {
        let result = run_login(tool, &directory, &account_id, receiver).await;
        let phase = match result {
            Ok(LoginExit::SignedIn) => ModelProviderLoginPhase::SignedIn,
            Ok(LoginExit::Cancelled) => ModelProviderLoginPhase::Cancelled,
            Err(_) => ModelProviderLoginPhase::Failed,
        };
        let cleanup = if created && phase != ModelProviderLoginPhase::SignedIn {
            remove_incomplete_profile(&store, &profile, &directory)
        } else {
            Ok(())
        };
        match login_lock() {
            Ok(mut jobs) => {
                if let Some(job) = jobs.get_mut(&account_id) {
                    job.status.phase =
                        if cleanup.is_ok() { phase } else { ModelProviderLoginPhase::Failed };
                    if job.status.phase == ModelProviderLoginPhase::Failed {
                        job.status.code = Some(Error::ModelProviderLoginFailed.code().to_owned());
                    }
                }
            }
            Err(error) => eprintln!("model provider login status failed: {error}"),
        }
    });
    Ok(status)
}

fn remove_incomplete_profile(
    store: &Arc<SqlStore>,
    profile: &AccountProfile,
    directory: &Path,
) -> Result<()> {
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

enum LoginExit {
    SignedIn,
    Cancelled,
}

async fn run_login(
    tool: AccountToolKind,
    profile: &Path,
    account_id: &str,
    mut cancel: watch::Receiver<bool>,
) -> Result<LoginExit> {
    let (_, args, _) = login_program(tool);
    let program = tool_executable(tool).ok_or(Error::ModelProviderLoginUnavailable)?;
    let browser = LoginBrowserHandoff::new(profile)?;
    let process = agents::start_bounded_host_process(
        &program,
        args,
        profile,
        login_environment(tool, profile, &program, &browser.script, &browser.url_file)?,
    )?;
    let mut child = process.child;
    let mut output = process.output;
    let mut captured = String::new();
    let mut opened = false;
    let mut fallback = false;
    let mut output_open = true;
    let mut browser_poll = tokio::time::interval(LOGIN_BROWSER_POLL);
    let deadline = tokio::time::sleep(LOGIN_TIMEOUT);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = browser_poll.tick() => {
                if let Some(url) = browser.take_url()? {
                    if automatic_login_url(tool, &url) {
                        if !opened {
                            opened = true;
                            if fallback {
                                fallback = false;
                                let mut jobs = login_lock()?;
                                let job = jobs.get_mut(account_id).ok_or_else(login_error)?;
                                job.status.terminal_fallback = false;
                            }
                            tokio::task::spawn_blocking(move || open::that(url)).await
                                .map_err(|_| login_error())?.map_err(|_| login_error())?;
                        }
                    } else if !opened {
                        fallback = true;
                        let mut jobs = login_lock()?;
                        let job = jobs.get_mut(account_id).ok_or_else(login_error)?;
                        job.status.terminal_fallback = true;
                    }
                }
            }
            changed = cancel.changed() => {
                changed.map_err(|_| login_error())?;
                if *cancel.borrow() {
                    child.kill().await.map_err(|_| login_error())?;
                    return Ok(LoginExit::Cancelled);
                }
            }
            _ = &mut deadline => {
                child.kill().await.map_err(|_| login_error())?;
                return Err(login_error());
            }
            chunk = output.recv(), if output_open => {
                if let Some(chunk) = chunk {
                    let chunk = chunk?;
                    if captured.len() < LOGIN_OUTPUT_LIMIT {
                        let remaining = LOGIN_OUTPUT_LIMIT - captured.len();
                        captured.push_str(&String::from_utf8_lossy(&chunk[..chunk.len().min(remaining)]));
                        if !opened && !fallback && printed_untrusted_url(tool, &captured) {
                            fallback = true;
                            let mut jobs = login_lock()?;
                            let job = jobs.get_mut(account_id).ok_or_else(login_error)?;
                            job.status.terminal_fallback = true;
                        }
                        if !opened && let Some(url) = printed_login_url(&captured)
                            && automatic_login_url(tool, &url) {
                            opened = true;
                            tokio::task::spawn_blocking(move || open::that(url)).await
                                .map_err(|_| login_error())?.map_err(|_| login_error())?;
                        }
                    }
                } else {
                    output_open = false;
                }
            }
            exit = child.wait() => {
                if !exit.map_err(|_| login_error())?.success() {
                    return Err(login_error());
                }
                return Ok(LoginExit::SignedIn);
            }
        }
    }
}
