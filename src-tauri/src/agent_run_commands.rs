use crate::desktop_workers;
use crate::error::IpcError;
use crate::ipc::dispatch;
use crate::ipc::dispatch::{GitOperationKind, run_repository_workdir_operation};
use agents::microvm::session::MicroVmRunner;
use gitvane_core::model_providers::{ModelProviderLoginStatus, ModelProviderSnapshot};
use shared_errors::{AgentRunError, MicroVmRefusal};
use shared_errors::{Error, Result};
use shared_types::AgentSettingsStatus;
use shared_types::account_registry::{AccountId, AccountProfile, AccountToolKind};
use shared_types::agent_history::{
    AgentArtifactChunk, AgentRunDetail, PoolHistoryRetentionOutcome, PoolHistoryRetentionSettings,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunPage, AgentRunReplay, AgentRunRequest,
    AgentWorktreeOwnershipSnapshot, IsolationClass,
};
use shared_types::microvm::SessionDescription;
use shared_types::model_pool_history::ModelPoolObservability;
use shared_types::repository_insights::RepositoryAgentRunStatsOutcome;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use tauri_specta::Event;
use workspace_runtime::agent_author::{AuthorArtifact, AuthorPublishOutcome, publish_author_run};
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_history::AgentHistoryService;
use workspace_runtime::agent_runs::{RunMcpHost, RunServices};

const AGENT_RUN_POLL_INTERVAL: Duration = Duration::from_millis(500);
const AGENT_RUN_SUBSCRIPTION_LIFETIME: Duration = Duration::from_secs(30);
const AGENT_RUN_CHANNEL_UNAVAILABLE: &str = "agent run channel is unavailable";
const AGENT_RUN_EVENT_UNAVAILABLE: &str = "agent run event is unavailable";
const AUTHOR_REPOSITORY_PATH_INVALID: &str = "author repository path is not UTF-8";
pub const AGENT_HISTORY_RETENTION_TASK_LABEL: &str = "agent history retention";
const CODEX_PROGRAM: &str = "codex";
const CLAUDE_PROGRAM: &str = "claude";
const PATH_ENVIRONMENT: &str = "PATH";
const EXECUTABLE_BITS: u32 = 0o111;

#[derive(Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentEnvironmentStatus {
    configured: bool,
    snapshot_key: Option<String>,
    cached: bool,
    entries: usize,
    bytes: u64,
    budget_bytes: u64,
}

fn current_agent_host_approval(
    repository: &Path,
    approval_store: &store::SqlStore,
    expected_digest: Option<&str>,
) -> Result<workspace_runtime::agent_environment::AgentHostApprovalStatus> {
    let repository_path = repository
        .to_str()
        .ok_or(Error::AgentRun { reason: AgentRunError::EnvironmentRepositoryUnavailable })?;
    let revision = git_engine::get_repository_status(repository_path)?
        .head_sha
        .ok_or(Error::AgentRun { reason: AgentRunError::EnvironmentRepositoryUnavailable })?;
    let repository_id =
        workspace_runtime::repository_scope::repository_identity_from_directory(repository)?;
    let data_dir = workspace_runtime::app_data::app_data_dir()?;
    match expected_digest {
        Some(digest) => workspace_runtime::agent_environment::approve_agent_host_set(
            repository_path,
            &revision,
            repository_id.as_str(),
            &data_dir,
            approval_store,
            digest,
        ),
        None => workspace_runtime::agent_environment::agent_host_approval_status(
            repository_path,
            &revision,
            repository_id.as_str(),
            &data_dir,
            approval_store,
        ),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_egress_host_approval(
    repo_path: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<workspace_runtime::agent_environment::AgentHostApprovalStatus, IpcError> {
    let store = Arc::clone(store.inner());
    run_repository_workdir_operation(repo_path, GitOperationKind::Read, move |repository| {
        current_agent_host_approval(&repository, store.as_ref(), None)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn approve_agent_egress_hosts(
    repo_path: String,
    expected_digest: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<workspace_runtime::agent_environment::AgentHostApprovalStatus, IpcError> {
    let store = Arc::clone(store.inner());
    run_repository_workdir_operation(repo_path, GitOperationKind::Read, move |repository| {
        current_agent_host_approval(&repository, store.as_ref(), Some(&expected_digest))
    })
    .await
}

fn environment_plan(
    repository: &Path,
    revision: &str,
    data_dir: &Path,
) -> Result<Option<workspace_runtime::agent_environment::AgentEnvironmentPlan>> {
    let repository_path = repository.to_str().ok_or(Error::AgentRun {
        reason: shared_errors::AgentRunError::EnvironmentRepositoryUnavailable,
    })?;
    let repository_id =
        workspace_runtime::repository_scope::repository_identity_from_directory(repository)?;
    workspace_runtime::agent_environment::runtime_environment_plan(
        repository_path,
        revision,
        repository_id.as_str(),
        data_dir,
    )
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_environment_status(
    repo_path: String,
) -> std::result::Result<AgentEnvironmentStatus, IpcError> {
    run_repository_workdir_operation(repo_path, GitOperationKind::Read, |repository| {
        let repository_path = repository.to_str().ok_or(Error::AgentRun {
            reason: shared_errors::AgentRunError::EnvironmentRepositoryUnavailable,
        })?;
        let status = git_engine::get_repository_status(repository_path)?;
        let revision = status.head_sha.ok_or(Error::AgentRun {
            reason: shared_errors::AgentRunError::EnvironmentRepositoryUnavailable,
        })?;
        let data_dir = workspace_runtime::app_data::app_data_dir()?;
        let cache = store::AgentEnvironmentCache::open(&data_dir)?;
        let plan = environment_plan(&repository, &revision, &data_dir)?;
        let cached = match plan.as_ref() {
            Some(plan) => cache.contains(&plan.snapshot_key)?,
            None => false,
        };
        let status = cache.status()?;
        Ok(AgentEnvironmentStatus {
            configured: plan.is_some(),
            snapshot_key: plan.map(|plan| plan.snapshot_key),
            cached,
            entries: status.entries,
            bytes: status.bytes,
            budget_bytes: status.budget_bytes,
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn rebuild_agent_environment(repo_path: String) -> std::result::Result<String, IpcError> {
    run_repository_workdir_operation(repo_path, GitOperationKind::Read, |repository| {
        let repository_path = repository.to_str().ok_or(Error::AgentRun {
            reason: shared_errors::AgentRunError::EnvironmentRepositoryUnavailable,
        })?;
        let status = git_engine::get_repository_status(repository_path)?;
        let revision = status.head_sha.ok_or(Error::AgentRun {
            reason: shared_errors::AgentRunError::EnvironmentRepositoryUnavailable,
        })?;
        let data_dir = workspace_runtime::app_data::app_data_dir()?;
        let plan = environment_plan(&repository, &revision, &data_dir)?.ok_or(Error::AgentRun {
            reason: shared_errors::AgentRunError::EnvironmentConfigurationInvalid,
        })?;
        let cache = store::AgentEnvironmentCache::open(&data_dir)?;
        cache.rebuild(&plan.snapshot_key)?;
        Ok(plan.snapshot_key)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub fn prune_agent_environments() -> std::result::Result<usize, IpcError> {
    let cache = store::AgentEnvironmentCache::open(
        &workspace_runtime::app_data::app_data_dir().map_err(IpcError::from)?,
    )
    .map_err(IpcError::from)?;
    cache.prune().map_err(IpcError::from)
}

fn cli_installed(program: &str) -> bool {
    std::env::var_os(PATH_ENVIRONMENT).is_some_and(|paths| {
        std::env::split_paths(&paths).any(|directory| {
            std::fs::metadata(directory.join(program)).is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & EXECUTABLE_BITS != 0
            })
        })
    })
}

#[tauri::command]
#[specta::specta]
pub async fn get_agent_settings_status(
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<AgentSettingsStatus, IpcError> {
    let effective_backend = match services.effective_isolation() {
        Ok(backend) => Some(backend),
        Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } }) => None,
        Err(error) => return Err(IpcError::from(error)),
    };
    let fallback_reason = if effective_backend != Some(IsolationClass::MicroVm) {
        Some(match agents::microvm::session::native_virtualization_available() {
            Err(Error::MicroVmRefused { reason, .. }) => reason,
            Err(error) => return Err(IpcError::from(error)),
            Ok(()) => MicroVmRefusal::GuestLayerUnavailable,
        })
    } else {
        None
    };
    Ok(AgentSettingsStatus {
        codex_installed: cli_installed(CODEX_PROGRAM),
        claude_code_installed: cli_installed(CLAUDE_PROGRAM),
        effective_backend,
        fallback_reason,
        mcp_endpoint_enabled: false,
        mcp_endpoint_address: None,
    })
}

async fn require_granted_run(
    store: &store::SqlStore,
    run_id: AgentRunId,
) -> std::result::Result<(), IpcError> {
    let record = store.get_agent_run(run_id).await.map_err(IpcError::from)?;
    dispatch::repository_scope()
        .require_granted_common_directory(Path::new(&record.run.repository_id))
        .map_err(IpcError::from)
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
    mcp_host: Arc<dyn RunMcpHost>,
    bus: BusService,
) -> Result<(Arc<RunServices>, Option<Arc<MicroVmRunner>>)> {
    let scope = dispatch::repository_scope_handle();
    let scheduler = dispatch::scheduler()?.runtime_clone();
    let leases = desktop_workers::current()?.leases();
    gitvane_core::agent_run_setup::initialize_run_services(
        store,
        app_data_dir,
        Ok(resource_dir.map(std::path::Path::to_path_buf)),
        scope,
        scheduler,
        leases,
        gitvane_core::agent_run_setup::RunServiceIntegrations { mcp_host, bus: Some(bus) },
    )
}

#[tauri::command]
#[specta::specta]
pub async fn start_agent_run(
    mut request: AgentRunRequest,
    services: State<'_, Arc<RunServices>>,
) -> std::result::Result<AgentRun, IpcError> {
    if request.kind == shared_types::agent_runtime::RunKind::Author {
        request.required_isolation = services.effective_isolation().map_err(IpcError::from)?;
    }
    gitvane_core::agent_run_setup::submit_agent_run(services.inner(), request)
        .await
        .map_err(IpcError::from)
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
pub async fn publish_agent_author(
    run_id: AgentRunId,
    repository_path: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<AuthorPublishOutcome, IpcError> {
    let record = store.get_agent_run(run_id).await.map_err(IpcError::from)?;
    let sql = Arc::clone(store.inner());
    dispatch::run_custom_repository_mutation(repository_path, move |path, checkpoint| {
        checkpoint()?;
        let path = path.to_str().ok_or_else(|| Error::Validation {
            reason: AUTHOR_REPOSITORY_PATH_INVALID.to_owned(),
        })?;
        gitvane_core::stack_journal::block_on(publish_author_run(
            path,
            &record,
            sql.as_ref(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        ))
    })
    .await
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
    _app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<AgentRunDetail, IpcError> {
    require_granted_run(store.inner(), run_id).await?;
    let root = workspace_runtime::app_data::app_data_dir().map_err(|_| {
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
    require_granted_run(store.inner(), run_id).await?;
    gitvane_core::model_providers::pool_observability(Arc::clone(store.inner()), run_id)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn get_pool_history_retention(
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<PoolHistoryRetentionOutcome, IpcError> {
    store.load_pool_history_retention_outcome().map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn set_pool_history_retention(
    settings: PoolHistoryRetentionSettings,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<PoolHistoryRetentionOutcome, IpcError> {
    let settings = store::validate_pool_history_retention(settings).map_err(IpcError::from)?;
    let root = app.path().app_data_dir().map_err(|_| Error::AgentHistory {
        reason: shared_errors::AgentHistoryRejection::StorageUnavailable,
    });
    workspace_runtime::agent_history::configure_pool_history_retention(
        Arc::clone(store.inner()),
        root,
        settings,
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn read_agent_artifact_chunk(
    artifact_id: String,
    offset: u64,
    max_bytes: u32,
    _app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<AgentArtifactChunk, IpcError> {
    let run_id = store.agent_artifact_run_id(artifact_id.clone()).await.map_err(IpcError::from)?;
    require_granted_run(store.inner(), run_id).await?;
    let root = workspace_runtime::app_data::app_data_dir().map_err(|_| {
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
    gitvane_core::model_providers::snapshot_with_probe(store, &profile_root)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn begin_model_provider_login(
    tool: AccountToolKind,
    account_id: Option<String>,
    app: AppHandle,
    store: State<'_, Arc<store::SqlStore>>,
) -> std::result::Result<ModelProviderLoginStatus, IpcError> {
    let root = model_provider_profile_root(&app)?;
    gitvane_core::model_providers::begin_login(Arc::clone(store.inner()), &root, tool, account_id)
        .await
        .map_err(IpcError::from)
}
#[tauri::command]
#[specta::specta]
pub fn poll_model_provider_login(
    account_id: String,
) -> std::result::Result<ModelProviderLoginStatus, IpcError> {
    gitvane_core::model_providers::poll_login(&account_id).map_err(IpcError::from)
}
#[tauri::command]
#[specta::specta]
pub fn cancel_model_provider_login(
    account_id: String,
) -> std::result::Result<ModelProviderLoginStatus, IpcError> {
    gitvane_core::model_providers::cancel_login(&account_id).map_err(IpcError::from)
}

fn model_provider_profile_root(app: &AppHandle) -> std::result::Result<PathBuf, IpcError> {
    app.path()
        .app_data_dir()
        .map(|directory| gitvane_core::model_providers::model_provider_profile_root(&directory))
        .map_err(|error| IpcError::from(Error::Ipc { detail: error.to_string() }))
}

async fn mutate_model_provider(
    app: AppHandle,
    store: Arc<store::SqlStore>,
    expected_revision: String,
    mutation: store::AccountRegistryMutation,
) -> std::result::Result<ModelProviderSnapshot, IpcError> {
    let profile_root = model_provider_profile_root(&app)?;
    gitvane_core::model_providers::mutate_with_probe(
        store,
        &profile_root,
        expected_revision,
        mutation,
    )
    .await
    .map_err(IpcError::from)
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
pub async fn rename_model_provider_account(
    account_id: String,
    label: String,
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
        store::AccountRegistryMutation::Rename { account, label },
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
pub async fn get_agent_run_stats(
    repository_path: String,
    services: State<'_, Arc<RunServices>>,
    cache: State<'_, Arc<store::StoreHandle>>,
) -> std::result::Result<RepositoryAgentRunStatsOutcome, IpcError> {
    crate::ipc::dispatch::repository_scope()
        .require_granted_repository_path(std::path::Path::new(&repository_path))?;
    let outcome = workspace_runtime::agent_stats::repository_agent_run_stats(
        services.inner(),
        repository_path,
    )
    .await
    .map_err(IpcError::from);
    let outcome = classify_agent_run_stats(outcome)?;
    if let RepositoryAgentRunStatsOutcome::Ready(stats) = &outcome {
        match store::get_agent_run_stats_cache(cache.inner().as_ref(), &stats.repository_id) {
            Ok(Some(cached)) if &cached == stats => {
                return Ok(RepositoryAgentRunStatsOutcome::Ready(cached));
            }
            Ok(_) => {}
            Err(error) => eprintln!("agent run stats cache read unavailable: {error}"),
        }
        if let Err(error) = store::put_agent_run_stats_cache(cache.inner().as_ref(), stats) {
            eprintln!("agent run stats cache unavailable: {error}");
        }
    }
    Ok(outcome)
}

pub fn classify_agent_run_stats(
    result: std::result::Result<RepositoryAgentRunStatsOutcome, IpcError>,
) -> std::result::Result<RepositoryAgentRunStatsOutcome, IpcError> {
    match result {
        Ok(outcome) => Ok(outcome),
        Err(error) => match crate::repository_insights_commands::insight_loss(&error) {
            Some(_) => Ok(RepositoryAgentRunStatsOutcome::RepositoryUnavailable),
            None => Err(error),
        },
    }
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
