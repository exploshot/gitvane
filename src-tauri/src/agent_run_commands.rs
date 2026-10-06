use crate::desktop_workers;
use crate::error::IpcError;
use crate::ipc::dispatch;
use agents::microvm::session::MicroVmRunner;
use agents::{AccountPool, ModelAccount, SystemAccountPoolClock};
use gitvane_core::agent_run_egress::ProviderSessionGateway;
use shared_errors::{Error, Result};
use shared_types::account_registry::{AccountId, AccountProfile, AccountToolKind};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunPage, AgentRunReplay, AgentRunRequest,
    AgentWorktreeOwnershipSnapshot,
};
use shared_types::microvm::SessionDescription;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use tauri_specta::Event;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};

const AGENT_RUN_POLL_INTERVAL: Duration = Duration::from_millis(500);
const AGENT_RUN_SUBSCRIPTION_LIFETIME: Duration = Duration::from_secs(30);
const AGENT_RUN_CHANNEL_UNAVAILABLE: &str = "agent run channel is unavailable";
const AGENT_RUN_EVENT_UNAVAILABLE: &str = "agent run event is unavailable";
const CLAUDE_MODEL_FAMILY: &str = "claude";
const CODEX_MODEL_FAMILY: &str = "codex";
const MODEL_PROVIDER_PROFILE_DIRECTORY: &str = "model-provider-profiles";
const MODEL_PROVIDER_PROBE_CONCURRENCY: usize = 8;
const MODEL_PROVIDER_SNAPSHOT_DEADLINE: Duration = Duration::from_secs(4);

enum AvailabilityProbe {
    Endpoint(String),
    Subscription { tool: AccountToolKind, root: PathBuf, profile: PathBuf, executable: PathBuf },
}

#[derive(Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunLifecycleEvent {
    pub repository_path: String,
    pub replay: AgentRunReplay,
}

pub fn initialize(
    store: Arc<store::SqlStore>,
    app_data_dir: &std::path::Path,
    resource_dir: Option<&std::path::Path>,
) -> Result<(Arc<RunServices>, Option<Arc<MicroVmRunner>>)> {
    let registry = store.load_configured_account_registry()?;
    if !registry.accounts().is_empty() {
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
        AccountPool::new_durable(
            &registry,
            accounts,
            Arc::new(SystemAccountPoolClock),
            Arc::clone(&store),
        )?;
    }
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
    };
    let mut local_check_vm = None;
    if let Some(resource_dir) = resource_dir {
        match MicroVmBundle::locate(resource_dir, app_data_dir)
            .and_then(|bundle| bundle.runner(store, Arc::new(ProviderSessionGateway::new())))
        {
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
    services.submit(request).await.map_err(IpcError::from)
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
pub async fn get_model_provider_snapshot(
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<workspace_runtime::model_providers::ModelProviderSnapshot, IpcError> {
    let store = Arc::clone(store.inner());
    let profile_root = model_provider_profile_root(&app)?;
    let snapshot = crate::ipc::blocking_ipc({
        let store = Arc::clone(&store);
        let profile_root = profile_root.clone();
        move || workspace_runtime::model_providers::snapshot(store, &profile_root)
    })
    .await?;
    probe_availability(store, profile_root, snapshot).await
}

fn model_provider_profile_root(app: &AppHandle) -> std::result::Result<PathBuf, IpcError> {
    app.path()
        .app_data_dir()
        .map(|directory| directory.join(MODEL_PROVIDER_PROFILE_DIRECTORY))
        .map_err(|error| IpcError::from(Error::Ipc { detail: error.to_string() }))
}

async fn probe_availability(
    store: Arc<store::SqlStore>,
    profile_root: PathBuf,
    mut snapshot: workspace_runtime::model_providers::ModelProviderSnapshot,
) -> std::result::Result<workspace_runtime::model_providers::ModelProviderSnapshot, IpcError> {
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
                workspace_runtime::model_providers::ModelProviderAvailability::Unreachable;
            probes.push((index, AvailabilityProbe::Endpoint(url.clone())));
        } else if matches!(
            &profile.credential,
            shared_types::account_registry::AccountCredentialReference::SubscriptionProfile
        ) {
            let executable = match agents::resolve_vendor_cli(profile.tool) {
                Ok(executable) => executable,
                Err(_) => {
                    account.availability =
                        workspace_runtime::model_providers::ModelProviderAvailability::Unavailable;
                    account.login_command = None;
                    continue;
                }
            };
            account.availability =
                workspace_runtime::model_providers::ModelProviderAvailability::Unavailable;
            let profile_path = profile_root.join(profile.directory_name());
            let login_command = providers::model_provider_status::terminal_login_command(
                profile.tool,
                &profile_path,
                &executable,
            );
            let Ok(login_command) = login_command else {
                account.availability =
                    workspace_runtime::model_providers::ModelProviderAvailability::Unavailable;
                account.login_command = None;
                continue;
            };
            account.login_command = Some(login_command);
            probes.push((
                index,
                AvailabilityProbe::Subscription {
                    tool: profile.tool,
                    root: profile_root.clone(),
                    profile: profile_path,
                    executable,
                },
            ));
        }
    }
    let deadline = tokio::time::Instant::now() + MODEL_PROVIDER_SNAPSHOT_DEADLINE;
    let mut tasks = tokio::task::JoinSet::new();
    let mut pending = probes.into_iter();
    loop {
        while tasks.len() < MODEL_PROVIDER_PROBE_CONCURRENCY {
            let Some((index, probe)) = pending.next() else { break };
            tasks.spawn(async move {
                let ready = match probe {
                    AvailabilityProbe::Endpoint(url) => {
                        Ok(providers::model_provider_status::endpoint_reachable(&url).await)
                    }
                    AvailabilityProbe::Subscription { tool, root, profile, executable } => {
                        agents::vendor_auth_probe(tool, &root, &profile, &executable).await
                    }
                };
                (index, ready)
            });
        }
        match providers::model_provider_status::next_probe_result(&mut tasks, deadline).await? {
            Some((index, Ok(true))) => {
                snapshot.accounts[index].availability =
                    workspace_runtime::model_providers::ModelProviderAvailability::Ready;
            }
            Some((index, Err(_))) => {
                snapshot.accounts[index].availability =
                    workspace_runtime::model_providers::ModelProviderAvailability::Unavailable;
            }
            Some((index, Ok(false))) => {
                snapshot.accounts[index].availability = workspace_runtime::model_providers::ModelProviderAvailability::LoginRequiredInTerminal;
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
                    workspace_runtime::model_providers::ModelProviderAvailability::Ready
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
                    workspace_runtime::model_providers::ModelProviderAvailability::Ready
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
) -> std::result::Result<workspace_runtime::model_providers::ModelProviderSnapshot, IpcError> {
    let profile_root = model_provider_profile_root(&app)?;
    let snapshot = crate::ipc::blocking_ipc({
        let store = Arc::clone(&store);
        let profile_root = profile_root.clone();
        move || {
            workspace_runtime::model_providers::mutate(
                store,
                &profile_root,
                expected_revision,
                mutation,
            )
        }
    })
    .await?;
    probe_availability(store, profile_root, snapshot).await
}

#[tauri::command]
#[specta::specta]
pub async fn add_model_provider_account(
    profile: AccountProfile,
    expected_revision: String,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<workspace_runtime::model_providers::ModelProviderSnapshot, IpcError> {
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
) -> std::result::Result<workspace_runtime::model_providers::ModelProviderSnapshot, IpcError> {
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
) -> std::result::Result<workspace_runtime::model_providers::ModelProviderSnapshot, IpcError> {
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
) -> std::result::Result<workspace_runtime::model_providers::ModelProviderSnapshot, IpcError> {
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
) -> std::result::Result<workspace_runtime::model_providers::ModelProviderSnapshot, IpcError> {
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
