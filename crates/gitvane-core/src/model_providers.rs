use agents::{AccountPool, CoolingUntil, ModelAccount, PoolAccountStatus, SystemAccountPoolClock};
use serde::Serialize;
use shared_errors::{AgentHistoryRejection, AgentRunError, Error, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::agent_runtime::AgentRunId;
use shared_types::model_pool_history::ModelPoolObservability;
use specta::Type;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use store::{AccountRegistryMutation, SqlStore};

pub const MODEL_PROVIDER_PROFILE_DIRECTORY: &str = "model-provider-profiles";
const CLAUDE_MODEL_FAMILY: &str = "claude";
const CODEX_MODEL_FAMILY: &str = "codex";
const MODEL_PROVIDER_PROBE_CONCURRENCY: usize = 8;
const MODEL_PROVIDER_SNAPSHOT_DEADLINE: Duration = Duration::from_secs(4);
const MODEL_PROVIDER_SNAPSHOT_TASK_FAILED: &str = "model provider snapshot task failed";
const MODEL_PROVIDER_SNAPSHOT_REVISION_ATTEMPTS: usize = 8;

#[derive(Clone, Copy, Serialize, Type)]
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

pub(crate) fn model_accounts(registry: &AccountRegistry) -> Vec<ModelAccount> {
    registry
        .accounts()
        .iter()
        .map(|profile| ModelAccount {
            id: profile.id.clone(),
            credential_id: profile.id.clone(),
            tool: profile.tool,
            enabled: profile.enabled,
            concurrency_cap: profile.concurrency_cap,
            model_families: model_accounts_for_tool(profile.tool),
        })
        .collect()
}

fn model_accounts_for_tool(tool: AccountToolKind) -> Vec<String> {
    vec![
        match tool {
            AccountToolKind::ClaudeCode => CLAUDE_MODEL_FAMILY,
            AccountToolKind::Codex => CODEX_MODEL_FAMILY,
        }
        .to_owned(),
    ]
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
