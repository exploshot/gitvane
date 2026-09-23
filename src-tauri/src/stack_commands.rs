// see NGG-374: typed IPC commands and background jobs for stack operations.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use shared_errors::Error;
use shared_types::{
    ConfirmStackSubmissionRequest, ForeignStackTool, JobId, Stack, StackBackupRestore,
    StackCheckoutRefresh, StackEdge, StackId, StackImportOutcome, StackImportPreview,
    StackMembershipChoice, StackMergeDetection, StackMergeProviderHint, StackNavigationView,
    StackOperation, StackOperationId, StackPreview, StackProviderProjection, StackReconciliation,
    StackSubmissionPreview, StackSubmissionPreviewRequest, StackSubmissionReceipt,
};
use tauri::{Manager, State};

use crate::error::IpcError;
use crate::ipc::dispatch::CredentialSource;
use crate::ipc::dispatch::{self, GitOperationKind, JobContext};
use crate::provider_commands::ProviderService;
use crate::remote_connections::routing::RemoteRoute;
use crate::remote_connections::service::RemoteConnectionService;
use crate::remote_connections::RemoteWindowRegistry;
use crate::stack_convert::{
    stack_import_record_for, stack_to_stored, stack_with_import_to_dto,
    stored_stack_operation_to_dto,
};
use crate::stack_journal::{block_on, SqlStackOperationJournal};

const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not valid UTF-8";
const CLOCK_OPERATION: &str = "stack_restack_clock";
const UNREPRESENTABLE_TIMESTAMP: &str = "current time does not fit in a stored timestamp";
const STACK_RESTACK_WORKTREE_DIR_NAME: &str = "ngg-stack-restack";
const LIST_STACKS_COMMAND: &str = "list_stacks_for_repository";
const GET_STACK_COMMAND: &str = "get_stack";
const PREVIEW_STACK_RESTACK_COMMAND: &str = "preview_stack_restack";
const APPLY_STACK_RESTACK_COMMAND: &str = "apply_stack_restack";
const GET_STACK_OPERATION_COMMAND: &str = "get_stack_operation";
const CONTINUE_STACK_RESTACK_COMMAND: &str = "continue_stack_restack";
const SKIP_STACK_RESTACK_COMMAND: &str = "skip_stack_restack_node";
const ABORT_STACK_RESTACK_COMMAND: &str = "abort_stack_restack";
const RESTORE_STACK_BACKUP_COMMAND: &str = "restore_stack_backup";
const REFRESH_STACK_RESTORE_CHECKOUTS_COMMAND: &str = "refresh_stack_restore_checkouts";
const STACK_NOT_FOUND: &str = "stack is not present in the local store";
const STACK_RECORD_VANISHED: &str = "stack record vanished between list and import lookup";
const STACK_OPERATION_NOT_FOUND: &str = "stack operation is not present in the local store";
const STACK_MUTATION_CANCELLED: &str = "cancelled before the stack mutation began writing";
const CREATE_STACK_COMMAND: &str = "create_stack";
const UPDATE_STACK_COMMAND: &str = "update_stack";
const REPARENT_STACK_COMMAND: &str = "reparent_stack_onto_merged_upstream";
const DELETE_STACK_COMMAND: &str = "delete_stack";
const RECONCILE_STACK_COMMAND: &str = "reconcile_stack";
const GET_STACK_PROVIDER_PROJECTION_COMMAND: &str = "get_stack_provider_projection";
const GET_STACK_NAVIGATION_VIEW_COMMAND: &str = "get_stack_navigation_view";
const CONFIRM_STACK_IMPORT_COMMAND: &str = "confirm_stack_import";
const IMPORTED_PROVENANCE_EXPECTED: &str = "import plan holds a stack without imported provenance";
const STACK_STORE_UNAVAILABLE: &str = "stack SQL store is not registered with the application";
// see NGG-417: keep the N most recently updated operations' restore refs per
// stack; older ones are pruned after each restack step that can create one.
const STACK_RESTORE_POINT_RETENTION_PER_STACK: usize = 5;

fn stack_store(window: &tauri::Window) -> Result<Arc<store::SqlStore>, IpcError> {
    window
        .try_state::<Arc<store::SqlStore>>()
        .map(|state| Arc::clone(state.inner()))
        .ok_or_else(|| Error::Ipc { detail: STACK_STORE_UNAVAILABLE.to_string() }.into())
}

pub(crate) fn path_to_utf8_owned(path: &Path) -> shared_errors::Result<String> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })
}

fn now_unix_ms() -> shared_errors::Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::Validation { reason: format!("{CLOCK_OPERATION}: {error}") })?;
    i64::try_from(elapsed.as_millis())
        .map_err(|_| Error::Validation { reason: UNREPRESENTABLE_TIMESTAMP.to_string() })
}

fn generate_stack_operation_id() -> shared_errors::Result<StackOperationId> {
    let record_id = store::RecordId::generate()?;
    Ok(StackOperationId::new(record_id.as_str().to_string()))
}

fn validated_stack(
    repo_path: &str,
    stack: &Stack,
) -> shared_errors::Result<git_engine::ValidatedStack> {
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    git_engine::validate_stack(stack, &repository)
}

struct RestackWorkspace {
    repo_path: String,
    repository_identity: String,
    worktree_root: PathBuf,
}

fn restack_workspace(canonical: &Path) -> shared_errors::Result<RestackWorkspace> {
    let repo_path = path_to_utf8_owned(canonical)?;
    let identity_path = git_engine::repository_identity(&repo_path)?;
    let repository_identity = path_to_utf8_owned(&identity_path)?;
    let worktree_root = identity_path.join(STACK_RESTACK_WORKTREE_DIR_NAME);
    Ok(RestackWorkspace { repo_path, repository_identity, worktree_root })
}

// see NGG-417: ids beyond the retention window are stale; each caller
// deletes them via git_engine inside its own chokepoint closure.
fn stale_stack_restore_point_ids(
    store: &store::SqlStore,
    stack_id: &str,
    repository_identity: &str,
) -> shared_errors::Result<BTreeSet<String>> {
    let ids = block_on(store.list_stack_operation_ids_for_stack(
        stack_id.to_string(),
        repository_identity.to_string(),
    ))?;
    Ok(ids
        .into_iter()
        .skip(STACK_RESTORE_POINT_RETENTION_PER_STACK)
        .map(|id| id.as_str().to_string())
        .collect())
}

fn load_stack_operation(
    store: &store::SqlStore,
    repository_identity: &str,
    operation_id: &str,
    command: &'static str,
) -> shared_errors::Result<StackOperation> {
    let record_id = store::RecordId::parse(operation_id)?;
    let record = block_on(store.find_stack_operation(record_id, repository_identity.to_string()))?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::STACK_OPERATION_TABLE,
            detail: format!("{command}: {STACK_OPERATION_NOT_FOUND}: {operation_id}"),
        })?;
    stored_stack_operation_to_dto(record)
}

fn load_operation_stack(
    store: &store::SqlStore,
    repository_identity: &str,
    operation: &StackOperation,
    command: &'static str,
) -> shared_errors::Result<Stack> {
    let stack_id = operation.stack_id.as_str().to_string();
    let with_import =
        block_on(store.load_stack_with_import(stack_id.clone(), repository_identity.to_string()))?
            .ok_or_else(|| Error::RecordNotFound {
                table: store::STACK_TABLE,
                detail: format!("{command}: {STACK_NOT_FOUND}: {stack_id}"),
            })?;
    stack_with_import_to_dto(with_import)
}

struct StoredOperationsInFlight<'s> {
    store: &'s store::SqlStore,
    repository_identity: &'s str,
}

impl git_engine::StackOperationsInFlight for StoredOperationsInFlight<'_> {
    fn in_flight_operation(
        &self,
        stack_id: &StackId,
    ) -> shared_errors::Result<Option<StackOperationId>> {
        let found = block_on(self.store.stack_operation_in_flight(
            self.repository_identity.to_string(),
            stack_id.as_str().to_string(),
        ))?;
        Ok(found.map(StackOperationId::new))
    }
}

pub trait StackRestackCancellationSource: Send + Sync {
    fn requested(&self, job_context: &JobContext) -> shared_errors::Result<bool>;
}

struct JobCancellationFlag;

impl StackRestackCancellationSource for JobCancellationFlag {
    fn requested(&self, job_context: &JobContext) -> shared_errors::Result<bool> {
        job_context.cancellation_requested()
    }
}

pub const NODE_BOUNDARY_CANCELLATION: &dyn StackRestackCancellationSource = &JobCancellationFlag;

struct NodeBoundaryCancellation<'a> {
    job_context: &'a JobContext,
    source: &'static dyn StackRestackCancellationSource,
}

impl git_engine::StackRestackCancellation for NodeBoundaryCancellation<'_> {
    fn cancellation_requested(&self) -> shared_errors::Result<bool> {
        self.source.requested(self.job_context)
    }
}

fn restack_cancelled(error: &Error) -> bool {
    matches!(error, Error::Stack { reason: shared_errors::StackRejection::RestackCancelled { .. } })
}

fn check_not_cancelled(job_context: &JobContext, job: &JobId) -> shared_errors::Result<()> {
    if job_context.cancellation_requested()? {
        return Err(Error::JobCancelled {
            query_key: job.query_key.clone(),
            sequence: job.sequence,
            reason: STACK_MUTATION_CANCELLED.to_string(),
        });
    }
    Ok(())
}

fn verify_stack_repository_identity(
    stack: &Stack,
    repository_identity: &str,
    command: &'static str,
) -> shared_errors::Result<()> {
    if stack.repository_identity != repository_identity {
        return Err(Error::Stack {
            reason: shared_errors::StackRejection::RepositoryIdentityMismatch {
                command: command.to_string(),
                expected: repository_identity.to_string(),
                actual: stack.repository_identity.clone(),
            },
        });
    }
    Ok(())
}

fn stacks_for_membership_check(
    store: &store::SqlStore,
    repository_identity: &str,
    excluding_id: &str,
) -> shared_errors::Result<Vec<Stack>> {
    Ok(stacks_for_repository(store, repository_identity)?
        .into_iter()
        .filter(|stack| stack.id.as_str() != excluding_id)
        .collect())
}

fn stacks_for_repository(
    store: &store::SqlStore,
    repository_identity: &str,
) -> shared_errors::Result<Vec<Stack>> {
    let records = block_on(store.list_stacks_for_repository(repository_identity.to_string()))?;
    let mut stacks = Vec::with_capacity(records.len());
    for record in records {
        let with_import = if matches!(record.provenance, store::StackProvenanceRecord::Imported) {
            let stack_id = record.id.clone();
            block_on(
                store.load_stack_with_import(stack_id.clone(), repository_identity.to_string()),
            )?
            .ok_or_else(|| Error::RecordNotFound {
                table: store::STACK_TABLE,
                detail: format!("{STACK_RECORD_VANISHED}: {stack_id}"),
            })?
        } else {
            store::StackWithImport { stack: record, import: None }
        };
        stacks.push(stack_with_import_to_dto(with_import)?);
    }
    Ok(stacks)
}

pub async fn list_stacks_for_repository_impl(
    store: &store::SqlStore,
    repo_path: String,
) -> Result<Vec<Stack>, IpcError> {
    let identity_path = dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<PathBuf> { Ok(identity_path) },
    )
    .await?;
    let repository_identity = path_to_utf8_owned(&identity_path).map_err(IpcError::from)?;
    let records = store
        .list_stacks_for_repository(repository_identity.clone())
        .await
        .map_err(IpcError::from)?;
    let mut stacks = Vec::with_capacity(records.len());
    for record in records {
        let with_import = if matches!(record.provenance, store::StackProvenanceRecord::Imported) {
            let stack_id = record.id.clone();
            store
                .load_stack_with_import(stack_id.clone(), repository_identity.clone())
                .await
                .map_err(IpcError::from)?
                .ok_or_else(|| {
                    IpcError::not_found(format!(
                        "{LIST_STACKS_COMMAND}: {STACK_RECORD_VANISHED}: {stack_id}"
                    ))
                })?
        } else {
            store::StackWithImport { stack: record, import: None }
        };
        stacks.push(stack_with_import_to_dto(with_import).map_err(IpcError::from)?);
    }
    Ok(stacks)
}

pub async fn get_stack_impl(
    store: &store::SqlStore,
    repo_path: String,
    stack_id: String,
) -> Result<Stack, IpcError> {
    let identity_path = dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<PathBuf> { Ok(identity_path) },
    )
    .await?;
    let repository_identity = path_to_utf8_owned(&identity_path).map_err(IpcError::from)?;
    let with_import = store
        .load_stack_with_import(stack_id.clone(), repository_identity)
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| {
            IpcError::not_found(format!("{GET_STACK_COMMAND}: {STACK_NOT_FOUND}: {stack_id}"))
        })?;
    stack_with_import_to_dto(with_import).map_err(IpcError::from)
}

pub async fn preview_stack_restack_impl(
    repo_path: String,
    stack: Stack,
) -> Result<StackPreview, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| {
            let repository_identity = path_to_utf8_owned(&identity_path)?;
            verify_stack_repository_identity(
                &stack,
                &repository_identity,
                PREVIEW_STACK_RESTACK_COMMAND,
            )?;
            let validated = validated_stack(&target, &stack)?;
            git_engine::preview_restack(
                &target,
                &validated,
                git_engine::STACK_RESTACK_MAX_REPLAY_COMMITS,
            )
        },
    )
    .await
}

pub async fn apply_stack_restack_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    repo_path: String,
    stack: Stack,
    preview: StackPreview,
    job: JobId,
    cancellation: &'static dyn StackRestackCancellationSource,
) -> Result<StackOperation, IpcError> {
    let job_marker = job.clone();
    dispatch::run_resumable_repository_stack_mutation(
        route,
        repo_path,
        Some(job),
        move |canonical, job_context| {
            check_not_cancelled(&job_context, &job_marker)?;
            let workspace = restack_workspace(&canonical)?;
            verify_stack_repository_identity(
                &stack,
                &workspace.repository_identity,
                APPLY_STACK_RESTACK_COMMAND,
            )?;
            let validated = validated_stack(&workspace.repo_path, &stack)?;
            let mut siblings = stacks_for_membership_check(
                &store,
                &workspace.repository_identity,
                stack.id.as_str(),
            )?;
            siblings.push(stack.clone());
            git_engine::validate_stack_membership(&siblings)?;
            let operation_id = generate_stack_operation_id()?;
            let timestamp = now_unix_ms()?;
            let created_at =
                match block_on(store.load_stack(
                    stack.id.as_str().to_string(),
                    workspace.repository_identity.clone(),
                ))? {
                    Some(existing) => existing.created_at_unix_ms,
                    None => timestamp,
                };
            let record = stack_to_stored(&stack, created_at, timestamp)?;
            match stack_import_record_for(&stack) {
                Some(import) => block_on(store.import_stack(record, import))?,
                None => block_on(store.write_stack(record))?,
            }
            check_not_cancelled(&job_context, &job_marker)?;
            let context = git_engine::StackRestackContext {
                repo_path: &workspace.repo_path,
                worktree_root: &workspace.worktree_root,
                now_unix_ms: timestamp,
                synthetic_anchor_max_commits: git_engine::STACK_RESTACK_MAX_REPLAY_COMMITS,
            };
            let mut journal = SqlStackOperationJournal::new(
                Arc::clone(&store),
                workspace.repository_identity.clone(),
            );
            let boundary =
                NodeBoundaryCancellation { job_context: &job_context, source: cancellation };
            match git_engine::apply_restack(
                context,
                &operation_id,
                &validated,
                &preview,
                &boundary,
                &mut journal,
            ) {
                Err(error) if restack_cancelled(&error) => {
                    job_context.complete_safe_point_cancellation()?;
                    Err(error)
                }
                Ok(operation) => {
                    let stale_restore_points = stale_stack_restore_point_ids(
                        &store,
                        stack.id.as_str(),
                        &workspace.repository_identity,
                    )?;
                    if !stale_restore_points.is_empty() {
                        git_engine::delete_restore_points(
                            &workspace.repo_path,
                            &stale_restore_points,
                        )?;
                    }
                    Ok(operation)
                }
                outcome => outcome,
            }
        },
    )
    .await
}

pub async fn continue_stack_restack_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    repo_path: String,
    operation_id: String,
    branch_name: String,
    job: JobId,
) -> Result<StackOperation, IpcError> {
    let job_marker = job.clone();
    dispatch::run_repository_stack_mutation(
        route,
        repo_path,
        Some(job),
        move |canonical, job_context| {
            check_not_cancelled(&job_context, &job_marker)?;
            let workspace = restack_workspace(&canonical)?;
            let operation = load_stack_operation(
                &store,
                &workspace.repository_identity,
                &operation_id,
                CONTINUE_STACK_RESTACK_COMMAND,
            )?;
            let stack = load_operation_stack(
                &store,
                &workspace.repository_identity,
                &operation,
                CONTINUE_STACK_RESTACK_COMMAND,
            )?;
            let validated = validated_stack(&workspace.repo_path, &stack)?;
            check_not_cancelled(&job_context, &job_marker)?;
            let context = git_engine::StackRestackContext {
                repo_path: &workspace.repo_path,
                worktree_root: &workspace.worktree_root,
                now_unix_ms: now_unix_ms()?,
                synthetic_anchor_max_commits: git_engine::STACK_RESTACK_MAX_REPLAY_COMMITS,
            };
            let mut journal = SqlStackOperationJournal::new(
                Arc::clone(&store),
                workspace.repository_identity.clone(),
            );
            let outcome = git_engine::continue_restack(
                context,
                &validated,
                &operation,
                &branch_name,
                &mut journal,
            )?;
            let stale_restore_points = stale_stack_restore_point_ids(
                &store,
                stack.id.as_str(),
                &workspace.repository_identity,
            )?;
            if !stale_restore_points.is_empty() {
                git_engine::delete_restore_points(&workspace.repo_path, &stale_restore_points)?;
            }
            Ok(outcome)
        },
    )
    .await
}

pub async fn skip_stack_restack_node_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    repo_path: String,
    operation_id: String,
    branch_name: String,
    job: JobId,
) -> Result<StackOperation, IpcError> {
    let job_marker = job.clone();
    dispatch::run_repository_stack_mutation(
        route,
        repo_path,
        Some(job),
        move |canonical, job_context| {
            check_not_cancelled(&job_context, &job_marker)?;
            let workspace = restack_workspace(&canonical)?;
            let operation = load_stack_operation(
                &store,
                &workspace.repository_identity,
                &operation_id,
                SKIP_STACK_RESTACK_COMMAND,
            )?;
            let stack = load_operation_stack(
                &store,
                &workspace.repository_identity,
                &operation,
                SKIP_STACK_RESTACK_COMMAND,
            )?;
            let validated = validated_stack(&workspace.repo_path, &stack)?;
            check_not_cancelled(&job_context, &job_marker)?;
            let context = git_engine::StackRestackContext {
                repo_path: &workspace.repo_path,
                worktree_root: &workspace.worktree_root,
                now_unix_ms: now_unix_ms()?,
                synthetic_anchor_max_commits: git_engine::STACK_RESTACK_MAX_REPLAY_COMMITS,
            };
            let mut journal = SqlStackOperationJournal::new(
                Arc::clone(&store),
                workspace.repository_identity.clone(),
            );
            let outcome = git_engine::skip_restack_node(
                context,
                &validated,
                &operation,
                &branch_name,
                &mut journal,
            )?;
            let stale_restore_points = stale_stack_restore_point_ids(
                &store,
                stack.id.as_str(),
                &workspace.repository_identity,
            )?;
            if !stale_restore_points.is_empty() {
                git_engine::delete_restore_points(&workspace.repo_path, &stale_restore_points)?;
            }
            Ok(outcome)
        },
    )
    .await
}

pub async fn abort_stack_restack_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    repo_path: String,
    operation_id: String,
    job: JobId,
) -> Result<StackOperation, IpcError> {
    let job_marker = job.clone();
    dispatch::run_repository_stack_mutation(
        route,
        repo_path,
        Some(job),
        move |canonical, job_context| {
            check_not_cancelled(&job_context, &job_marker)?;
            let workspace = restack_workspace(&canonical)?;
            let operation = load_stack_operation(
                &store,
                &workspace.repository_identity,
                &operation_id,
                ABORT_STACK_RESTACK_COMMAND,
            )?;
            let stack = load_operation_stack(
                &store,
                &workspace.repository_identity,
                &operation,
                ABORT_STACK_RESTACK_COMMAND,
            )?;
            let validated = validated_stack(&workspace.repo_path, &stack)?;
            let context = git_engine::StackRestackContext {
                repo_path: &workspace.repo_path,
                worktree_root: &workspace.worktree_root,
                now_unix_ms: now_unix_ms()?,
                synthetic_anchor_max_commits: git_engine::STACK_RESTACK_MAX_REPLAY_COMMITS,
            };
            let mut journal = SqlStackOperationJournal::new(store, workspace.repository_identity);
            git_engine::abort_restack(context, &validated, &operation, &mut journal)
        },
    )
    .await
}

pub async fn restore_stack_backup_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    repo_path: String,
    operation_id: String,
    job: JobId,
) -> Result<StackBackupRestore, IpcError> {
    let job_marker = job.clone();
    dispatch::run_repository_stack_mutation(
        route,
        repo_path,
        Some(job),
        move |canonical, job_context| {
            check_not_cancelled(&job_context, &job_marker)?;
            let workspace = restack_workspace(&canonical)?;
            let operation = load_stack_operation(
                &store,
                &workspace.repository_identity,
                &operation_id,
                RESTORE_STACK_BACKUP_COMMAND,
            )?;
            let stack = load_operation_stack(
                &store,
                &workspace.repository_identity,
                &operation,
                RESTORE_STACK_BACKUP_COMMAND,
            )?;
            let validated = validated_stack(&workspace.repo_path, &stack)?;
            let in_flight = StoredOperationsInFlight {
                store: store.as_ref(),
                repository_identity: &workspace.repository_identity,
            };
            git_engine::restore_stack_backup(
                &workspace.repo_path,
                &validated,
                &operation,
                &in_flight,
            )
        },
    )
    .await
}

// see NGG-426: the confirmed way out of a partly applied restore; it moves no
// ref and only discards a linked worktree's stale tree.
pub async fn refresh_stack_restore_checkouts_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    repo_path: String,
    operation_id: String,
    job: JobId,
) -> Result<StackCheckoutRefresh, IpcError> {
    let job_marker = job.clone();
    dispatch::run_repository_stack_mutation(
        route,
        repo_path,
        Some(job),
        move |canonical, job_context| {
            check_not_cancelled(&job_context, &job_marker)?;
            let workspace = restack_workspace(&canonical)?;
            let operation = load_stack_operation(
                &store,
                &workspace.repository_identity,
                &operation_id,
                REFRESH_STACK_RESTORE_CHECKOUTS_COMMAND,
            )?;
            let stack = load_operation_stack(
                &store,
                &workspace.repository_identity,
                &operation,
                REFRESH_STACK_RESTORE_CHECKOUTS_COMMAND,
            )?;
            let validated = validated_stack(&workspace.repo_path, &stack)?;
            let in_flight = StoredOperationsInFlight {
                store: store.as_ref(),
                repository_identity: &workspace.repository_identity,
            };
            git_engine::refresh_stack_restore_checkouts(
                &workspace.repo_path,
                &validated,
                &operation,
                &in_flight,
            )
        },
    )
    .await
}

pub async fn get_stack_operation_impl(
    store: &store::SqlStore,
    repo_path: String,
    operation_id: String,
) -> Result<StackOperation, IpcError> {
    let identity_path = dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<PathBuf> { Ok(identity_path) },
    )
    .await?;
    let repository_identity = path_to_utf8_owned(&identity_path).map_err(IpcError::from)?;
    let record_id = store::RecordId::parse(&operation_id).map_err(IpcError::from)?;
    let record = store
        .find_stack_operation(record_id, repository_identity)
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| {
            IpcError::not_found(format!(
                "{GET_STACK_OPERATION_COMMAND}: {STACK_OPERATION_NOT_FOUND}: {operation_id}"
            ))
        })?;
    stored_stack_operation_to_dto(record).map_err(IpcError::from)
}

pub async fn list_incomplete_stack_operations_impl(
    store: &store::SqlStore,
    repo_path: String,
) -> Result<Vec<StackOperation>, IpcError> {
    let identity_path = dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<PathBuf> { Ok(identity_path) },
    )
    .await?;
    let repository_identity = path_to_utf8_owned(&identity_path).map_err(IpcError::from)?;
    let records = store
        .list_incomplete_stack_operations(repository_identity)
        .await
        .map_err(IpcError::from)?;
    let mut operations = Vec::with_capacity(records.len());
    for record in records {
        operations.push(stored_stack_operation_to_dto(record).map_err(IpcError::from)?);
    }
    Ok(operations)
}

pub async fn list_recoverable_stack_operations_impl(
    store: &store::SqlStore,
    repo_path: String,
) -> Result<Vec<StackOperation>, IpcError> {
    let identity_path = dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<PathBuf> { Ok(identity_path) },
    )
    .await?;
    let repository_identity = path_to_utf8_owned(&identity_path).map_err(IpcError::from)?;
    let records = store
        .list_recoverable_stack_operations(repository_identity)
        .await
        .map_err(IpcError::from)?;
    let mut operations = Vec::with_capacity(records.len());
    for record in records {
        operations.push(stored_stack_operation_to_dto(record).map_err(IpcError::from)?);
    }
    Ok(operations)
}

pub async fn create_stack_impl(
    store: Arc<store::SqlStore>,
    repo_path: String,
    stack: Stack,
) -> Result<Stack, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_stack_mutation(
        None,
        repo_path,
        None,
        move |canonical, _context| -> shared_errors::Result<Stack> {
            let repository_identity = restack_workspace(&canonical)?.repository_identity;
            verify_stack_repository_identity(&stack, &repository_identity, CREATE_STACK_COMMAND)?;
            validated_stack(&target, &stack)?;
            let stack_id = stack.id.as_str().to_string();
            let existing =
                block_on(store.load_stack(stack_id.clone(), repository_identity.clone()))?;
            if existing.is_some() {
                return Err(Error::Stack {
                    reason: shared_errors::StackRejection::StackAlreadyExists {
                        command: CREATE_STACK_COMMAND.to_string(),
                        stack_id,
                    },
                });
            }
            let mut siblings =
                stacks_for_membership_check(&store, &repository_identity, &stack_id)?;
            siblings.push(stack.clone());
            git_engine::validate_stack_membership(&siblings)?;
            let timestamp = now_unix_ms()?;
            let record = stack_to_stored(&stack, timestamp, timestamp)?;
            match stack_import_record_for(&stack) {
                Some(import) => block_on(store.import_stack(record, import))?,
                None => block_on(store.write_stack(record))?,
            }
            Ok(stack)
        },
    )
    .await
}

pub async fn preview_stack_import_impl(
    store: Arc<store::SqlStore>,
    repo_path: String,
    tool: ForeignStackTool,
) -> Result<Option<StackImportPreview>, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<Option<StackImportPreview>> {
            let repository_identity = path_to_utf8_owned(&identity_path)?;
            if git_engine::detect_foreign_stack(&target, tool)?.is_none() {
                return Ok(None);
            }
            let existing_stacks = stacks_for_repository(&store, &repository_identity)?;
            let request = git_engine::ForeignStackImportRequest {
                repo_path: &target,
                tool,
                repository_identity: &repository_identity,
            };
            git_engine::preview_foreign_stack_import(&request, &existing_stacks, now_unix_ms()?)
                .map(Some)
        },
    )
    .await
}

pub async fn confirm_stack_import_impl(
    store: Arc<store::SqlStore>,
    repo_path: String,
    tool: ForeignStackTool,
    preview: StackImportPreview,
    choices: Vec<StackMembershipChoice>,
) -> Result<StackImportOutcome, IpcError> {
    dispatch::run_repository_stack_mutation(
        None,
        repo_path,
        None,
        move |canonical, _context| -> shared_errors::Result<StackImportOutcome> {
            let workspace = restack_workspace(&canonical)?;
            let existing_stacks = stacks_for_repository(&store, &workspace.repository_identity)?;
            let request = git_engine::ForeignStackImportRequest {
                repo_path: &workspace.repo_path,
                tool,
                repository_identity: &workspace.repository_identity,
            };
            let imported_at = now_unix_ms()?;
            let plan = git_engine::confirm_foreign_stack_import(
                &request,
                &existing_stacks,
                &preview,
                &choices,
                imported_at,
            )?;
            let application = stack_import_application(
                &store,
                &workspace.repository_identity,
                &plan.imported_stacks,
                &plan.rewritten_existing_stacks,
                &plan.emptied_existing_stack_ids,
                imported_at,
            )?;
            block_on(store.apply_stack_import(application))?;
            Ok(StackImportOutcome {
                record: plan.record,
                imported_stacks: plan.imported_stacks,
                rewritten_stacks: plan.rewritten_existing_stacks,
                removed_stack_ids: plan.emptied_existing_stack_ids,
            })
        },
    )
    .await
}

fn stack_import_application(
    store: &store::SqlStore,
    repository_identity: &str,
    imported_stacks: &[Stack],
    rewritten_stacks: &[Stack],
    removed_stack_ids: &[StackId],
    timestamp: i64,
) -> shared_errors::Result<store::StackImportApplication> {
    let mut imported = Vec::with_capacity(imported_stacks.len());
    for stack in imported_stacks {
        let created_at =
            stack_created_at(store, stack.id.as_str(), repository_identity, timestamp)?;
        let record = stack_to_stored(stack, created_at, timestamp)?;
        let import = stack_import_record_for(stack).ok_or_else(|| Error::Validation {
            reason: format!(
                "{CONFIRM_STACK_IMPORT_COMMAND}: {IMPORTED_PROVENANCE_EXPECTED}: {}",
                stack.id.as_str()
            ),
        })?;
        imported.push(store::StackImportWrite { stack: record, import });
    }
    let mut rewritten = Vec::with_capacity(rewritten_stacks.len());
    for stack in rewritten_stacks {
        let created_at =
            stack_created_at(store, stack.id.as_str(), repository_identity, timestamp)?;
        rewritten.push(stack_to_stored(stack, created_at, timestamp)?);
    }
    Ok(store::StackImportApplication {
        repository_identity: repository_identity.to_string(),
        imported,
        rewritten,
        removed_stack_ids: removed_stack_ids.iter().map(|id| id.as_str().to_string()).collect(),
    })
}

fn stack_created_at(
    store: &store::SqlStore,
    stack_id: &str,
    repository_identity: &str,
    fallback_unix_ms: i64,
) -> shared_errors::Result<i64> {
    let existing =
        block_on(store.load_stack(stack_id.to_string(), repository_identity.to_string()))?;
    match existing {
        Some(record) => Ok(record.created_at_unix_ms),
        None => Ok(fallback_unix_ms),
    }
}

pub async fn update_stack_impl(
    store: Arc<store::SqlStore>,
    repo_path: String,
    stack: Stack,
) -> Result<Stack, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_stack_mutation(
        None,
        repo_path,
        None,
        move |canonical, _context| -> shared_errors::Result<Stack> {
            let repository_identity = restack_workspace(&canonical)?.repository_identity;
            verify_stack_repository_identity(&stack, &repository_identity, UPDATE_STACK_COMMAND)?;
            validated_stack(&target, &stack)?;
            let stack_id = stack.id.as_str().to_string();
            let existing =
                block_on(store.load_stack(stack_id.clone(), repository_identity.clone()))?
                    .ok_or_else(|| Error::RecordNotFound {
                        table: store::STACK_TABLE,
                        detail: format!("{UPDATE_STACK_COMMAND}: {STACK_NOT_FOUND}: {stack_id}"),
                    })?;
            let mut siblings =
                stacks_for_membership_check(&store, &repository_identity, &stack_id)?;
            siblings.push(stack.clone());
            git_engine::validate_stack_membership(&siblings)?;
            let updated_at = now_unix_ms()?;
            let record = stack_to_stored(&stack, existing.created_at_unix_ms, updated_at)?;
            match stack_import_record_for(&stack) {
                Some(import) => block_on(store.import_stack(record, import))?,
                None => block_on(store.write_stack(record))?,
            }
            Ok(stack)
        },
    )
    .await
}

pub async fn delete_stack_impl(
    store: Arc<store::SqlStore>,
    repo_path: String,
    stack_id: String,
) -> Result<(), IpcError> {
    dispatch::run_repository_stack_mutation(
        None,
        repo_path,
        None,
        move |canonical, _context| -> shared_errors::Result<()> {
            let workspace = restack_workspace(&canonical)?;
            // see NGG-417: stack_operation rows are never FK'd to stack (they
            // survive deletion for audit/history), so git refs under this
            // stack's restore scopes need explicit, separate cleanup here.
            let operation_ids: BTreeSet<String> =
                block_on(store.list_stack_operation_ids_for_stack(
                    stack_id.clone(),
                    workspace.repository_identity.clone(),
                ))?
                .into_iter()
                .map(|id| id.as_str().to_string())
                .collect();
            if !operation_ids.is_empty() {
                git_engine::delete_restore_points(&workspace.repo_path, &operation_ids)?;
            }
            let deleted =
                block_on(store.delete_stack(stack_id.clone(), workspace.repository_identity))?;
            if !deleted {
                return Err(Error::RecordNotFound {
                    table: store::STACK_TABLE,
                    detail: format!("{DELETE_STACK_COMMAND}: {STACK_NOT_FOUND}: {stack_id}"),
                });
            }
            Ok(())
        },
    )
    .await
}

pub async fn reconcile_stack_impl(
    repo_path: String,
    stack: Stack,
) -> Result<Vec<StackReconciliation>, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<Vec<StackReconciliation>> {
            let repository_identity = path_to_utf8_owned(&identity_path)?;
            verify_stack_repository_identity(
                &stack,
                &repository_identity,
                RECONCILE_STACK_COMMAND,
            )?;
            let repository =
                git_engine::StackRepository::open(&target, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
            let validated = git_engine::validate_stack(&stack, &repository)?;
            repository.reconcile(&validated)
        },
    )
    .await
}

pub async fn get_stack_provider_projection_impl(
    repo_path: String,
    stack: Stack,
) -> Result<StackProviderProjection, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<StackProviderProjection> {
            let repository_identity = path_to_utf8_owned(&identity_path)?;
            verify_stack_repository_identity(
                &stack,
                &repository_identity,
                GET_STACK_PROVIDER_PROJECTION_COMMAND,
            )?;
            let validated = validated_stack(&target, &stack)?;
            Ok(git_engine::project_for_providers(&validated))
        },
    )
    .await
}

pub async fn get_stack_navigation_view_impl(
    repo_path: String,
    stack: Stack,
    branch_name: String,
) -> Result<StackNavigationView, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<StackNavigationView> {
            let repository_identity = path_to_utf8_owned(&identity_path)?;
            verify_stack_repository_identity(
                &stack,
                &repository_identity,
                GET_STACK_NAVIGATION_VIEW_COMMAND,
            )?;
            let repository =
                git_engine::StackRepository::open(&target, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
            let validated = git_engine::validate_stack(&stack, &repository)?;
            repository.navigation_view(&validated, &branch_name)
        },
    )
    .await
}

pub async fn detect_stack_merge_impl(
    repo_path: String,
    parent_tip_oid: String,
    fork_oid: String,
    upstream_tip_oid: String,
    provider_hint: StackMergeProviderHint,
) -> Result<StackMergeDetection, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| -> shared_errors::Result<StackMergeDetection> {
            let detector = git_engine::StackMergeDetector::open(
                &target,
                git_engine::STACK_MERGE_DETECTION_MAX_COMMITS,
            )?;
            detector.detect(&parent_tip_oid, &fork_oid, &upstream_tip_oid, provider_hint)
        },
    )
    .await
}

pub async fn reparent_stack_onto_merged_upstream_impl(
    store: Arc<store::SqlStore>,
    repo_path: String,
    stack_id: String,
    edge: StackEdge,
    upstream_branch: String,
    recorded_parent_tip_oid: String,
    detection: StackMergeDetection,
) -> Result<Stack, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_stack_mutation(
        None,
        repo_path,
        None,
        move |canonical, _context| -> shared_errors::Result<Stack> {
            let repository_identity = restack_workspace(&canonical)?.repository_identity;
            let existing = block_on(
                store.load_stack_with_import(stack_id.clone(), repository_identity.clone()),
            )?
            .ok_or_else(|| Error::RecordNotFound {
                table: store::STACK_TABLE,
                detail: format!("{REPARENT_STACK_COMMAND}: {STACK_NOT_FOUND}: {stack_id}"),
            })?;
            let created_at = existing.stack.created_at_unix_ms;
            let mut stack = stack_with_import_to_dto(existing)?;
            let mut matches = stack.edges.iter_mut().filter(|candidate| **candidate == edge);
            let stored_edge = match (matches.next(), matches.next()) {
                (Some(stored_edge), None) => stored_edge,
                _ => {
                    return Err(Error::Stack {
                        reason: shared_errors::StackRejection::ReparentEdgeMismatch {
                            stack_id,
                            child_branch: edge.child_branch.clone(),
                        },
                    })
                }
            };
            let detector = git_engine::StackMergeDetector::open(
                &target,
                git_engine::STACK_MERGE_DETECTION_MAX_COMMITS,
            )?;
            detector.validate_reparent_target(&edge.child_branch, &upstream_branch)?;
            let observed = detector.verified_reparent_detection(
                &edge,
                &upstream_branch,
                &recorded_parent_tip_oid,
                &detection,
            )?;
            *stored_edge =
                git_engine::reparent_onto_merged_upstream(&edge, &upstream_branch, &observed)?;
            validated_stack(&target, &stack)?;
            let mut siblings =
                stacks_for_membership_check(&store, &repository_identity, &stack_id)?;
            siblings.push(stack.clone());
            git_engine::validate_stack_membership(&siblings)?;
            let record = stack_to_stored(&stack, created_at, now_unix_ms()?)?;
            match stack_import_record_for(&stack) {
                Some(import) => block_on(store.import_stack(record, import))?,
                None => block_on(store.write_stack(record))?,
            }
            Ok(stack)
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_stacks_for_repository(
    repo_path: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<Stack>, IpcError> {
    list_stacks_for_repository_impl(store.inner(), repo_path).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_stack(
    repo_path: String,
    stack_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Stack, IpcError> {
    get_stack_impl(store.inner(), repo_path, stack_id).await
}

#[tauri::command]
#[specta::specta]
pub async fn preview_stack_restack(
    repo_path: String,
    stack: Stack,
) -> Result<StackPreview, IpcError> {
    preview_stack_restack_impl(repo_path, stack).await
}

#[tauri::command]
#[specta::specta]
pub async fn apply_stack_restack(
    repo_path: String,
    stack: Stack,
    preview: StackPreview,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<StackOperation, IpcError> {
    let store = stack_store(&window)?;
    apply_stack_restack_impl(
        crate::ipc::route(&window, &remote, &windows),
        store,
        repo_path,
        stack,
        preview,
        job,
        NODE_BOUNDARY_CANCELLATION,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn preview_stack_submission(
    request: StackSubmissionPreviewRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    credentials: State<'_, Arc<dyn CredentialSource>>,
) -> Result<StackSubmissionPreview, IpcError> {
    crate::stack_submission::preview_stack_submission_impl(
        store.inner(),
        provider.inner(),
        credentials.inner(),
        request,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn confirm_stack_submission(
    request: ConfirmStackSubmissionRequest,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
    provider: State<'_, Arc<ProviderService>>,
    credentials: State<'_, Arc<dyn CredentialSource>>,
) -> Result<StackSubmissionReceipt, IpcError> {
    let store = stack_store(&window)?;
    crate::stack_submission::confirm_stack_submission_impl(
        crate::ipc::route(&window, &remote, &windows),
        store,
        Arc::clone(provider.inner()),
        Arc::clone(credentials.inner()),
        request,
        job,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn continue_stack_restack(
    repo_path: String,
    operation_id: String,
    branch_name: String,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<StackOperation, IpcError> {
    let store = stack_store(&window)?;
    continue_stack_restack_impl(
        crate::ipc::route(&window, &remote, &windows),
        store,
        repo_path,
        operation_id,
        branch_name,
        job,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn skip_stack_restack_node(
    repo_path: String,
    operation_id: String,
    branch_name: String,
    job: JobId,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<StackOperation, IpcError> {
    let store = stack_store(&window)?;
    skip_stack_restack_node_impl(
        crate::ipc::route(&window, &remote, &windows),
        store,
        repo_path,
        operation_id,
        branch_name,
        job,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn abort_stack_restack(
    repo_path: String,
    operation_id: String,
    job: JobId,
    store: State<'_, Arc<store::SqlStore>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<StackOperation, IpcError> {
    abort_stack_restack_impl(
        crate::ipc::route(&window, &remote, &windows),
        store.inner().clone(),
        repo_path,
        operation_id,
        job,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn restore_stack_backup(
    repo_path: String,
    operation_id: String,
    job: JobId,
    store: State<'_, Arc<store::SqlStore>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<StackBackupRestore, IpcError> {
    restore_stack_backup_impl(
        crate::ipc::route(&window, &remote, &windows),
        store.inner().clone(),
        repo_path,
        operation_id,
        job,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn refresh_stack_restore_checkouts(
    repo_path: String,
    operation_id: String,
    job: JobId,
    store: State<'_, Arc<store::SqlStore>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<StackCheckoutRefresh, IpcError> {
    refresh_stack_restore_checkouts_impl(
        crate::ipc::route(&window, &remote, &windows),
        store.inner().clone(),
        repo_path,
        operation_id,
        job,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_stack_operation(
    repo_path: String,
    operation_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<StackOperation, IpcError> {
    get_stack_operation_impl(store.inner(), repo_path, operation_id).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_incomplete_stack_operations(
    repo_path: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<StackOperation>, IpcError> {
    list_incomplete_stack_operations_impl(store.inner(), repo_path).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_recoverable_stack_operations(
    repo_path: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<StackOperation>, IpcError> {
    list_recoverable_stack_operations_impl(store.inner(), repo_path).await
}

#[tauri::command]
#[specta::specta]
pub async fn create_stack(
    repo_path: String,
    stack: Stack,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Stack, IpcError> {
    create_stack_impl(store.inner().clone(), repo_path, stack).await
}

#[tauri::command]
#[specta::specta]
pub async fn update_stack(
    repo_path: String,
    stack: Stack,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Stack, IpcError> {
    update_stack_impl(store.inner().clone(), repo_path, stack).await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_stack(
    repo_path: String,
    stack_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<(), IpcError> {
    delete_stack_impl(store.inner().clone(), repo_path, stack_id).await
}

#[tauri::command]
#[specta::specta]
pub async fn preview_stack_import(
    repo_path: String,
    tool: ForeignStackTool,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Option<StackImportPreview>, IpcError> {
    preview_stack_import_impl(store.inner().clone(), repo_path, tool).await
}

#[tauri::command]
#[specta::specta]
pub async fn confirm_stack_import(
    repo_path: String,
    tool: ForeignStackTool,
    preview: StackImportPreview,
    choices: Vec<StackMembershipChoice>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<StackImportOutcome, IpcError> {
    confirm_stack_import_impl(store.inner().clone(), repo_path, tool, preview, choices).await
}

#[tauri::command]
#[specta::specta]
pub async fn reconcile_stack(
    repo_path: String,
    stack: Stack,
) -> Result<Vec<StackReconciliation>, IpcError> {
    reconcile_stack_impl(repo_path, stack).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_stack_provider_projection(
    repo_path: String,
    stack: Stack,
) -> Result<StackProviderProjection, IpcError> {
    get_stack_provider_projection_impl(repo_path, stack).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_stack_navigation_view(
    repo_path: String,
    stack: Stack,
    branch_name: String,
) -> Result<StackNavigationView, IpcError> {
    get_stack_navigation_view_impl(repo_path, stack, branch_name).await
}

#[tauri::command]
#[specta::specta]
pub async fn detect_stack_merge(
    repo_path: String,
    parent_tip_oid: String,
    fork_oid: String,
    upstream_tip_oid: String,
    provider_hint: StackMergeProviderHint,
) -> Result<StackMergeDetection, IpcError> {
    detect_stack_merge_impl(repo_path, parent_tip_oid, fork_oid, upstream_tip_oid, provider_hint)
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn reparent_stack_onto_merged_upstream(
    window: tauri::Window,
    repo_path: String,
    stack_id: String,
    edge: StackEdge,
    upstream_branch: String,
    recorded_parent_tip_oid: String,
    detection: StackMergeDetection,
) -> Result<Stack, IpcError> {
    reparent_stack_onto_merged_upstream_impl(
        stack_store(&window)?,
        repo_path,
        stack_id,
        edge,
        upstream_branch,
        recorded_parent_tip_oid,
        detection,
    )
    .await
}
