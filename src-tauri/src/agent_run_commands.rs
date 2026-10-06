use crate::desktop_workers;
use crate::error::IpcError;
use crate::ipc::dispatch;
use agents::microvm::session::MicroVmRunner;
use gitvane_core::agent_run_egress::ProviderSessionGateway;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunPage, AgentRunReplay, AgentRunRequest,
    AgentWorktreeOwnershipSnapshot,
};
use shared_types::microvm::SessionDescription;
use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tauri_specta::Event;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost, RunServices};

const AGENT_RUN_POLL_INTERVAL: Duration = Duration::from_millis(500);
const AGENT_RUN_SUBSCRIPTION_LIFETIME: Duration = Duration::from_secs(30);
const AGENT_RUN_CHANNEL_UNAVAILABLE: &str = "agent run channel is unavailable";
const AGENT_RUN_EVENT_UNAVAILABLE: &str = "agent run event is unavailable";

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
    mcp_host: Arc<dyn RunMcpHost>,
) -> Result<(Arc<RunServices>, Option<Arc<MicroVmRunner>>)> {
    let mut services = RunServices::new_isolated(
        dispatch::repository_scope_handle(),
        Arc::clone(&store),
        dispatch::scheduler().runtime_clone(),
        desktop_workers::current()?.leases(),
        DEFAULT_RUN_CAPACITY,
        RunLaunchConfig::from_host_environment(),
    )?
    .with_mcp_host(mcp_host);
    let mut local_check_vm = None;
    if let Some(resource_dir) = resource_dir {
        match MicroVmBundle::locate(resource_dir, app_data_dir).and_then(|bundle| {
            let profiles = store::list_provider_profiles(&store)?;
            if !profiles.unavailable.is_empty() {
                return Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Egress,
                    reason: MicroVmRefusal::EgressDenied,
                });
            }
            let gateway = ProviderSessionGateway::configured(&profiles.profiles)?;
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
