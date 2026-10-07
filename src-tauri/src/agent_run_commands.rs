use crate::desktop_workers;
use crate::error::IpcError;
use crate::ipc::dispatch;
use agents::microvm::session::MicroVmRunner;
use agents::{
    AccountPool, ApiKeyLane, CodexLocalProvider, LaneDispatcher, LocalInferenceLane, ModelAccount,
    SubscriptionLane, SystemAccountPoolClock,
};
use gitvane_core::agent_run_egress::ProviderSessionGateway;
use gitvane_core::model_providers::ModelProviderSnapshot;
use shared_errors::{Error, Result};
use shared_types::account_registry::{AccountId, AccountProfile, AccountToolKind};
use shared_types::agent_history::{
    AgentArtifactChunk, AgentRunDetail, PoolHistoryRetentionSettings,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunPage, AgentRunReplay, AgentRunRequest,
    AgentWorktreeOwnershipSnapshot,
};
use shared_types::microvm::SessionDescription;
use shared_types::model_pool_history::ModelPoolObservability;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use tauri_specta::Event;
use workspace_runtime::agent_author::AuthorArtifact;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_history::AgentHistoryService;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost, RunServices};

const AGENT_RUN_POLL_INTERVAL: Duration = Duration::from_millis(500);
const AGENT_RUN_SUBSCRIPTION_LIFETIME: Duration = Duration::from_secs(30);
const AGENT_RUN_CHANNEL_UNAVAILABLE: &str = "agent run channel is unavailable";
const AGENT_RUN_EVENT_UNAVAILABLE: &str = "agent run event is unavailable";
const CLAUDE_MODEL_FAMILY: &str = "claude";
const CODEX_MODEL_FAMILY: &str = "codex";
const MODEL_PROVIDER_PROFILE_DIRECTORY: &str = "model-provider-profiles";
const MODEL_PROVIDER_PROBE_CONCURRENCY: usize = 8;
const MODEL_PROVIDER_SNAPSHOT_DEADLINE: Duration = Duration::from_secs(4);
const AGENT_HISTORY_RETENTION_SHUTDOWN_DEADLINE: Duration = Duration::from_secs(10);
const POOL_HISTORY_RETENTION_INPUT_MAX_BYTES: usize = 512;

pub struct AgentHistoryRetentionTask {
    handle: tauri::async_runtime::JoinHandle<()>,
    stop: tokio::sync::watch::Sender<bool>,
}

impl AgentHistoryRetentionTask {
    pub fn new(
        handle: tauri::async_runtime::JoinHandle<()>,
        stop: tokio::sync::watch::Sender<bool>,
    ) -> Self {
        Self { handle, stop }
    }

    pub async fn stop(mut self) {
        if let Err(error) = self.stop.send(true) {
            eprintln!("agent history retention cancellation failed: {error}");
        }
        match tokio::time::timeout(AGENT_HISTORY_RETENTION_SHUTDOWN_DEADLINE, &mut self.handle)
            .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("agent history retention task failed: {error}"),
            Err(error) => {
                eprintln!("agent history retention shutdown timed out: {error}");
                self.handle.abort();
            }
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunLifecycleEvent {
    pub repository_path: String,
    pub replay: AgentRunReplay,
}

#[derive(serde::Deserialize, specta::Type)]
#[serde(transparent)]
#[specta(transparent)]
pub struct PoolHistoryRetentionInput(
    #[specta(type = PoolHistoryRetentionSettings)] serde_json::Value,
);

impl PoolHistoryRetentionInput {
    pub fn into_settings(self) -> Result<PoolHistoryRetentionSettings> {
        let invalid = || Error::AgentHistory {
            reason: shared_errors::AgentHistoryRejection::InvalidRetentionSettings,
        };
        if serde_json::to_vec(&self.0).map_err(|_| invalid())?.len()
            > POOL_HISTORY_RETENTION_INPUT_MAX_BYTES
        {
            return Err(invalid());
        }
        serde_json::from_value(self.0).map_err(|_| invalid())
    }
}

pub fn initialize(
    store: Arc<store::SqlStore>,
    app_data_dir: &std::path::Path,
    resource_dir: Option<&std::path::Path>,
    mcp_host: Arc<dyn RunMcpHost>,
    bus: BusService,
) -> Result<(Arc<RunServices>, Option<Arc<MicroVmRunner>>)> {
    let registry = store.load_configured_account_registry()?;
    let pool = if !registry.accounts().is_empty() {
        let accounts = registry
            .accounts()
            .iter()
            .map(|profile| ModelAccount {
                id: profile.id.clone(),
                credential_id: profile.id.clone(),
                tool: profile.tool,
                enabled: profile.enabled,
                concurrency_cap: profile.concurrency_cap,
                model_families: vec![
                    match profile.tool {
                        AccountToolKind::ClaudeCode => CLAUDE_MODEL_FAMILY,
                        AccountToolKind::Codex => CODEX_MODEL_FAMILY,
                    }
                    .to_owned(),
                ],
            })
            .collect();
        Some(Arc::new(AccountPool::new_durable(
            &registry,
            accounts,
            Arc::new(SystemAccountPoolClock),
            Arc::clone(&store),
        )?))
    } else {
        None
    };
    let scope = dispatch::repository_scope_handle();
    let scheduler = dispatch::scheduler().runtime_clone();
    let leases = desktop_workers::current()?.leases();
    let launch = RunLaunchConfig::from_host_environment();
    let mut services = if registry.accounts().is_empty() {
        RunServices::new_isolated_no_accounts(
            scope,
            Arc::clone(&store),
            scheduler,
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )?
    } else {
        RunServices::new_isolated(
            scope,
            Arc::clone(&store),
            scheduler,
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )?
    }
    .with_mcp_host(mcp_host)
    .with_bus(bus)
    .with_history_root(app_data_dir.to_path_buf());
    if let Some(pool) = pool {
        let dispatcher = LaneDispatcher::new(
            Arc::clone(&pool),
            registry,
            vec![
                Box::new(SubscriptionLane),
                Box::new(ApiKeyLane::for_account_tools()?),
                Box::new(LocalInferenceLane::new(CodexLocalProvider::Ollama)),
            ],
            app_data_dir.to_path_buf(),
        )?;
        services = services.with_account_pool(pool).with_lane_dispatcher(Arc::new(dispatcher));
    }

    let mut local_check_vm = None;
    if let Some(resource_dir) = resource_dir {
        match MicroVmBundle::locate(resource_dir, app_data_dir).and_then(|bundle| {
            let gateway = ProviderSessionGateway::configured(Arc::clone(&store));
            bundle.runner(store, Arc::new(gateway))
        }) {
            Ok(runner) => {
                services = services.with_micro_vm_runner(Arc::clone(&runner));
                local_check_vm = Some(runner);
            }
            Err(error) => eprintln!("agent run isolation unavailable: {error}"),
        }
    }
    Ok((Arc::new(services), local_check_vm))
}

#[tauri::command]
#[specta::specta]
pub async fn start_agent_run(
    request: AgentRunRequest,
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<AgentRun, IpcError> {
    if request.kind == shared_types::agent_runtime::RunKind::Conflict {
        return Err(IpcError::from(Error::ConflictAgentRefused {
            reason: shared_errors::ConflictAgentRefusal::InvalidBundle,
        }));
    }
    services.submit(request).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_author_artifact(
    run_id: AgentRunId,
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<AuthorArtifact, IpcError> {
    services.get_author_artifact(run_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_run(
    run_id: AgentRunId,
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<AgentRun, IpcError> {
    services.get(run_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_run_detail(
    run_id: AgentRunId,
    after_step_sequence: Option<u64>,
    after_artifact_id: Option<String>,
    limit: u32,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<AgentRunDetail, IpcError> {
    let root = app.path().app_data_dir().map_err(|_| {
        IpcError::from(Error::AgentHistory {
            reason: shared_errors::AgentHistoryRejection::StorageUnavailable,
        })
    })?;
    AgentHistoryService::new(Arc::clone(store.inner()), root)
        .detail(run_id, after_step_sequence, after_artifact_id, limit)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_model_pool_observability(
    run_id: AgentRunId,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<ModelPoolObservability, IpcError> {
    let clock_error = || {
        IpcError::from(Error::AgentHistory {
            reason: shared_errors::AgentHistoryRejection::StorageUnavailable,
        })
    };
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| clock_error())?;
    let now_ms = i64::try_from(elapsed.as_millis()).map_err(|_| clock_error())?;
    store.get_model_pool_observability(run_id, now_ms).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn get_pool_history_retention(
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<PoolHistoryRetentionSettings, IpcError> {
    store.load_pool_history_retention().map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn set_pool_history_retention(
    settings: PoolHistoryRetentionInput,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<PoolHistoryRetentionSettings, IpcError> {
    let applied = store
        .set_pool_history_retention(settings.into_settings().map_err(IpcError::from)?)
        .map_err(IpcError::from)?;
    if let Ok(root) = app.path().app_data_dir()
        && let Err(error) =
            AgentHistoryService::new(Arc::clone(store.inner()), root).sweep_configured_tick().await
    {
        eprintln!("agent history retention sweep unavailable: {error}");
    }
    Ok(applied)
}

#[tauri::command]
#[specta::specta]
pub async fn read_agent_artifact_chunk(
    artifact_id: String,
    offset: u64,
    max_bytes: u32,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<AgentArtifactChunk, IpcError> {
    let root = app.path().app_data_dir().map_err(|_| {
        IpcError::from(Error::AgentHistory {
            reason: shared_errors::AgentHistoryRejection::StorageUnavailable,
        })
    })?;
    AgentHistoryService::new(Arc::clone(store.inner()), root)
        .artifact_chunk(artifact_id, offset, max_bytes)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_model_provider_snapshot(
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<ModelProviderSnapshot, IpcError> {
    let store = Arc::clone(store.inner());
    let profile_root = model_provider_profile_root(&app)?;
    let snapshot = crate::ipc::blocking_ipc({
        let store = Arc::clone(&store);
        let profile_root = profile_root.clone();
        move || gitvane_core::model_providers::snapshot(store, &profile_root)
    })
    .await?;
    probe_availability(store, snapshot).await
}

fn model_provider_profile_root(app: &AppHandle) -> std::result::Result<PathBuf, IpcError> {
    app.path()
        .app_data_dir()
        .map(|directory| directory.join(MODEL_PROVIDER_PROFILE_DIRECTORY))
        .map_err(|error| IpcError::from(Error::Ipc { detail: error.to_string() }))
}

async fn probe_availability(
    store: Arc<store::SqlStore>,
    mut snapshot: ModelProviderSnapshot,
) -> std::result::Result<ModelProviderSnapshot, IpcError> {
    let registry =
        crate::ipc::blocking_ipc(move || store.load_configured_account_registry()).await?;
    let mut probes = Vec::new();
    for (index, account) in snapshot.accounts.iter_mut().enumerate() {
        let profile = registry
            .accounts()
            .iter()
            .find(|profile| profile.id.as_str() == account.id)
            .ok_or_else(|| {
                IpcError::from(Error::AgentRun {
                    reason: shared_errors::AgentRunError::Persistence,
                })
            })?;
        if let shared_types::account_registry::AccountCredentialReference::Endpoint { url } =
            &profile.credential
        {
            account.availability =
                gitvane_core::model_providers::ModelProviderAvailability::Unreachable;
            probes.push((index, url.clone()));
        }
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
                snapshot.accounts[index].availability =
                    gitvane_core::model_providers::ModelProviderAvailability::Ready;
            }
            Some((index, Err(_))) => {
                snapshot.accounts[index].availability =
                    gitvane_core::model_providers::ModelProviderAvailability::Unavailable;
            }
            Some((index, Ok(false))) => {
                snapshot.accounts[index].availability =
                    gitvane_core::model_providers::ModelProviderAvailability::Unreachable;
            }
            None => break,
        }
    }
    snapshot.available_capacity = snapshot
        .accounts
        .iter()
        .filter(|account| {
            account.enabled
                && account.cooling.is_none()
                && matches!(
                    account.availability,
                    gitvane_core::model_providers::ModelProviderAvailability::Ready
                        | gitvane_core::model_providers::ModelProviderAvailability::SignedIn
                )
        })
        .try_fold(0usize, |capacity, account| {
            capacity.checked_add(account.concurrency_cap.saturating_sub(account.running))
        })
        .ok_or_else(|| {
            IpcError::from(Error::AgentRun { reason: shared_errors::AgentRunError::Persistence })
        })?;
    snapshot.cooling_capacity = snapshot
        .accounts
        .iter()
        .filter(|account| {
            account.enabled
                && account.cooling.is_some()
                && matches!(
                    account.availability,
                    gitvane_core::model_providers::ModelProviderAvailability::Ready
                        | gitvane_core::model_providers::ModelProviderAvailability::SignedIn
                )
        })
        .try_fold(0usize, |capacity, account| capacity.checked_add(account.concurrency_cap))
        .ok_or_else(|| {
            IpcError::from(Error::AgentRun { reason: shared_errors::AgentRunError::Persistence })
        })?;
    Ok(snapshot)
}

async fn mutate_model_provider(
    app: AppHandle,
    store: Arc<store::SqlStore>,
    expected_revision: String,
    mutation: store::AccountRegistryMutation,
) -> std::result::Result<ModelProviderSnapshot, IpcError> {
    let profile_root = model_provider_profile_root(&app)?;
    let snapshot = crate::ipc::blocking_ipc({
        let store = Arc::clone(&store);
        let profile_root = profile_root.clone();
        move || {
            gitvane_core::model_providers::mutate(store, &profile_root, expected_revision, mutation)
        }
    })
    .await?;
    probe_availability(store, snapshot).await
}

#[tauri::command]
#[specta::specta]
pub async fn add_model_provider_account(
    profile: AccountProfile,
    expected_revision: String,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<ModelProviderSnapshot, IpcError> {
    mutate_model_provider(
        app,
        Arc::clone(store.inner()),
        expected_revision,
        store::AccountRegistryMutation::Add(profile),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_model_provider_account(
    account_id: String,
    expected_revision: String,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<ModelProviderSnapshot, IpcError> {
    let account = AccountId::try_from(account_id)
        .map_err(|reason| IpcError::from(Error::AccountRegistry { reason }))?;
    mutate_model_provider(
        app,
        Arc::clone(store.inner()),
        expected_revision,
        store::AccountRegistryMutation::Remove(account),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn reorder_model_provider_accounts(
    account_ids: Vec<String>,
    expected_revision: String,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<ModelProviderSnapshot, IpcError> {
    let accounts = account_ids
        .into_iter()
        .map(AccountId::try_from)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|reason| IpcError::from(Error::AccountRegistry { reason }))?;
    mutate_model_provider(
        app,
        Arc::clone(store.inner()),
        expected_revision,
        store::AccountRegistryMutation::Reorder(accounts),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn set_model_provider_account_enabled(
    account_id: String,
    enabled: bool,
    expected_revision: String,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<ModelProviderSnapshot, IpcError> {
    let account = AccountId::try_from(account_id)
        .map_err(|reason| IpcError::from(Error::AccountRegistry { reason }))?;
    mutate_model_provider(
        app,
        Arc::clone(store.inner()),
        expected_revision,
        store::AccountRegistryMutation::SetEnabled { account, enabled },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn set_model_provider_account_concurrency(
    account_id: String,
    concurrency_cap: usize,
    expected_revision: String,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<ModelProviderSnapshot, IpcError> {
    let account = AccountId::try_from(account_id)
        .map_err(|reason| IpcError::from(Error::AccountRegistry { reason }))?;
    mutate_model_provider(
        app,
        Arc::clone(store.inner()),
        expected_revision,
        store::AccountRegistryMutation::SetConcurrency { account, concurrency_cap },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_session_description(
    run_id: AgentRunId,
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<SessionDescription, IpcError> {
    services.get_session_description(run_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_agent_runs(
    repository_path: String,
    cursor: Option<String>,
    limit: u32,
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<AgentRunPage, IpcError> {
    services.list(repository_path, cursor, limit).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_run_replay(
    repository_path: String,
    since_sequence: u64,
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<AgentRunReplay, IpcError> {
    services.replay_events_since(repository_path, since_sequence).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_agent_worktree_owners(
    repository_path: String,
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<AgentWorktreeOwnershipSnapshot, IpcError> {
    services.list_worktree_ownership(repository_path).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_agent_run(
    run_id: AgentRunId,
    expected_revision: u64,
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<AgentRun, IpcError> {
    services.cancel(run_id, expected_revision).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn pause_agent_run(
    run_id: AgentRunId,
    expected_revision: u64,
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<AgentRun, IpcError> {
    services.pause(run_id, expected_revision).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn resume_agent_run(
    run_id: AgentRunId,
    expected_revision: u64,
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<AgentRun, IpcError> {
    services.resume(run_id, expected_revision).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn subscribe_agent_runs(
    repository_path: String,
    since_sequence: u64,
    channel: Channel<AgentRunReplay>,
    services: State<'_, Arc<RunServices>>,
    app: AppHandle,
) -> std::result::Result<(), IpcError> {
    let services = Arc::clone(services.inner());
    let initial = services.replay_events_since(repository_path.clone(), since_sequence).await?;
    tauri::async_runtime::spawn(async move {
        if let Err(error) = stream_events(
            services,
            repository_path,
            since_sequence,
            initial,
            channel,
            AGENT_RUN_SUBSCRIPTION_LIFETIME,
            Some(app),
        )
        .await
        {
            eprintln!("agent run subscription ended: {error}");
        }
    });
    Ok(())
}

pub async fn stream_events(
    services: Arc<RunServices>,
    repository_path: String,
    sequence: u64,
    replay: AgentRunReplay,
    channel: Channel<AgentRunReplay>,
    lifetime: Duration,
    app: Option<AppHandle>,
) -> Result<()> {
    match tokio::time::timeout(
        lifetime,
        poll_events(services, repository_path, sequence, replay, channel, app),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => Ok(()),
    }
}

async fn poll_events(
    services: Arc<RunServices>,
    repository_path: String,
    mut sequence: u64,
    mut replay: AgentRunReplay,
    channel: Channel<AgentRunReplay>,
    app: Option<AppHandle>,
) -> Result<()> {
    let mut interval = tokio::time::interval(AGENT_RUN_POLL_INTERVAL);
    loop {
        if replay.events.is_empty() {
            interval.tick().await;
            replay = services.replay_events_since(repository_path.clone(), sequence).await?;
            continue;
        }
        if let Some(app) = &app {
            AgentRunLifecycleEvent {
                repository_path: repository_path.clone(),
                replay: replay.clone(),
            }
            .emit(app)
            .map_err(|_| Error::Ipc { detail: AGENT_RUN_EVENT_UNAVAILABLE.to_owned() })?;
        }
        channel
            .send(replay.clone())
            .map_err(|_| Error::Ipc { detail: AGENT_RUN_CHANNEL_UNAVAILABLE.to_owned() })?;
        sequence = replay.next_sequence;
        replay = services.replay_events_since(repository_path.clone(), sequence).await?;
    }
}
