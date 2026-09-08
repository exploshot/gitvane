use std::sync::Arc;

pub mod dispatch;
pub mod feedback;

use dispatch::{
    run_git_operation, run_repository_job, run_repository_operation, GitOperationKind, GrantSource,
};
use shared_types::{
    AppSettings, ApplicationIdentity, BranchCreateRequest, BranchDeleteRequest, BranchRef,
    BranchRenameRequest, CheckoutOutcome, CheckoutRequest, CommitIdentity, CommitIndexStatus,
    CommitNode, CommitOutcome, CommitRange, CommitRequest, ConflictResolution,
    DestructiveOperation, DiffContextRequest, DiffFile, DiffFileStats, DiffFileSummary, DiffLine,
    DiffTarget, FetchOutcome, FetchRequest, GraphPage, GraphPageRequest, GraphSeedFilter,
    HistoryEdit, HunkSelection, JobCancelRequest, JobId, JobProgress, MergeConflict,
    OperationConsequence, PatchApplyOutcome, PatchApplyRequest, PullOutcome, PullRequest,
    PullStatus, PushOutcome, PushRequest, RebaseExecution, RebasePause, RebasePlan, RebaseRecovery,
    RebaseRecoveryListing, RemoteEntry, RepositoryEndpoint, RepositoryStatus, ResetRequest,
    RevertRequest, StoreIdentity, SubmoduleInspection, SubmoduleListing, TagCreateOutcome,
    TagCreateRequest, WorkingFileRead, WorkingFileSave, WorkingFileSaveRequest, WorkspaceSession,
    Worktree, WorktreeLockRequest, WorktreeRemoveWithBranchRequest, WorktreeState,
    WorktreeViewState,
};
use tauri::State;
use tauri_plugin_dialog::DialogExt;

use crate::error::IpcError;
use crate::repository_watch::{
    RepositoryWatchRequest, RepositoryWatchService, RepositoryWatchSubscription,
};

const APPLICATION_NAME: &str = "GitVane";
const REPOSITORY_PICKER_TITLE: &str = "Open repository";
const REPOSITORY_PICKER_CHANNEL_CLOSED: &str = "the directory chooser closed without a result";
const REPOSITORY_SELECTION_NOT_A_PATH: &str =
    "the directory chooser returned a location that is not a filesystem path";
const OPEN_REPOSITORY_OPERATION: &str = "open_repository";
const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const OPEN_WORKDIR_FILE_FAILED: &str =
    "the file could not be opened with the system default application";
const REVEAL_WORKDIR_FILE_FAILED: &str =
    "the file could not be revealed in the system file manager";
const WATCH_OWNER_UNAVAILABLE: &str = "repository watcher owner could not be established";
const GRANT_RECOVERY_PREFIX: &str = "authorized repository record skipped";

#[tauri::command]
#[specta::specta]
pub async fn get_commit_graph(
    repo_path: String,
    seed_filter: Option<GraphSeedFilter>,
    graph_cache: State<'_, Arc<crate::graph_cache::GraphCacheService>>,
) -> Result<Vec<CommitNode>, IpcError> {
    let graph_cache = Arc::clone(graph_cache.inner());
    run_repository_operation(repo_path.clone(), GitOperationKind::HeavyRead, move || {
        let snapshot =
            git_engine::capture_commit_graph_refs_filtered(&repo_path, seed_filter.as_ref())?;
        graph_cache.load(&snapshot)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_branches(repo_path: String) -> Result<Vec<BranchRef>, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::list_branches(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn checkout_branch(
    repo_path: String,
    request: CheckoutRequest,
) -> Result<CheckoutOutcome, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::checkout_branch(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_repository_status(repo_path: String) -> Result<RepositoryStatus, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::get_repository_status(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_repository_change_token(repo_path: String) -> Result<String, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Refresh, move || {
        git_engine::get_repository_change_token(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_diff(repo_path: String, target: DiffTarget) -> Result<Vec<DiffFile>, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::HeavyRead, move || {
        git_engine::get_diff(&repo_path, &target)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_diff_files(
    repo_path: String,
    target: DiffTarget,
) -> Result<Vec<DiffFileSummary>, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::HeavyRead, move || {
        git_engine::list_diff_files(&repo_path, &target)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_diff_file_stats(
    repo_path: String,
    target: DiffTarget,
    paths: Vec<String>,
) -> Result<Vec<DiffFileStats>, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::get_diff_file_stats(&repo_path, &target, &paths)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_diff_file(
    repo_path: String,
    target: DiffTarget,
    path: String,
) -> Result<DiffFile, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::HeavyRead, move || {
        git_engine::get_diff_file(&repo_path, &target, &path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_diff_context(
    repo_path: String,
    request: DiffContextRequest,
) -> Result<Vec<DiffLine>, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::HeavyRead, move || {
        git_engine::get_diff_context(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn read_working_file(
    repo_path: String,
    path: String,
) -> Result<WorkingFileRead, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::read_working_file(&repo_path, &path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn save_working_file(
    repo_path: String,
    request: WorkingFileSaveRequest,
) -> Result<WorkingFileSave, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::save_working_file(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn stage_file(repo_path: String, path: String) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::stage_file(&repo_path, &path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn unstage_file(repo_path: String, path: String) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::unstage_file(&repo_path, &path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn ignore_file(repo_path: String, path: String) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::ignore_file(&repo_path, &path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn open_workdir_file(repo_path: String, path: String) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        let target = git_engine::resolve_workdir_file_for_open(&repo_path, &path)?;
        tauri_plugin_opener::open_path(target, None::<&str>).map_err(|error| {
            shared_errors::Error::Ipc { detail: format!("{OPEN_WORKDIR_FILE_FAILED}: {error}") }
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn reveal_workdir_file(repo_path: String, path: String) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        let target = git_engine::resolve_workdir_file(&repo_path, &path)?;
        tauri_plugin_opener::reveal_item_in_dir(target).map_err(|error| shared_errors::Error::Ipc {
            detail: format!("{REVEAL_WORKDIR_FILE_FAILED}: {error}"),
        })
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn stage_hunk(repo_path: String, selection: HunkSelection) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::stage_hunk(&repo_path, &selection)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn unstage_hunk(repo_path: String, selection: HunkSelection) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::unstage_hunk(&repo_path, &selection)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn discard_hunk(repo_path: String, selection: HunkSelection) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::discard_hunk(&repo_path, &selection)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn apply_patch(
    repo_path: String,
    request: PatchApplyRequest,
) -> Result<PatchApplyOutcome, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::apply_patch(&repo_path, request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn build_rebase_plan(
    repo_path: String,
    upstream_oid: String,
    head_oid: String,
) -> Result<RebasePlan, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::build_rebase_plan(&repo_path, &upstream_oid, &head_oid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn parse_rebase_plan(
    repo_path: String,
    plan: RebasePlan,
) -> Result<RebasePlan, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::parse_rebase_plan(&repo_path, plan)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn execute_rebase_plan(
    repo_path: String,
    plan: RebasePlan,
) -> Result<RebaseExecution, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::execute_rebase_plan(&repo_path, plan)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn continue_rebase_plan(
    repo_path: String,
    pause: RebasePause,
) -> Result<RebaseExecution, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::continue_rebase_plan(&repo_path, pause)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_merge_conflicts(repo_path: String) -> Result<Vec<MergeConflict>, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::get_merge_conflicts(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_merge_conflicts(
    repo_path: String,
    resolutions: Vec<ConflictResolution>,
) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::resolve_merge_conflicts(&repo_path, &resolutions)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_worktrees(repo_path: String) -> Result<Vec<Worktree>, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::list_worktrees(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn add_worktree(
    repo_path: String,
    name: String,
    worktree_path: String,
    branch_name: String,
) -> Result<WorktreeState, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::add_worktree(&repo_path, &name, &worktree_path, &branch_name)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_worktree(
    repo_path: String,
    worktree_path: String,
) -> Result<WorktreeState, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::remove_worktree(&repo_path, &worktree_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn set_worktree_lock(
    repo_path: String,
    request: WorktreeLockRequest,
) -> Result<WorktreeState, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::set_worktree_lock(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_worktree_with_branch(
    repo_path: String,
    request: WorktreeRemoveWithBranchRequest,
) -> Result<WorktreeState, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::remove_worktree_with_branch(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn prune_worktrees(repo_path: String) -> Result<Vec<Worktree>, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::prune_worktrees(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_worktree_state(
    repo_path: String,
    worktree_path: String,
) -> Result<WorktreeState, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::get_worktree_state(&repo_path, &worktree_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_commit_identity(repo_path: String) -> Result<Option<CommitIdentity>, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::get_commit_identity(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn create_commit(
    repo_path: String,
    request: CommitRequest,
) -> Result<CommitOutcome, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::create_commit(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn amend_commit(
    repo_path: String,
    request: CommitRequest,
) -> Result<CommitOutcome, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::amend_commit(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn reset_branch(
    repo_path: String,
    request: ResetRequest,
) -> Result<CommitOutcome, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::reset_branch(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn revert_commit(
    repo_path: String,
    request: RevertRequest,
) -> Result<CommitOutcome, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::revert_commit(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn apply_history_edit(
    repo_path: String,
    edit: HistoryEdit,
) -> Result<RebaseExecution, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::apply_history_edit(&repo_path, &edit)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn preview_destructive_operation(
    repo_path: String,
    operation: DestructiveOperation,
) -> Result<OperationConsequence, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::preview_destructive_operation(&repo_path, &operation)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn create_branch(
    repo_path: String,
    request: BranchCreateRequest,
) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::create_branch(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_branch(
    repo_path: String,
    request: BranchDeleteRequest,
) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::delete_branch(&repo_path, &request, false)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn rename_branch(
    repo_path: String,
    request: BranchRenameRequest,
) -> Result<(), IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::rename_branch(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn create_tag(
    repo_path: String,
    request: TagCreateRequest,
) -> Result<TagCreateOutcome, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::create_tag(&repo_path, &request)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_remotes(repo_path: String) -> Result<Vec<RemoteEntry>, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::list_remotes(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_remote(
    repo_path: String,
    request: FetchRequest,
    credentials: State<'_, Arc<dyn git_engine::CredentialSource>>,
) -> Result<FetchOutcome, IpcError> {
    let credentials = Arc::clone(credentials.inner());
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::fetch_remote(&repo_path, &request, credentials.as_ref())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn pull_branch(
    repo_path: String,
    request: PullRequest,
    job: JobId,
    credentials: State<'_, Arc<dyn git_engine::CredentialSource>>,
) -> Result<PullOutcome, IpcError> {
    let credentials = Arc::clone(credentials.inner());
    run_repository_job(
        repo_path.clone(),
        GitOperationKind::TransportMutation,
        job,
        move |context| {
            let failure = std::cell::RefCell::new(None);
            let outcome =
                git_engine::pull_branch(&repo_path, &request, credentials.as_ref(), &|| {
                    match context.cancellation_requested() {
                        Ok(requested) => requested,
                        Err(error) => {
                            *failure.borrow_mut() = Some(error);
                            true
                        }
                    }
                })?;
            if let Some(error) = failure.into_inner() {
                return Err(error);
            }
            if outcome.status == PullStatus::Cancelled {
                context.complete_transport_cancellation()?;
            }
            Ok(outcome)
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn push_branch(
    repo_path: String,
    request: PushRequest,
    credentials: State<'_, Arc<dyn git_engine::CredentialSource>>,
) -> Result<PushOutcome, IpcError> {
    let credentials = Arc::clone(credentials.inner());
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::push_branch(&repo_path, &request, credentials.as_ref())
    })
    .await
}

#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeViewRead {
    pub state: Option<shared_types::WorktreeViewState>,
    pub recovery: Option<crate::error::IpcError>,
}

#[tauri::command]
#[specta::specta]
pub async fn get_worktree_view_state(
    repo_path: String,
    store_handle: State<'_, Arc<store::StoreHandle>>,
) -> Result<WorktreeViewRead, IpcError> {
    let store = Arc::clone(store_handle.inner());
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        read_worktree_view_state(&repo_path, store.as_ref())
    })
    .await
}

fn read_worktree_view_state(
    repo_path: &str,
    store: &store::StoreHandle,
) -> shared_errors::Result<WorktreeViewRead> {
    let result = store::get_worktree_view_state(store, std::path::Path::new(repo_path))?;
    // NGG-206: rebind the alias only after canonical store validation.
    let state = result.state.map(|mut state| {
        state.worktree_path = repo_path.to_owned();
        state
    });
    Ok(WorktreeViewRead { state, recovery: result.recovery.map(IpcError::from) })
}

#[tauri::command]
#[specta::specta]
pub async fn save_worktree_view_state(
    view: WorktreeViewState,
    store_handle: State<'_, Arc<store::StoreHandle>>,
) -> Result<(), IpcError> {
    let store = Arc::clone(store_handle.inner());
    run_repository_operation(view.worktree_path.clone(), GitOperationKind::Read, move || {
        store::put_worktree_view_state(store.as_ref(), &view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_app_settings(
    store_handle: State<'_, Arc<store::StoreHandle>>,
) -> Result<AppSettings, IpcError> {
    match store::get_app_settings(store_handle.inner().as_ref())? {
        Some(settings) => Ok(settings),
        None => Ok(AppSettings::default()),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn save_app_settings(
    settings: AppSettings,
    store_handle: State<'_, Arc<store::StoreHandle>>,
) -> Result<(), IpcError> {
    store::put_app_settings(store_handle.inner().as_ref(), &settings)?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn get_workspace_session(
    store_handle: State<'_, Arc<store::StoreHandle>>,
) -> Result<Option<WorkspaceSession>, IpcError> {
    Ok(store::get_workspace_session(store_handle.inner().as_ref())?)
}

#[tauri::command]
#[specta::specta]
pub async fn save_workspace_session(
    session: WorkspaceSession,
    store_handle: State<'_, Arc<store::StoreHandle>>,
) -> Result<(), IpcError> {
    store::put_workspace_session(store_handle.inner().as_ref(), &session)?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn get_store_identity(
    store_handle: State<'_, Arc<store::StoreHandle>>,
) -> Result<StoreIdentity, IpcError> {
    Ok(store::store_identity(store_handle.inner().as_ref())?)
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
) -> Result<GraphPage, IpcError> {
    let pages = Arc::clone(pages.inner());
    run_repository_job(repo_path.clone(), GitOperationKind::HeavyRead, job, move |context| {
        context.checkpoint()?;
        if request.cursor.is_none() {
            let session = git_engine::GraphPageSession::capture_for_page(
                &repo_path,
                git_engine::GraphPageLimits::default(),
                request.limit,
                request.seed_filter.as_ref(),
                || context.checkpoint(),
            )?;
            let mut store = pages.lock().map_err(|_| shared_errors::Error::Ipc {
                detail: "graph page store lock poisoned".into(),
            })?;
            store.insert(session, request.limit)
        } else {
            let mut store = pages.lock().map_err(|_| shared_errors::Error::Ipc {
                detail: "graph page store lock poisoned".into(),
            })?;
            store.page(&repo_path, &request)
        }
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_job_progress(job: JobId) -> Result<JobProgress, IpcError> {
    dispatch::poll_job(&job)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_job(request: JobCancelRequest) -> Result<JobProgress, IpcError> {
    dispatch::cancel_job(&request)
}

#[tauri::command]
#[specta::specta]
pub async fn list_rebase_recoveries(repo_path: String) -> Result<RebaseRecoveryListing, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        git_engine::list_rebase_recoveries(&repo_path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn abort_rebase(
    repo_path: String,
    pause: RebasePause,
) -> Result<RebaseRecovery, IpcError> {
    run_repository_operation(repo_path.clone(), GitOperationKind::Mutation, move || {
        git_engine::abort_rebase(&repo_path, pause)
    })
    .await
}

fn begin_tab_subscription(
    service: &RepositoryWatchService,
    window: &str,
    tab_id: &str,
) -> shared_errors::Result<RepositoryWatchRequest> {
    if let Some(request) = service.begin_subscription(tab_id)? {
        return Ok(request);
    }
    service.reset_owner(window, tab_id)?;
    service
        .begin_subscription(tab_id)?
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
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        service.subscribe(request, &repo_path, generation)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn unwatch_repository(
    subscription: u32,
    tab_id: String,
    service: State<'_, Arc<RepositoryWatchService>>,
) -> Result<(), IpcError> {
    let service = Arc::clone(service.inner());
    run_git_operation(GitOperationKind::Read, move || service.unsubscribe(&tab_id, subscription))
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_submodules(repo_path: String, job: JobId) -> Result<SubmoduleListing, IpcError> {
    run_repository_job(repo_path.clone(), GitOperationKind::Read, job, move |context| {
        git_engine::list_submodules(&repo_path, || context.checkpoint())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn inspect_submodule(
    repo_path: String,
    submodule_path: String,
    job: JobId,
) -> Result<SubmoduleInspection, IpcError> {
    run_repository_job(repo_path.clone(), GitOperationKind::HeavyRead, job, move |context| {
        git_engine::inspect_submodule(&repo_path, &submodule_path, || context.checkpoint())
    })
    .await
}

#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryGrantView {
    pub identity: String,
    pub canonical_path: String,
    pub granted_at_unix_seconds: i64,
    pub active: bool,
}

#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryGrantList {
    pub grants: Vec<RepositoryGrantView>,
    pub unreadable_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepositoryScopeSeed {
    pub restored: usize,
    pub unavailable: usize,
    pub mismatched: usize,
    pub unreadable: usize,
}

pub fn seed_repository_scope(
    store: &store::StoreHandle,
) -> shared_errors::Result<RepositoryScopeSeed> {
    let load = store::load_authorized_repositories(store)?;
    let mut seed = RepositoryScopeSeed {
        restored: 0,
        unavailable: 0,
        mismatched: 0,
        unreadable: load.recoveries.len(),
    };
    for recovery in &load.recoveries {
        eprintln!("{GRANT_RECOVERY_PREFIX}: {recovery}");
    }
    for grant in load.grants {
        let canonical = std::path::PathBuf::from(&grant.canonical_path);
        match dispatch::restore_repository_grant(&grant.identity, &canonical)? {
            dispatch::RestoredGrant::Granted => seed.restored += 1,
            dispatch::RestoredGrant::Unavailable => seed.unavailable += 1,
            dispatch::RestoredGrant::IdentityMismatch => {
                store::remove_authorized_repository(store, &grant.identity)?;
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
    store_handle: State<'_, Arc<store::StoreHandle>>,
) -> Result<Option<RepositoryEndpoint>, IpcError> {
    let store = Arc::clone(store_handle.inner());
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog().file().set_title(REPOSITORY_PICKER_TITLE).pick_folder(move |selection| {
        let _ = sender.send(selection);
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
    let canonical = path.canonicalize().map_err(|error| shared_errors::Error::Repo {
        operation: OPEN_REPOSITORY_OPERATION,
        path: Some(path),
        detail: error.to_string(),
    })?;
    let canonical_text = canonical.to_str().ok_or_else(|| shared_errors::Error::Validation {
        reason: REPOSITORY_PATH_NOT_UTF8.to_string(),
    })?;
    let identity = dispatch::repository_identity_from_directory(&canonical)?;
    store::record_authorized_repository(store.as_ref(), identity.as_str(), canonical_text)?;
    dispatch::grant_repository_identity(identity, &canonical, GrantSource::UserDialog)?;
    Ok(Some(RepositoryEndpoint::Local { path: canonical }))
}

#[tauri::command]
#[specta::specta]
pub async fn list_repository_grants(
    store_handle: State<'_, Arc<store::StoreHandle>>,
) -> Result<RepositoryGrantList, IpcError> {
    Ok(repository_grant_list(store_handle.inner().as_ref())?)
}

pub fn repository_grant_list(
    store: &store::StoreHandle,
) -> shared_errors::Result<RepositoryGrantList> {
    let active = dispatch::granted_repository_identities()?;
    let load = store::load_authorized_repositories(store)?;
    let grants = load
        .grants
        .into_iter()
        .map(|grant| RepositoryGrantView {
            active: active.iter().any(|identity| identity == &grant.identity),
            identity: grant.identity,
            canonical_path: grant.canonical_path,
            granted_at_unix_seconds: grant.granted_at_unix_seconds,
        })
        .collect();
    Ok(RepositoryGrantList { grants, unreadable_count: load.recoveries.len() })
}

#[tauri::command]
#[specta::specta]
pub async fn revoke_repository_grant(
    identity: String,
    store_handle: State<'_, Arc<store::StoreHandle>>,
) -> Result<bool, IpcError> {
    Ok(revoke_repository_scope(store_handle.inner().as_ref(), &identity)?)
}

pub fn revoke_repository_scope(
    store: &store::StoreHandle,
    identity: &str,
) -> shared_errors::Result<bool> {
    let scoped = dispatch::remove_repository_grant(identity)?;
    let recorded = store::remove_authorized_repository(store, identity)?;
    Ok(scoped || recorded)
}

#[cfg(test)]
#[path = "../../tests/unit/worktree_view_state.rs"]
mod worktree_view_state_tests;

#[tauri::command]
#[specta::specta]
pub async fn get_commit_index_status(
    repo_path: String,
    seed_filter: Option<GraphSeedFilter>,
    retry_failed: bool,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
) -> Result<CommitIndexStatus, IpcError> {
    let admission = dispatch::admit_history(repo_path.clone()).await?;
    let service = Arc::clone(history.inner());
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        admission.checkpoint()?;
        let snapshot =
            git_engine::capture_commit_history_snapshot(&repo_path, seed_filter.as_ref(), || {
                admission.checkpoint()
            })?;
        service.start(repo_path, seed_filter, snapshot, admission, retry_failed)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_commit_range(
    repo_path: String,
    snapshot: String,
    start: u64,
    count: u32,
    history: State<'_, Arc<crate::history_index::HistoryIndexService>>,
) -> Result<CommitRange, IpcError> {
    let service = Arc::clone(history.inner());
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        service.range(&repo_path, &snapshot, start, count)
    })
    .await
}
