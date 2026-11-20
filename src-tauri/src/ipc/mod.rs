use std::sync::Arc;
use workspace_runtime::jobs::JobLane;
use workspace_runtime::mutations::{MutationOperation, WorktreePlacement};
use workspace_runtime::transport::TransportOperation;

pub mod dispatch;
pub mod feedback;
pub mod history_purge;

use dispatch::{
    GitOperationKind, run_git_operation, run_repository_mutation, run_repository_operation,
    run_repository_read, run_repository_read_in_lane, run_repository_transport,
};
use shared_types::remote_consent::ResourceBundleStatus;
use shared_types::repository_insights::{ActivityQuery, OwnershipGaps, RepositoryActivity};
use shared_types::repository_settings::RepositorySettingsOperation;
use shared_types::{
    AgentWorktreeLease, AppSettings, ApplicationIdentity, BranchCreateRequest, BranchDeleteRequest,
    BranchRef, BranchRenameRequest, BranchUpstreamRequest, CheckoutOutcome, CheckoutRequest,
    CherryPickOutcome, CommitGraph, CommitIdentity, CommitOutcome, CommitRange, CommitRequest,
    ConflictResolution, DeleteRemoteBranchOutcome, DeleteRemoteBranchRequest, DestructiveOperation,
    DiffContextRequest, DiffFile, DiffFileStats, DiffFileSummary, DiffLine, DiffTarget,
    FetchOutcome, FetchRequest, FileBlame, FileHistoryEntry, GraphDateMap, GraphDateMapOutcome,
    GraphDateSelection, GraphDateSelectionOutcome, GraphHeatMetric, GraphHeatRange,
    GraphHeatRangeOutcome, GraphInsightUnavailableReason, GraphPage, GraphPageRequest,
    GraphRefsPage, GraphRefsPageRequest, GraphSeedFilter, HistoryEdit, HistoryIndexStatus,
    HistorySearchOutcome, HistorySearchRequest, HunkSelection, ImageBlobRead, JobCancelRequest,
    JobId, JobProgress, MergeConflict, OperationConsequence, PatchApplyOutcome, PatchApplyRequest,
    PullOutcome, PullRequest, PushOutcome, PushRefspecRequest, PushRequest, RebaseAvailability,
    RebaseExecution, RebasePause, RebasePlan, RebaseRecovery, RebaseRecoveryListing, RemoteEntry,
    RepositoryCommandOptions, RepositoryEndpoint, RepositorySettings, RepositoryStatus,
    ResetRequest, RevertRequest, StashApplyRequest, StashDropRequest, StashEntry, StashListing,
    StashPopRequest, StashSaveRequest, StoreIdentity, SubmoduleInspection, SubmoduleListing,
    SubtreeAddRequest, SubtreeEntry, SubtreeListing, SubtreePullRequest, TagCreateOutcome,
    TagCreateRequest, WorkingFileRead, WorkingFileSave, WorkingFileSaveRequest, WorkspaceSession,
    Worktree, WorktreeLockRequest, WorktreePruneResult, WorktreeRemoveWithBranchRequest,
    WorktreeState, WorktreeStateRead,
};
use shared_types::{MessageInsights, MessageUnavailableReason};
use tauri::State;
use tauri_plugin_dialog::DialogExt;
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::reads::{ReadOperation, ReadServices};

use crate::error::{IpcError, IpcErrorCode};
use crate::remote_connections::RemoteWindowRegistry;
use crate::remote_connections::routing::{self as remote_routing, RemoteRoute};
use crate::remote_connections::service::RemoteConnectionService;
use crate::remote_connections::workers::{RemoteWorkerLaunch, RemoteWorkerProfile};
use crate::repository_insights_commands::{InsightLoss, insight_loss, insight_refusal};
use crate::repository_watch::{
    RepositoryWatchRequest, RepositoryWatchService, RepositoryWatchSubscription,
};

const APPLICATION_NAME: &str = "GitVane";
const OPEN_WORKDIR_FILE_JOB: &str = "open-workdir-file";
const REVEAL_WORKDIR_FILE_JOB: &str = "reveal-workdir-file";
const REPOSITORY_PICKER_TITLE: &str = "Open repository";
const CLONE_DESTINATION_PICKER_TITLE: &str = "Choose clone parent folder";
const REPOSITORY_PICKER_CHANNEL_CLOSED: &str = "the directory chooser closed without a result";
const REPOSITORY_PICKER_REPLY_AFTER_CANCELLATION: &str =
    "repository picker reply arrived after command cancellation";
const REPOSITORY_SELECTION_NOT_A_PATH: &str =
    "the directory chooser returned a location that is not a filesystem path";

pub fn record_repository_scope(
    store: &store::SqlStore,
    identity: shared_types::RepositoryIdentity,
    canonical: &std::path::Path,
) -> shared_errors::Result<()> {
    workspace_runtime::operational_repository::record_repository_grant(
        store,
        dispatch::repository_scope(),
        identity,
        canonical,
    )
}

const BLOCKING_IPC_TASK_FAILED: &str = "blocking IPC task failed";
const OWNERSHIP_GAPS_UNAVAILABLE_PREFIX: &str = "ownership insights unavailable: ";

pub async fn blocking_ipc<T: Send + 'static>(
    work: impl FnOnce() -> shared_errors::Result<T> + Send + 'static,
) -> Result<T, IpcError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| shared_errors::Error::Ipc { detail: BLOCKING_IPC_TASK_FAILED.to_owned() })?
        .map_err(IpcError::from)
}
const WATCH_OWNER_UNAVAILABLE: &str = "repository watcher owner could not be established";
const GRANT_RECOVERY_PREFIX: &str = "authorized repository record skipped";
const STACK_RECOVERY_GRANT_SKIPPED_PREFIX: &str = "stack recovery grant skipped";
const STACK_RECOVERY_REPOSITORY_FAILED_PREFIX: &str = "stack recovery repository failed";

pub fn validate_merge_conflict_request(resolutions: &[ConflictResolution]) -> Result<(), IpcError> {
    git_engine::validate_conflict_resolutions(resolutions).map_err(IpcError::from)
}

pub fn validate_worktree_states_request(paths: &[String]) -> Result<(), IpcError> {
    git_engine::validate_worktree_state_paths(paths).map_err(IpcError::from)
}

pub(crate) fn route<'a>(
    window: &'a tauri::Window,
    remote: &State<'a, RemoteConnectionService>,
    windows: &State<'a, RemoteWindowRegistry>,
) -> Option<RemoteRoute<'a>> {
    Some(RemoteRoute::new(window, remote.inner(), windows.inner()))
}

#[derive(serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CommitGraphReadRequest {
    pub seed_filter: Option<GraphSeedFilter>,
    pub pinned_sha: Option<String>,
    pub lane: JobLane,
}

#[derive(serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphDateSelectionRequest {
    pub snapshot: String,
    pub from_timestamp: i64,
    pub to_timestamp: i64,
}

#[derive(serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphHeatRangeRequest {
    pub snapshot: String,
    pub start: u64,
    pub count: u32,
    pub metric: GraphHeatMetric,
}

#[derive(serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CommitRangeReadRequest {
    pub snapshot: String,
    pub start: u64,
    pub count: u32,
    pub pinned_sha: Option<String>,
}

#[tauri::command]
#[specta::specta]
pub async fn get_commit_graph(
    repo_path: String,
    request: CommitGraphReadRequest,
    graph_cache: State<'_, Arc<crate::graph_cache::GraphCacheService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CommitGraph, IpcError> {
    let CommitGraphReadRequest { seed_filter, pinned_sha, lane } = request;
    workspace_runtime::graph_layout::validate_pinned_sha(pinned_sha.as_deref())?;
    run_repository_read_in_lane(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::CommitGraph { seed_filter },
        ReadServices {
            graph_cache: Some(Arc::clone(graph_cache.inner())),
            graph_pages: None,
            history_index: None,
        },
        None,
        lane,
    )
    .await?
    .into_commit_graph()
    .map(|nodes| workspace_runtime::graph_layout::commit_graph(nodes, pinned_sha.as_deref()))
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_branches(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<BranchRef>, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::Branches {},
        ReadServices::default(),
        None,
    )
    .await?
    .into_branches()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_changelog(
    repo_path: String,
    from_ref: String,
    to_ref: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<workspace_runtime::changelog::ChangelogReport, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::Changelog { from_ref, to_ref },
        ReadServices::default(),
        None,
    )
    .await?
    .into_changelog()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn checkout_branch(
    repo_path: String,
    request: CheckoutRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CheckoutOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::Checkout { request },
        None,
    )
    .await?
    .into_checkout_branch()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn checkout_commit(
    repo_path: String,
    commit_oid: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CheckoutOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::CheckoutCommit { commit_oid },
        None,
    )
    .await?
    .into_checkout_commit()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_repository_status(
    repo_path: String,
    job: Option<JobId>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<RepositoryStatus, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::Status {},
        ReadServices::default(),
        job,
    )
    .await?
    .into_status()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_repository_settings(repo_path: String) -> Result<RepositorySettings, IpcError> {
    let store = store::open_peer_sql_store(&workspace_runtime::data_dir::app_data_dir()?)
        .map_err(IpcError::from)?;
    dispatch::run_repository_identity_operation(repo_path, GitOperationKind::Read, move |common| {
        workspace_runtime::repository_settings::read(&store, &common)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn set_repository_settings(
    repo_path: String,
    structural_merge_enabled: bool,
) -> Result<RepositorySettings, IpcError> {
    let store = store::open_peer_sql_store(&workspace_runtime::data_dir::app_data_dir()?)
        .map_err(IpcError::from)?;
    dispatch::run_custom_repository_identity_mutation(repo_path, move |_, common, checkpoint| {
        checkpoint()?;
        workspace_runtime::repository_settings::execute(
            &store,
            &common,
            RepositorySettingsOperation::SetStructuralMergeEnabled(structural_merge_enabled),
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn set_os_sandbox_agents_enabled(
    repo_path: String,
    enabled: bool,
) -> Result<RepositorySettings, IpcError> {
    let store = store::open_peer_sql_store(&workspace_runtime::data_dir::app_data_dir()?)
        .map_err(IpcError::from)?;
    dispatch::run_custom_repository_identity_mutation(repo_path, move |_, common, checkpoint| {
        checkpoint()?;
        workspace_runtime::repository_settings::execute(
            &store,
            &common,
            RepositorySettingsOperation::SetOsSandboxAgentsEnabled(enabled),
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_repository_command_options(
    repo_path: String,
) -> Result<RepositoryCommandOptions, IpcError> {
    let store = store::open_peer_sql_store(&workspace_runtime::data_dir::app_data_dir()?)
        .map_err(IpcError::from)?;
    dispatch::run_repository_identity_operation(repo_path, GitOperationKind::Read, move |common| {
        workspace_runtime::repository_command_options::read(&store, &common)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn set_repository_command_options(
    repo_path: String,
    options: RepositoryCommandOptions,
) -> Result<RepositoryCommandOptions, IpcError> {
    let store = store::open_peer_sql_store(&workspace_runtime::data_dir::app_data_dir()?)
        .map_err(IpcError::from)?;
    dispatch::run_custom_repository_identity_mutation(repo_path, move |_, common, checkpoint| {
        checkpoint()?;
        workspace_runtime::repository_command_options::set(&store, &common, options)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_repository_change_token(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<String, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::ChangeToken {},
        ReadServices::default(),
        None,
    )
    .await?
    .into_change_token()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_worktree_wip_diff(
    repo_path: String,
    target_ref: String,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<DiffFile>, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::WorktreeWipDiff { target_ref },
        ReadServices::default(),
        Some(job),
    )
    .await?
    .into_diff()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_diff_files(
    repo_path: String,
    target: DiffTarget,
    job: Option<JobId>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<DiffFileSummary>, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::DiffFiles { target, tracked_only: false },
        ReadServices::default(),
        job,
    )
    .await?
    .into_diff_files()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_merge_base(
    repo_path: String,
    base_sha: String,
    head_sha: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<String, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::ResolveMergeBase { base_sha, head_sha },
        ReadServices::default(),
        None,
    )
    .await?
    .into_resolve_merge_base()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_diff_file_stats(
    repo_path: String,
    target: DiffTarget,
    paths: Vec<String>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<DiffFileStats>, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::DiffStats { target, paths, tracked_only: false },
        ReadServices::default(),
        None,
    )
    .await?
    .into_diff_stats()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_diff_file(
    repo_path: String,
    target: DiffTarget,
    path: String,
    job: Option<JobId>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<DiffFile, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::DiffFile { target, path },
        ReadServices::default(),
        job,
    )
    .await?
    .into_diff_file()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn read_image_blob(
    repo_path: String,
    oid: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<ImageBlobRead, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::ImageBlob { oid },
        ReadServices::default(),
        None,
    )
    .await?
    .into_image_blob()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_file_history(
    repo_path: String,
    path: String,
    revision: Option<String>,
    graph_cache: State<'_, Arc<crate::graph_cache::GraphCacheService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<FileHistoryEntry>, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::FileHistory { path, revision },
        ReadServices {
            graph_cache: Some(Arc::clone(graph_cache.inner())),
            ..ReadServices::default()
        },
        None,
    )
    .await?
    .into_file_history()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_file_blame(
    repo_path: String,
    path: String,
    revision: Option<String>,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<FileBlame, IpcError> {
    let graph_cache = tauri::Manager::state::<Arc<crate::graph_cache::GraphCacheService>>(&window);
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::FileBlame { path, revision },
        ReadServices {
            graph_cache: Some(Arc::clone(graph_cache.inner())),
            ..ReadServices::default()
        },
        Some(job),
    )
    .await?
    .into_file_blame()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_diff_context(
    repo_path: String,
    request: DiffContextRequest,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<DiffLine>, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::DiffContext { request },
        ReadServices::default(),
        Some(job),
    )
    .await?
    .into_diff_context()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn read_working_file(
    repo_path: String,
    path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<WorkingFileRead, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::WorkingFile { path },
        ReadServices::default(),
        None,
    )
    .await?
    .into_working_file()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn save_working_file(
    repo_path: String,
    request: WorkingFileSaveRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<WorkingFileSave, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::SaveWorkingFile { request },
        None,
    )
    .await?
    .into_save_working_file()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn stage_file(
    repo_path: String,
    path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::StageFile { path },
        None,
    )
    .await?
    .into_stage_file()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn unstage_file(
    repo_path: String,
    path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::UnstageFile { path },
        None,
    )
    .await?
    .into_unstage_file()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn ignore_file(
    repo_path: String,
    path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::IgnoreFile { file: path },
        None,
    )
    .await?
    .into_ignore_file()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn open_workdir_file(repo_path: String, path: String) -> Result<(), IpcError> {
    let request_path = path.clone();
    dispatch::run_repository_request_operation(
        repo_path.clone(),
        GitOperationKind::Read,
        OPEN_WORKDIR_FILE_JOB,
        &request_path,
        move || {
            workspace_runtime::workdir_files::open_workdir_file(&repo_path, &path, |target| {
                tauri_plugin_opener::open_path(target, None::<&str>)
            })
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn reveal_workdir_file(repo_path: String, path: String) -> Result<(), IpcError> {
    let request_path = path.clone();
    dispatch::run_repository_request_operation(
        repo_path.clone(),
        GitOperationKind::Read,
        REVEAL_WORKDIR_FILE_JOB,
        &request_path,
        move || {
            workspace_runtime::workdir_files::reveal_workdir_file(&repo_path, &path, |target| {
                tauri_plugin_opener::reveal_item_in_dir(target)
            })
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn stage_hunk(
    repo_path: String,
    selection: HunkSelection,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::StageHunk { selection },
        None,
    )
    .await?
    .into_stage_hunk()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn unstage_hunk(
    repo_path: String,
    selection: HunkSelection,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::UnstageHunk { selection },
        None,
    )
    .await?
    .into_unstage_hunk()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn discard_hunk(
    repo_path: String,
    selection: HunkSelection,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::DiscardHunk { selection },
        None,
    )
    .await?
    .into_discard_hunk()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn apply_patch(
    repo_path: String,
    request: PatchApplyRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<PatchApplyOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::ApplyPatch { request },
        None,
    )
    .await?
    .into_apply_patch()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn create_patch_from_commit(
    repo_path: String,
    commit_oid: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<String, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::CommitPatch { commit_oid },
        ReadServices::default(),
        None,
    )
    .await?
    .into_create_patch_from_commit()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn build_rebase_plan(
    repo_path: String,
    upstream_oid: String,
    head_oid: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<RebasePlan, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::BuildRebase { upstream_oid, head_oid },
        ReadServices::default(),
        None,
    )
    .await?
    .into_build_rebase_plan()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_rebase_availability(
    repo_path: String,
    upstream_oid: String,
    head_oid: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<RebaseAvailability, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::RebaseAvailability { upstream_oid, head_oid },
        ReadServices::default(),
        None,
    )
    .await?
    .into_rebase_availability()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn parse_rebase_plan(
    repo_path: String,
    plan: RebasePlan,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<RebasePlan, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::ParseRebase { plan },
        ReadServices::default(),
        None,
    )
    .await?
    .into_parse_rebase_plan()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn execute_rebase_plan(
    repo_path: String,
    plan: RebasePlan,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<RebaseExecution, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::ExecuteRebase { plan },
        None,
    )
    .await?
    .into_execute_rebase_plan()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn continue_rebase_plan(
    repo_path: String,
    pause: RebasePause,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<RebaseExecution, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::ContinueRebase { pause },
        None,
    )
    .await?
    .into_continue_rebase_plan()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_merge_conflicts(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<MergeConflict>, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::MergeConflicts {},
        ReadServices::default(),
        None,
    )
    .await?
    .into_get_merge_conflicts()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_merge_conflicts(
    repo_path: String,
    resolutions: Vec<ConflictResolution>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    validate_merge_conflict_request(&resolutions)?;
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::ResolveConflicts { resolutions },
        None,
    )
    .await?
    .into_resolve_merge_conflicts()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_worktrees(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<Worktree>, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::Worktrees {},
        ReadServices::default(),
        None,
    )
    .await?
    .into_list_worktrees()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn add_worktree(
    repo_path: String,
    name: String,
    worktree_path: String,
    branch_name: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<WorktreeState, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::AddWorktree {
            name,
            worktree_path,
            branch_name,
            placement: WorktreePlacement::OutsideRepository,
        },
        None,
    )
    .await?
    .into_add_worktree()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn add_detached_worktree(
    repo_path: String,
    name: String,
    worktree_path: String,
    commit_oid: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<WorktreeState, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::AddDetachedWorktree {
            name,
            worktree_path,
            commit_oid,
            placement: WorktreePlacement::UserChosenPath,
        },
        None,
    )
    .await?
    .into_add_detached_worktree()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn remove_worktree(
    repo_path: String,
    worktree_path: String,
    force: bool,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<WorktreeState, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::RemoveWorktree { worktree_path, force: u8::from(force) },
        None,
    )
    .await?
    .into_remove_worktree()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn remove_worktree_registration(
    repo_path: String,
    worktree_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<WorktreeState, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::RemoveWorktreeRegistration { worktree_path },
        None,
    )
    .await?
    .into_remove_worktree()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn set_worktree_lock(
    repo_path: String,
    request: WorktreeLockRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<WorktreeState, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::WorktreeLock { request },
        None,
    )
    .await?
    .into_set_worktree_lock()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn remove_worktree_with_branch(
    repo_path: String,
    request: WorktreeRemoveWithBranchRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<WorktreeState, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::RemoveWorktreeWithBranch { request, force: 0 },
        None,
    )
    .await?
    .into_remove_worktree_with_branch()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn prune_worktrees(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<WorktreePruneResult, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::PruneWorktrees {},
        None,
    )
    .await?
    .into_prune_worktrees()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_agent_worktree_leases(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<AgentWorktreeLease>, IpcError> {
    if remote_routing::is_remote(&repo_path)? {
        return remote_routing::list_leases(route(&window, &remote, &windows), &repo_path).await;
    }
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        let leases = crate::desktop_workers::current()?.leases();
        workspace_runtime::agent_leases::list_repository_leases(&repo_path, leases.as_ref())
    })
    .await
}

// see NGG-243
#[tauri::command]
#[specta::specta]
pub async fn break_agent_worktree_lease(
    repo_path: String,
    lease_id: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    if remote_routing::is_remote(&repo_path)? {
        let route = route(&window, &remote, &windows);
        return remote_routing::break_remote_lease(route, &repo_path, lease_id).await;
    }
    break_local_agent_worktree_lease(repo_path, lease_id).await
}

pub async fn break_local_agent_worktree_lease(
    repo_path: String,
    lease_id: String,
) -> Result<(), IpcError> {
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |repository_identity| {
            let leases = crate::desktop_workers::current()?.leases();
            workspace_runtime::agent_leases::break_agent_lease(
                &repository_identity,
                &lease_id,
                leases.as_ref(),
            )
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_remote_worker_profiles(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<RemoteWorkerProfile>, IpcError> {
    remote_routing::list_worker_profiles(route(&window, &remote, &windows), &repo_path).await
}

#[tauri::command]
#[specta::specta]
pub async fn provision_remote_worker_resources(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<ResourceBundleStatus, IpcError> {
    remote_routing::provision_worker_resources(route(&window, &remote, &windows), &repo_path).await
}

#[tauri::command]
#[specta::specta]
pub async fn launch_remote_worker(
    repo_path: String,
    profile_id: String,
    task_id: String,
    input: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<RemoteWorkerLaunch, IpcError> {
    let route = route(&window, &remote, &windows);
    remote_routing::launch_worker(route, &repo_path, profile_id, task_id, input).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_worktree_state(
    repo_path: String,
    worktree_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<WorktreeState, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::WorktreeState { worktree_path },
        ReadServices::default(),
        None,
    )
    .await?
    .into_get_worktree_state()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_worktree_states(
    repo_path: String,
    paths: Vec<String>,
    lane: JobLane,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<WorktreeStateRead>, IpcError> {
    validate_worktree_states_request(&paths)?;
    run_repository_read_in_lane(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::WorktreeStates { paths },
        ReadServices::default(),
        None,
        lane,
    )
    .await?
    .into_get_worktree_states()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_commit_identity(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Option<CommitIdentity>, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::CommitIdentity {},
        ReadServices::default(),
        None,
    )
    .await?
    .into_get_commit_identity()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn create_commit(
    repo_path: String,
    request: CommitRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CommitOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::CreateCommit { request },
        None,
    )
    .await?
    .into_create_commit()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn amend_commit(
    repo_path: String,
    request: CommitRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CommitOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::AmendCommit { request },
        None,
    )
    .await?
    .into_amend_commit()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn reset_branch(
    repo_path: String,
    request: ResetRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CommitOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::ResetBranch { request },
        None,
    )
    .await?
    .into_reset_branch()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn revert_commit(
    repo_path: String,
    request: RevertRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CommitOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::RevertCommit { request },
        None,
    )
    .await?
    .into_revert_commit()
    .map_err(IpcError::from)
}

fn completed_cherry_pick(outcome: CherryPickOutcome) -> Result<CommitOutcome, IpcError> {
    match outcome.conflict {
        Some(detail) => Err(IpcError::from(shared_errors::Error::Git {
            operation: git_engine::CHERRY_PICK_OPERATION,
            detail,
        })),
        None => Ok(outcome.commit),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn cherry_pick_commits(
    repo_path: String,
    revisions: Vec<String>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CommitOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::CherryPickCommits { revisions },
        None,
    )
    .await?
    .into_cherry_pick_commits()
    .map_err(IpcError::from)
    .and_then(completed_cherry_pick)
}

#[tauri::command]
#[specta::specta]
pub async fn continue_cherry_pick(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CommitOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::ContinueCherryPick {},
        None,
    )
    .await?
    .into_continue_cherry_pick()
    .map_err(IpcError::from)
    .and_then(completed_cherry_pick)
}

#[tauri::command]
#[specta::specta]
pub async fn abort_cherry_pick(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CommitOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::AbortCherryPick {},
        None,
    )
    .await?
    .into_abort_cherry_pick()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn skip_cherry_pick(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CommitOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::SkipCherryPick {},
        None,
    )
    .await?
    .into_skip_cherry_pick()
    .map_err(IpcError::from)
    .and_then(completed_cherry_pick)
}

#[tauri::command]
#[specta::specta]
pub async fn cherry_pick_in_progress(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<bool, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::InProgressOperations {},
        ReadServices::default(),
        None,
    )
    .await?
    .into_in_progress_operations()
    .map(|progress| progress.cherry_picking)
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn apply_history_edit(
    repo_path: String,
    edit: HistoryEdit,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<RebaseExecution, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::HistoryEdit { edit },
        None,
    )
    .await?
    .into_apply_history_edit()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn preview_destructive_operation(
    repo_path: String,
    operation: DestructiveOperation,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<OperationConsequence, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::DestructivePreview { operation },
        ReadServices::default(),
        None,
    )
    .await?
    .into_preview_destructive_operation()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn inspect_context_target(
    repo_path: String,
    commit_oid: String,
    branch_name: Option<String>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<shared_types::ContextTargetState, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::ContextTarget { commit_oid, branch_name },
        ReadServices::default(),
        None,
    )
    .await?
    .into_context_target()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn create_branch(
    repo_path: String,
    request: BranchCreateRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::CreateBranch { request },
        None,
    )
    .await?
    .into_create_branch()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_branch(
    repo_path: String,
    request: BranchDeleteRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::DeleteBranch { request },
        None,
    )
    .await?
    .into_delete_branch()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn set_branch_upstream(
    repo_path: String,
    request: BranchUpstreamRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::SetBranchUpstream { request },
        None,
    )
    .await?
    .into_set_branch_upstream()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn rename_branch(
    repo_path: String,
    request: BranchRenameRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::RenameBranch { request },
        None,
    )
    .await?
    .into_rename_branch()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn create_tag(
    repo_path: String,
    request: TagCreateRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<TagCreateOutcome, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::CreateTag { request },
        None,
    )
    .await?
    .into_create_tag()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_remotes(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<RemoteEntry>, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::Remotes {},
        ReadServices::default(),
        None,
    )
    .await?
    .into_list_remotes()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_remote(
    repo_path: String,
    request: FetchRequest,
    job: JobId,
    credentials: State<'_, Arc<dyn git_engine::RepositoryCredentials>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<FetchOutcome, IpcError> {
    run_repository_transport(
        route(&window, &remote, &windows),
        repo_path,
        TransportOperation::Fetch { request },
        Arc::clone(credentials.inner()),
        Some(job),
    )
    .await?
    .into_fetch_remote()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn pull_branch(
    repo_path: String,
    request: PullRequest,
    job: JobId,
    credentials: State<'_, Arc<dyn git_engine::RepositoryCredentials>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<PullOutcome, IpcError> {
    run_repository_transport(
        route(&window, &remote, &windows),
        repo_path,
        TransportOperation::PullAbortingConflicts { request },
        Arc::clone(credentials.inner()),
        Some(job),
    )
    .await?
    .into_pull_branch()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn push_branch(
    repo_path: String,
    request: PushRequest,
    job: JobId,
    credentials: State<'_, Arc<dyn git_engine::RepositoryCredentials>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<PushOutcome, IpcError> {
    run_repository_transport(
        route(&window, &remote, &windows),
        repo_path,
        TransportOperation::Push { request },
        Arc::clone(credentials.inner()),
        Some(job),
    )
    .await?
    .into_push_branch()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn push_refspec(
    repo_path: String,
    request: PushRefspecRequest,
    credentials: State<'_, Arc<dyn git_engine::RepositoryCredentials>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<PushOutcome, IpcError> {
    run_repository_transport(
        route(&window, &remote, &windows),
        repo_path,
        TransportOperation::PushRefspec { request },
        Arc::clone(credentials.inner()),
        None,
    )
    .await?
    .into_push_refspec()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_remote_branch(
    repo_path: String,
    request: DeleteRemoteBranchRequest,
    credentials: State<'_, Arc<dyn git_engine::RepositoryCredentials>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<DeleteRemoteBranchOutcome, IpcError> {
    run_repository_transport(
        route(&window, &remote, &windows),
        repo_path,
        TransportOperation::DeleteRemoteBranch { request },
        Arc::clone(credentials.inner()),
        None,
    )
    .await?
    .into_delete_remote_branch()
    .map_err(IpcError::from)
}

#[derive(Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeViewRead {
    pub state: Option<shared_types::WorktreeViewState>,
    pub recovery: Option<crate::error::IpcError>,
}

#[tauri::command]
#[specta::specta]
pub async fn get_worktree_view_state(
    repo_path: String,
    sql_store: State<'_, Arc<store::SqlStore>>,
) -> Result<WorktreeViewRead, IpcError> {
    let sql_store = Arc::clone(sql_store.inner());
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        read_worktree_view_state(&repo_path, sql_store.as_ref())
    })
    .await
}

fn read_worktree_view_state(
    repo_path: &str,
    sql_store: &store::SqlStore,
) -> shared_errors::Result<WorktreeViewRead> {
    let result = store::get_worktree_view_state(sql_store, std::path::Path::new(repo_path))?;
    // see NGG-206
    let state = result.state.map(|mut state| {
        state.worktree_path = repo_path.to_owned();
        state
    });
    Ok(WorktreeViewRead { state, recovery: result.recovery.map(IpcError::from) })
}

#[tauri::command]
#[specta::specta]
pub async fn patch_worktree_view_state(
    patch: shared_types::WorktreeViewPatch,
    sql_store: State<'_, Arc<store::SqlStore>>,
) -> Result<(), IpcError> {
    let sql_store = Arc::clone(sql_store.inner());
    run_repository_operation(patch.worktree_path.clone(), GitOperationKind::Read, move || {
        store::patch_worktree_view_state(sql_store.as_ref(), &patch)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_signing_settings(
    repo_path: Option<String>,
) -> Result<shared_types::SigningSettings, IpcError> {
    match repo_path {
        Some(repo_path) => {
            let admitted_path = repo_path.clone();
            run_repository_operation(repo_path, GitOperationKind::Read, move || {
                git_engine::get_signing_settings(Some(&admitted_path))
            })
            .await
        }
        None => blocking_ipc(global_signing_settings).await,
    }
}

fn global_signing_settings() -> shared_errors::Result<shared_types::SigningSettings> {
    git_engine::get_signing_settings(None)
}

#[tauri::command]
#[specta::specta]
pub async fn set_global_signing_value(key: String, value: String) -> Result<(), IpcError> {
    blocking_ipc(move || global_signing_value(&key, &value)).await
}

fn global_signing_value(key: &str, value: &str) -> shared_errors::Result<()> {
    git_engine::set_global_signing_value(key, value)
}

#[tauri::command]
#[specta::specta]
pub async fn get_app_settings(
    sql_store: State<'_, Arc<store::SqlStore>>,
) -> Result<AppSettings, IpcError> {
    let sql_store = Arc::clone(sql_store.inner());
    blocking_ipc(move || workspace_runtime::operational_settings::app_settings(sql_store.as_ref()))
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn save_app_settings(
    settings: AppSettings,
    sql_store: State<'_, Arc<store::SqlStore>>,
) -> Result<(), IpcError> {
    let sql_store = Arc::clone(sql_store.inner());
    blocking_ipc(move || {
        workspace_runtime::operational_settings::save_app_settings(sql_store.as_ref(), &settings)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_workspace_session(
    sql_store: State<'_, Arc<store::SqlStore>>,
) -> Result<Option<WorkspaceSession>, IpcError> {
    let sql_store = Arc::clone(sql_store.inner());
    blocking_ipc(move || store::get_workspace_session(sql_store.as_ref())).await
}

#[tauri::command]
#[specta::specta]
pub async fn save_workspace_session(
    session: WorkspaceSession,
    sql_store: State<'_, Arc<store::SqlStore>>,
) -> Result<(), IpcError> {
    let sql_store = Arc::clone(sql_store.inner());
    blocking_ipc(move || store::put_workspace_session(sql_store.as_ref(), &session)).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_store_identity(
    store_handle: State<'_, Arc<store::StoreHandle>>,
    sql_store: State<'_, Arc<store::SqlStore>>,
) -> Result<StoreIdentity, IpcError> {
    Ok(store::store_identity(store_handle.inner().as_ref(), sql_store.inner().as_ref())?)
}

#[tauri::command]
#[specta::specta]
pub async fn get_application_identity() -> Result<ApplicationIdentity, IpcError> {
    Ok(ApplicationIdentity {
        name: APPLICATION_NAME.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn get_commit_graph_page(
    repo_path: String,
    request: GraphPageRequest,
    job: JobId,
    pages: State<'_, Arc<std::sync::Mutex<git_engine::GraphPageStore>>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<GraphPage, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::GraphPage { request },
        ReadServices {
            graph_cache: None,
            graph_pages: Some(Arc::clone(pages.inner())),
            history_index: None,
        },
        Some(job),
    )
    .await?
    .into_graph_page()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_commit_graph_refs_page(
    repo_path: String,
    request: GraphRefsPageRequest,
    job: JobId,
    pages: State<'_, Arc<std::sync::Mutex<git_engine::GraphPageStore>>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<GraphRefsPage, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::GraphRefsPage { request },
        ReadServices {
            graph_cache: None,
            graph_pages: Some(Arc::clone(pages.inner())),
            history_index: None,
        },
        Some(job),
    )
    .await?
    .into_graph_refs_page()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn search_history(
    repo_path: String,
    request: HistorySearchRequest,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<HistorySearchOutcome, IpcError> {
    run_repository_read_in_lane(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::HistorySearch { request },
        ReadServices::default(),
        Some(job),
        JobLane::Background,
    )
    .await?
    .into_history_search()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn issue_job_sequence() -> Result<u32, IpcError> {
    workspace_runtime::jobs::issue_job_sequence().map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_job_progress(
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<JobProgress, IpcError> {
    remote_routing::poll_job(route(&window, &remote, &windows), &job)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_job(
    request: JobCancelRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<JobProgress, IpcError> {
    remote_routing::cancel_job(route(&window, &remote, &windows), &request)
}

#[tauri::command]
#[specta::specta]
pub async fn list_rebase_recoveries(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<RebaseRecoveryListing, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::RebaseRecoveries {},
        ReadServices::default(),
        None,
    )
    .await?
    .into_list_rebase_recoveries()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn abort_rebase(
    repo_path: String,
    pause: RebasePause,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<RebaseRecovery, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::AbortRebase { pause },
        None,
    )
    .await?
    .into_abort_rebase()
    .map_err(IpcError::from)
}

fn begin_tab_subscription(
    service: &RepositoryWatchService,
    window: &str,
    tab_id: &str,
) -> shared_errors::Result<RepositoryWatchRequest> {
    if let Some(request) = service.begin_subscription(window, tab_id)? {
        return Ok(request);
    }
    service.reset_owner(window, tab_id)?;
    service
        .begin_subscription(window, tab_id)?
        .ok_or_else(|| shared_errors::Error::Ipc { detail: WATCH_OWNER_UNAVAILABLE.to_string() })
}

#[tauri::command]
#[specta::specta]
pub async fn watch_repository(
    repo_path: String,
    generation: u32,
    tab_id: String,
    window: tauri::Window,
    service: State<'_, Arc<RepositoryWatchService>>,
) -> Result<RepositoryWatchSubscription, IpcError> {
    let service = Arc::clone(service.inner());
    let request = begin_tab_subscription(service.as_ref(), window.label(), &tab_id)?;
    let window_label = window.label().to_string();
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        service.subscribe(&window_label, request, &repo_path, generation)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn unwatch_repository(
    subscription: u32,
    tab_id: String,
    window: tauri::Window,
    service: State<'_, Arc<RepositoryWatchService>>,
) -> Result<(), IpcError> {
    let service = Arc::clone(service.inner());
    let window_label = window.label().to_string();
    run_git_operation(GitOperationKind::Read, move || {
        service.unsubscribe(&window_label, &tab_id, subscription)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_submodules(
    repo_path: String,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<SubmoduleListing, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::Submodules {},
        ReadServices::default(),
        Some(job),
    )
    .await?
    .into_list_submodules()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn inspect_submodule(
    repo_path: String,
    submodule_path: String,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<SubmoduleInspection, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::SubmoduleInspection { submodule_path },
        ReadServices::default(),
        Some(job),
    )
    .await?
    .into_inspect_submodule()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_subtrees(
    repo_path: String,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<SubtreeListing, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::Subtrees {},
        ReadServices::default(),
        Some(job),
    )
    .await?
    .into_list_subtrees()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn init_submodule(
    repo_path: String,
    submodule_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::InitSubmodule { submodule_path },
        None,
    )
    .await?
    .into_init_submodule()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn sync_submodule_url(
    repo_path: String,
    submodule_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::SyncSubmoduleUrl { submodule_path },
        None,
    )
    .await?
    .into_sync_submodule_url()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn update_submodule_to_recorded_commit(
    repo_path: String,
    submodule_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::UpdateSubmoduleToRecordedCommit { submodule_path },
        None,
    )
    .await?
    .into_update_submodule_to_recorded_commit()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn remove_submodule(
    repo_path: String,
    submodule_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::RemoveSubmodule { submodule_path },
        None,
    )
    .await?
    .into_remove_submodule()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn add_subtree(
    repo_path: String,
    request: SubtreeAddRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<SubtreeEntry, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::AddSubtree { request },
        None,
    )
    .await?
    .into_add_subtree()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn pull_subtree(
    repo_path: String,
    request: SubtreePullRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<SubtreeEntry, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::PullSubtree { request },
        None,
    )
    .await?
    .into_pull_subtree()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_stashes(
    repo_path: String,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<StashListing, IpcError> {
    run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::Stashes {},
        ReadServices::default(),
        Some(job),
    )
    .await?
    .into_list_stashes()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn save_stash(
    repo_path: String,
    request: StashSaveRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<StashEntry, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::SaveStash { request },
        None,
    )
    .await?
    .into_save_stash()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn apply_stash(
    repo_path: String,
    request: StashApplyRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<StashListing, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::ApplyStash { request },
        None,
    )
    .await?
    .into_apply_stash()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn pop_stash(
    repo_path: String,
    request: StashPopRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<StashListing, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::PopStash { request },
        None,
    )
    .await?
    .into_pop_stash()
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn drop_stash(
    repo_path: String,
    request: StashDropRequest,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<StashListing, IpcError> {
    run_repository_mutation(
        route(&window, &remote, &windows),
        repo_path,
        MutationOperation::DropStash { request },
        None,
    )
    .await?
    .into_drop_stash()
    .map_err(IpcError::from)
}

#[derive(Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryGrantView {
    pub identity: String,
    pub canonical_path: String,
    pub granted_at_unix_seconds: i64,
    pub active: bool,
    pub identity_changed: bool,
}

#[derive(Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryGrantList {
    pub grants: Vec<RepositoryGrantView>,
    pub unreadable_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryScopeSeed {
    pub restored: usize,
    pub rekeyed: usize,
    pub unavailable: usize,
    pub mismatched: usize,
    pub unreadable: usize,
    pub unavailable_reasons: Vec<shared_types::RepositoryUnavailableReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StackRecoverySeed {
    pub repositories_scanned: usize,
    pub repositories_unavailable: usize,
    pub repositories_with_recoverable: usize,
    pub recoverable_operations: usize,
    pub repositories_failed: usize,
    pub unavailable_reasons: Vec<shared_types::RepositoryUnavailableReason>,
}

async fn recover_repository_operation_count(
    sql_store: &store::SqlStore,
    repository_identity: String,
    identity_path: std::path::PathBuf,
    canonical_path: String,
) -> Result<usize, IpcError> {
    let incomplete = sql_store.list_incomplete_stack_operations(repository_identity).await?;
    let candidates =
        gitvane_core::stack_commands::list_recoverable_stack_operation_candidates_impl(
            &gitvane_core::stack_commands::STACK_SERVICES,
            sql_store,
            identity_path,
        )
        .await?;
    let working_directory = std::path::PathBuf::from(&canonical_path);
    let recoverable = run_repository_operation(canonical_path, GitOperationKind::Read, move || {
        gitvane_core::stack_commands::filter_recoverable_stack_operations_impl(
            &working_directory,
            candidates,
        )
    })
    .await?;
    let operation_ids: std::collections::BTreeSet<&str> = incomplete
        .iter()
        .map(|operation| operation.id.as_str())
        .chain(recoverable.iter().map(|operation| operation.id.as_str()))
        .collect();
    Ok(operation_ids.len())
}

// see NGG-374, NGG-392
pub async fn recover_stack_operations(
    sql_store: &store::SqlStore,
) -> shared_errors::Result<StackRecoverySeed> {
    let load = store::load_authorized_repositories(sql_store, store::DurableGrantee::Gui)?;
    let mut seed = StackRecoverySeed::default();
    for grant in &load.grants {
        let admission =
            match dispatch::repository_scope().admit(std::path::Path::new(&grant.canonical_path)) {
                Ok(admission) => admission,
                Err(shared_errors::Error::RepositoryNotInSession { .. }) => {
                    match dispatch::restore_recorded_repository_grant(
                        sql_store,
                        &grant.identity,
                        std::path::Path::new(&grant.canonical_path),
                    )? {
                        dispatch::RestoredGrant::Granted | dispatch::RestoredGrant::Rekeyed => {
                            dispatch::repository_scope()
                                .admit(std::path::Path::new(&grant.canonical_path))?
                        }
                        dispatch::RestoredGrant::Unavailable(reason) => {
                            seed.repositories_unavailable += 1;
                            seed.unavailable_reasons.push(reason);
                            continue;
                        }
                        dispatch::RestoredGrant::IdentityMismatch => {
                            seed.repositories_failed += 1;
                            continue;
                        }
                    }
                }
                Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                    seed.repositories_unavailable += 1;
                    let reason = git_engine::repository_unavailable_reason(std::path::Path::new(
                        &grant.canonical_path,
                    ));
                    eprintln!(
                        "{STACK_RECOVERY_GRANT_SKIPPED_PREFIX}: {}: {reason:?}",
                        grant.canonical_path
                    );
                    seed.unavailable_reasons.push(reason);
                    continue;
                }
                Err(shared_errors::Error::Validation { reason }) => {
                    eprintln!("{STACK_RECOVERY_GRANT_SKIPPED_PREFIX}: {reason}");
                    seed.repositories_failed += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
        let repository_identity =
            match crate::stack_commands::path_to_utf8_owned(admission.common()) {
                Ok(identity) => identity,
                Err(shared_errors::Error::Validation { reason }) => {
                    eprintln!("{STACK_RECOVERY_GRANT_SKIPPED_PREFIX}: {reason}");
                    seed.repositories_failed += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
        seed.repositories_scanned += 1;
        let operation_count = match recover_repository_operation_count(
            sql_store,
            repository_identity.clone(),
            admission.common().to_path_buf(),
            grant.canonical_path.clone(),
        )
        .await
        {
            Ok(count) => count,
            Err(error)
                if error.is_repository_unavailable()
                    || error.code == crate::error::IpcErrorCode::Repo =>
            {
                eprintln!(
                    "{STACK_RECOVERY_GRANT_SKIPPED_PREFIX}: {repository_identity}: {}",
                    error.message
                );
                seed.repositories_unavailable += 1;
                seed.unavailable_reasons.push(git_engine::repository_unavailable_reason(
                    std::path::Path::new(&grant.canonical_path),
                ));
                continue;
            }
            Err(error) => {
                eprintln!(
                    "{STACK_RECOVERY_REPOSITORY_FAILED_PREFIX}: {repository_identity}: {:?}: {}",
                    error.code, error.message
                );
                seed.repositories_failed += 1;
                continue;
            }
        };
        if operation_count > 0 {
            seed.repositories_with_recoverable += 1;
            seed.recoverable_operations += operation_count;
        }
    }
    Ok(seed)
}

pub fn seed_repository_scope(
    sql_store: &store::SqlStore,
) -> shared_errors::Result<RepositoryScopeSeed> {
    let load = store::load_authorized_repositories(sql_store, store::DurableGrantee::Gui)?;
    let mut seed = RepositoryScopeSeed {
        restored: 0,
        rekeyed: 0,
        unavailable: 0,
        mismatched: 0,
        unreadable: load.recoveries.len(),
        unavailable_reasons: Vec::new(),
    };
    for recovery in &load.recoveries {
        eprintln!("{GRANT_RECOVERY_PREFIX}: {recovery}");
    }
    for grant in load.grants {
        let canonical = std::path::PathBuf::from(&grant.canonical_path);
        match dispatch::restore_recorded_repository_grant(sql_store, &grant.identity, &canonical)? {
            dispatch::RestoredGrant::Granted => seed.restored += 1,
            dispatch::RestoredGrant::Rekeyed => {
                seed.restored += 1;
                seed.rekeyed += 1;
            }
            dispatch::RestoredGrant::Unavailable(reason) => {
                eprintln!("repository grant unavailable: {}: {reason:?}", grant.canonical_path);
                seed.unavailable += 1;
                seed.unavailable_reasons.push(reason);
            }
            dispatch::RestoredGrant::IdentityMismatch => {
                seed.mismatched += 1;
            }
        }
    }
    Ok(seed)
}

#[tauri::command]
#[specta::specta]
pub async fn open_repository(
    app: tauri::AppHandle,
    sql_store: State<'_, Arc<store::SqlStore>>,
) -> Result<Option<RepositoryEndpoint>, IpcError> {
    #[cfg(all(any(feature = "wdio-webdriver", feature = "mcp-bridge"), debug_assertions))]
    let fixture_path = std::env::var_os("GITVANE_E2E_REPOSITORY_PATH");
    #[cfg(all(any(feature = "wdio-webdriver", feature = "mcp-bridge"), debug_assertions))]
    let path = if let Some(path) = fixture_path {
        Some(std::path::PathBuf::from(path))
    } else {
        pick_repository_directory(&app, REPOSITORY_PICKER_TITLE).await?
    };
    #[cfg(not(all(any(feature = "wdio-webdriver", feature = "mcp-bridge"), debug_assertions)))]
    let path = pick_repository_directory(&app, REPOSITORY_PICKER_TITLE).await?;
    let path = match path {
        Some(path) => path,
        None => return Ok(None),
    };
    let sql_store = Arc::clone(sql_store.inner());
    let canonical = blocking_ipc(move || {
        workspace_runtime::operational_repository::open_repository(
            sql_store.as_ref(),
            dispatch::repository_scope(),
            &path,
        )
    })
    .await?;
    Ok(Some(RepositoryEndpoint::Local { path: canonical }))
}

#[tauri::command]
#[specta::specta]
pub async fn pick_clone_destination(app: tauri::AppHandle) -> Result<Option<String>, IpcError> {
    let selection = pick_repository_directory(&app, CLONE_DESTINATION_PICKER_TITLE).await?;
    clone_destination_from_selection(selection).await
}

pub async fn clone_destination_from_selection(
    selection: Option<std::path::PathBuf>,
) -> Result<Option<String>, IpcError> {
    let Some(path) = selection else { return Ok(None) };
    blocking_ipc(move || workspace_runtime::path_probe::canonicalize_picked_directory(&path))
        .await
        .map(Some)
}

async fn pick_repository_directory(
    app: &tauri::AppHandle,
    title: &str,
) -> Result<Option<std::path::PathBuf>, IpcError> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog().file().set_title(title).pick_folder(move |selection| {
        if sender.send(selection).is_err() {
            eprintln!("{REPOSITORY_PICKER_REPLY_AFTER_CANCELLATION}");
        }
    });
    let selection = receiver.await.map_err(|_| shared_errors::Error::Ipc {
        detail: REPOSITORY_PICKER_CHANNEL_CLOSED.to_string(),
    })?;
    let selected = match selection {
        Some(selected) => selected,
        None => return Ok(None),
    };
    let path = selected.into_path().map_err(|_| shared_errors::Error::Validation {
        reason: REPOSITORY_SELECTION_NOT_A_PATH.to_string(),
    })?;
    Ok(Some(path))
}

#[tauri::command]
#[specta::specta]
pub async fn canonicalize_repository_path(path: String) -> Result<String, IpcError> {
    blocking_ipc(move || workspace_runtime::path_probe::canonicalize_repository_path(&path)).await
}

#[tauri::command]
#[specta::specta]
pub async fn probe_repository_path(path: String) -> Result<bool, IpcError> {
    blocking_ipc(move || workspace_runtime::path_probe::repository_path_exists(&path)).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_repository_grants(
    sql_store: State<'_, Arc<store::SqlStore>>,
) -> Result<RepositoryGrantList, IpcError> {
    let sql_store = Arc::clone(sql_store.inner());
    blocking_ipc(move || repository_grant_list(sql_store.as_ref())).await
}

pub fn repository_grant_list(
    store: &store::SqlStore,
) -> shared_errors::Result<RepositoryGrantList> {
    let listed = workspace_runtime::operational_repository::list_repository_grants(
        store,
        dispatch::repository_scope(),
    )?;
    let grants = listed
        .grants
        .into_iter()
        .map(|grant| RepositoryGrantView {
            active: grant.active,
            identity_changed: grant.identity_changed,
            identity: grant.identity,
            canonical_path: grant.canonical_path,
            granted_at_unix_seconds: grant.granted_at_unix_seconds,
        })
        .collect();
    Ok(RepositoryGrantList { grants, unreadable_count: listed.unreadable_count })
}

#[tauri::command]
#[specta::specta]
pub async fn revoke_repository_grant(
    identity: String,
    sql_store: State<'_, Arc<store::SqlStore>>,
) -> Result<bool, IpcError> {
    let sql_store = Arc::clone(sql_store.inner());
    blocking_ipc(move || revoke_repository_scope(sql_store.as_ref(), &identity)).await
}

pub fn revoke_repository_scope(
    store: &store::SqlStore,
    identity: &str,
) -> shared_errors::Result<bool> {
    workspace_runtime::operational_repository::revoke_repository_grant(
        store,
        dispatch::repository_scope(),
        identity,
    )
}

#[cfg(test)]
#[path = "../../tests/unit/worktree_view_state.rs"]
mod worktree_view_state_tests;

#[tauri::command]
#[specta::specta]
pub async fn get_message_insights(
    repo_path: String,
    message: Option<String>,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<MessageInsights, IpcError> {
    let result = run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::MessageInsights { message },
        ReadServices { history_index: Some(history.runtime_service()), ..ReadServices::default() },
        None,
    )
    .await;
    match result {
        Ok(result) => result.into_message_insights().map_err(IpcError::from),
        Err(error) => unavailable_message_insights(error),
    }
}

pub fn unavailable_message_insights(error: IpcError) -> Result<MessageInsights, IpcError> {
    if insight_refusal(&error) {
        return Err(error);
    }
    let reason = match error.code {
        IpcErrorCode::RepositoryNotFound | IpcErrorCode::RepositoryPathUnavailable => {
            MessageUnavailableReason::Repository
        }
        IpcErrorCode::WorktreeNotAWorkingTree => MessageUnavailableReason::Worktree,
        IpcErrorCode::RemotePeerClosed => MessageUnavailableReason::RemoteSession,
        IpcErrorCode::Repo | IpcErrorCode::Git => MessageUnavailableReason::ReadFailure,
        _ => return Err(error),
    };
    Ok(MessageInsights::unavailable(reason))
}

#[tauri::command]
#[specta::specta]
pub async fn get_file_hotspots(
    repo_path: String,
    since: i64,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<FileHotspots, IpcError> {
    let result = if remote_routing::is_remote(&repo_path)? {
        let target = route(&window, &remote, &windows);
        remote_routing::read(target, &repo_path, ReadOperation::CurrentFileHotspots { since })
            .await
            .and_then(|read| read.into_file_hotspots().map_err(IpcError::from))
    } else {
        let query_path = repo_path.clone();
        let service = Arc::clone(history.inner());
        dispatch::run_history_query(query_path, GitOperationKind::HeavyRead, move |admission| {
            service.runtime_service().current_file_hotspots(
                &repo_path,
                &admission.runtime_admission()?,
                since,
                &|| admission.checkpoint(),
            )
        })
        .await
    };
    classify_file_hotspots_read(result)
}

#[tauri::command]
#[specta::specta]
pub async fn get_ownership_gaps(
    repo_path: String,
    since: i64,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
    sql_store: State<'_, Arc<store::SqlStore>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<OwnershipGaps, IpcError> {
    let is_remote = remote_routing::is_remote(&repo_path).map_err(IpcError::from)?;
    let remotes = match ownership_gaps_remotes_preflight(
        route(&window, &remote, &windows),
        repo_path.clone(),
    )
    .await
    {
        Ok(remotes) => remotes,
        Err(error) => return ownership_gaps_read_error(error),
    };
    let provider_kind = gitvane_core::repository_provider_links::resolve_ownership_provider_kind(
        sql_store.inner(),
        &remotes,
    )
    .await
    .map_err(IpcError::from)?;
    if is_remote {
        let target = route(&window, &remote, &windows);
        return match remote_routing::read(
            target,
            &repo_path,
            ReadOperation::CurrentOwnershipGaps { since, provider_kind },
        )
        .await
        {
            Ok(result) => result.into_ownership_gaps().map_err(IpcError::from),
            Err(error) => ownership_gaps_read_error(error),
        };
    }
    let query_path = repo_path.clone();
    let service = Arc::clone(history.inner());
    match dispatch::run_history_query(query_path, GitOperationKind::HeavyRead, move |admission| {
        service.runtime_service().current_ownership_gaps(
            &repo_path,
            &admission.runtime_admission()?,
            since,
            provider_kind,
            &|| admission.checkpoint(),
        )
    })
    .await
    {
        Ok(gaps) => Ok(gaps),
        Err(error) => ownership_gaps_read_error(error),
    }
}

pub async fn ownership_gaps_remotes_preflight(
    route: Option<RemoteRoute<'_>>,
    repo_path: String,
) -> Result<Vec<RemoteEntry>, IpcError> {
    let result = run_repository_read(
        route,
        repo_path,
        ReadOperation::ResolveRepositoryProviderLink {},
        ReadServices::default(),
        None,
    )
    .await?;
    result.into_resolve_repository_provider_link().map_err(IpcError::from)
}

pub fn ownership_gaps_read_error(error: IpcError) -> Result<OwnershipGaps, IpcError> {
    let reason = format!("{OWNERSHIP_GAPS_UNAVAILABLE_PREFIX}{}", error.message);
    match error.code {
        IpcErrorCode::RepositoryNotFound
        | IpcErrorCode::RepositoryPathUnavailable
        | IpcErrorCode::RepositoryNotInSession => {
            Ok(OwnershipGaps::RepositoryUnavailable { reason })
        }
        _ => Err(error),
    }
}

pub fn classify_file_hotspots_read(
    result: Result<FileHotspots, IpcError>,
) -> Result<FileHotspots, IpcError> {
    match result {
        Ok(hotspots) => Ok(hotspots),
        Err(error) => match insight_loss(&error) {
            Some(InsightLoss::Repository) => {
                Ok(FileHotspots::Unavailable { reason: "repository is unavailable".to_owned() })
            }
            Some(InsightLoss::RemoteSession) => {
                Ok(FileHotspots::Unavailable { reason: "remote session is unavailable".to_owned() })
            }
            None => Err(error),
        },
    }
}

#[tauri::command]
#[specta::specta]
pub async fn get_commit_index_status(
    repo_path: String,
    seed_filter: Option<GraphSeedFilter>,
    retry_failed: bool,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<HistoryIndexStatus, IpcError> {
    if remote_routing::is_remote(&repo_path)? {
        let operation = ReadOperation::CommitIndexStatus { seed_filter, retry_failed };
        let target = route(&window, &remote, &windows);
        return remote_routing::read(target, &repo_path, operation)
            .await?
            .into_commit_index_status()
            .map_err(IpcError::from);
    }
    let admission = dispatch::admit_history(repo_path.clone()).await?;
    let service = Arc::clone(history.inner());
    dispatch::run_admitted_history_status(admission, move |admission| {
        service.start(repo_path, seed_filter, admission, retry_failed)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_commit_index_progress(
    repo_path: String,
    snapshot: String,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<HistoryIndexStatus, IpcError> {
    if remote_routing::is_remote(&repo_path)? {
        let operation = ReadOperation::CommitIndexProgress { snapshot };
        let target = route(&window, &remote, &windows);
        return remote_routing::read(target, &repo_path, operation)
            .await?
            .into_commit_index_progress()
            .map_err(IpcError::from);
    }
    let service = Arc::clone(history.inner());
    dispatch::run_history_query(
        repo_path.clone(),
        GitOperationKind::IndexedRead,
        move |admission| service.progress(&admission, &snapshot),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_repository_activity(
    repo_path: String,
    snapshot: String,
    query: ActivityQuery,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<RepositoryActivity, IpcError> {
    workspace_runtime::repository_insights::validate_query(&query)?;
    let result = if remote_routing::is_remote(&repo_path)? {
        let operation = ReadOperation::RepositoryActivity { snapshot, query };
        let target = route(&window, &remote, &windows);
        remote_routing::read(target, &repo_path, operation)
            .await
            .and_then(|read| read.into_repository_activity().map_err(IpcError::from))
    } else {
        let service = Arc::clone(history.inner());
        dispatch::run_history_query(repo_path, GitOperationKind::IndexedRead, move |admission| {
            service.activity(&admission, &snapshot, &query)
        })
        .await
    };
    crate::repository_insights_commands::unavailable_activity_read(result)
}

#[tauri::command]
#[specta::specta]
pub async fn get_commit_position(
    repo_path: String,
    snapshot: String,
    sha: String,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Option<u64>, IpcError> {
    if remote_routing::is_remote(&repo_path)? {
        let operation = ReadOperation::CommitPosition { snapshot, sha };
        let target = route(&window, &remote, &windows);
        return remote_routing::read(target, &repo_path, operation)
            .await?
            .into_commit_position()
            .map_err(IpcError::from);
    }
    let service = Arc::clone(history.inner());
    dispatch::run_history_query(repo_path.clone(), GitOperationKind::Read, move |admission| {
        service.position(&admission, &snapshot, &sha, || admission.checkpoint())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_commit_range(
    repo_path: String,
    request: CommitRangeReadRequest,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<CommitRange, IpcError> {
    let CommitRangeReadRequest { snapshot, start, count, pinned_sha } = request;
    if remote_routing::is_remote(&repo_path)? {
        let operation = ReadOperation::CommitRange { snapshot, start, count, pinned_sha };
        let target = route(&window, &remote, &windows);
        return remote_routing::read(target, &repo_path, operation)
            .await?
            .into_commit_range()
            .map_err(IpcError::from);
    }
    let service = Arc::clone(history.inner());
    dispatch::run_history_query(
        repo_path.clone(),
        GitOperationKind::IndexedRead,
        move |admission| service.range(&admission, &snapshot, start, count, pinned_sha.as_deref()),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_graph_date_map(
    repo_path: String,
    snapshot: String,
    job: JobId,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<GraphDateMapOutcome, IpcError> {
    if remote_routing::is_remote(&repo_path)? {
        let operation = ReadOperation::GraphDateMap { snapshot };
        let result = remote_routing::read_job(
            route(&window, &remote, &windows),
            &repo_path,
            operation.clone(),
            Some(job),
        )
        .await
        .and_then(|result| {
            result.validate_indexed_history(&operation).map_err(IpcError::from)?;
            result.into_graph_date_map().map_err(IpcError::from)
        });
        return classify_graph_date_map_read(result);
    }
    let service = Arc::clone(history.inner());
    let result = dispatch::run_history_query_job(
        repo_path,
        GitOperationKind::IndexedRead,
        Some(job),
        move |admission| {
            service.runtime_service().graph_date_map(&admission.runtime_admission()?, &snapshot)
        },
    )
    .await;
    classify_graph_date_map_read(result)
}

pub fn classify_graph_date_map_read(
    result: Result<GraphDateMap, IpcError>,
) -> Result<GraphDateMapOutcome, IpcError> {
    match result {
        Ok(map) => Ok(GraphDateMapOutcome::Ready(map)),
        Err(error) => match graph_insight_loss(&error) {
            Some(reason) => Ok(GraphDateMapOutcome::Unavailable { reason }),
            None => Err(error),
        },
    }
}

#[tauri::command]
#[specta::specta]
pub async fn get_graph_date_selection(
    repo_path: String,
    request: GraphDateSelectionRequest,
    job: JobId,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<GraphDateSelectionOutcome, IpcError> {
    let GraphDateSelectionRequest { snapshot, from_timestamp, to_timestamp } = request;
    if remote_routing::is_remote(&repo_path)? {
        let operation =
            ReadOperation::GraphDateSelection { snapshot, from_timestamp, to_timestamp };
        let result = remote_routing::read_job(
            route(&window, &remote, &windows),
            &repo_path,
            operation.clone(),
            Some(job),
        )
        .await
        .and_then(|result| {
            result.validate_indexed_history(&operation).map_err(IpcError::from)?;
            result.into_graph_date_selection().map_err(IpcError::from)
        });
        return classify_graph_date_selection_read(result);
    }
    let service = Arc::clone(history.inner());
    let result = dispatch::run_history_query_job(
        repo_path,
        GitOperationKind::IndexedRead,
        Some(job),
        move |admission| {
            service.runtime_service().graph_date_selection(
                &admission.runtime_admission()?,
                &snapshot,
                from_timestamp,
                to_timestamp,
            )
        },
    )
    .await;
    classify_graph_date_selection_read(result)
}

pub fn classify_graph_date_selection_read(
    result: Result<GraphDateSelection, IpcError>,
) -> Result<GraphDateSelectionOutcome, IpcError> {
    match result {
        Ok(selection) => Ok(GraphDateSelectionOutcome::Ready(selection)),
        Err(error) => match graph_insight_loss(&error) {
            Some(reason) => Ok(GraphDateSelectionOutcome::Unavailable { reason }),
            None => Err(error),
        },
    }
}

#[tauri::command]
#[specta::specta]
pub async fn get_graph_heat_range(
    repo_path: String,
    request: GraphHeatRangeRequest,
    job: JobId,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<GraphHeatRangeOutcome, IpcError> {
    let GraphHeatRangeRequest { snapshot, start, count, metric } = request;
    if remote_routing::is_remote(&repo_path)? {
        let operation = ReadOperation::GraphHeatRange { snapshot, start, count, metric };
        let result = remote_routing::read_job(
            route(&window, &remote, &windows),
            &repo_path,
            operation.clone(),
            Some(job),
        )
        .await
        .and_then(|result| {
            result.validate_indexed_history(&operation).map_err(IpcError::from)?;
            result.into_graph_heat_range().map_err(IpcError::from)
        });
        return classify_graph_heat_read(result);
    }
    let service = Arc::clone(history.inner());
    let result = dispatch::run_history_query_job(
        repo_path,
        GitOperationKind::IndexedRead,
        Some(job),
        move |admission| {
            let runtime_admission = admission.runtime_admission()?;
            service.runtime_service().graph_heat_range(
                &runtime_admission,
                &snapshot,
                start,
                count,
                metric,
                &|| runtime_admission.checkpoint(),
            )
        },
    )
    .await;
    classify_graph_heat_read(result)
}

pub fn classify_graph_heat_read(
    result: Result<GraphHeatRange, IpcError>,
) -> Result<GraphHeatRangeOutcome, IpcError> {
    match result {
        Ok(range) => Ok(GraphHeatRangeOutcome::Ready(range)),
        Err(error) => match graph_insight_loss(&error) {
            Some(reason) => Ok(GraphHeatRangeOutcome::Unavailable { reason }),
            None => Err(error),
        },
    }
}

fn graph_insight_loss(error: &IpcError) -> Option<GraphInsightUnavailableReason> {
    match insight_loss(error) {
        Some(InsightLoss::Repository) => Some(GraphInsightUnavailableReason::Repository),
        Some(InsightLoss::RemoteSession) => Some(GraphInsightUnavailableReason::RemoteSession),
        None => None,
    }
}
