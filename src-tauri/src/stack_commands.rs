use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use gitvane_core::stack_commands::{STACK_SERVICES, StackExecutionScope};
use gitvane_core::stack_import_binding::{
    ImportProviderFuture, ImportProviderObservations, StackImportProviderAccount,
    StackImportProviderRepository, StackImportProviderSource, import_provider_observations,
    validate_import_preview_hints,
};
use providers::contract::dto::ChangeRequest;
use providers::contract::identity::{RepositoryIdentity, RepositoryLocator};
use providers::transport::origin::InstanceOrigin;
use shared_errors::Error;
use shared_types::DroppedEntityChange;
use shared_types::{
    ConfirmStackSubmissionRequest, ForeignStackTool, JobId, Stack, StackBackupRestore,
    StackBranchSummary, StackCheckoutRefresh, StackEdge, StackImportOutcome, StackImportPreview,
    StackListing, StackMembershipChoice, StackMergeDetection, StackMergeProviderHint,
    StackNavigationView, StackOperation, StackPreview, StackProviderProjection,
    StackReconciliation, StackRestorePoint, StackSubmissionPreview, StackSubmissionPreviewRequest,
    StackSubmissionReceipt, WorktreeOverlapReport,
};
use tauri::State;

use crate::error::IpcError;
use crate::ipc::dispatch::RepositoryCredentials;
use crate::ipc::dispatch::{self, GitOperationKind};
use crate::local_command_support::store_with_reason;
use crate::provider_commands::ProviderService;
use crate::remote_connections::RemoteWindowRegistry;
use crate::remote_connections::routing::RemoteRoute;
use crate::remote_connections::service::RemoteConnectionService;

const STACK_STORE_UNAVAILABLE: &str = "stack SQL store is not registered with the application";
const STACK_BRANCH_SUMMARY_STALE: &str = "stack changed; refresh before reading branch details";
const OVERLAP_PATH_NOT_UTF8: &str = "worktree path is not valid UTF-8";

#[derive(serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CreateStackRequest {
    pub display_name: String,
    pub trunk_branch: String,
    pub initial_branch: String,
}

static OVERLAP_COORDINATOR: OnceLock<workspace_runtime::overlap::OverlapCoordinator> =
    OnceLock::new();
impl StackImportProviderSource for ProviderService {
    fn accounts(&self) -> ImportProviderFuture<'_, Vec<StackImportProviderAccount>> {
        Box::pin(async move {
            let listing = std::ops::Deref::deref(self).accounts().await?;
            let mut accounts = Vec::new();
            for account in listing.accounts {
                let origin = InstanceOrigin::parse(&account.web_origin)?;
                accounts.push(StackImportProviderAccount {
                    connection_id: account.connection_id,
                    provider: account.kind,
                    account_id: account.provider_account_id,
                    host: origin.host().to_string(),
                    origin_port: origin.port(),
                });
            }
            Ok(accounts)
        })
    }

    fn repository<'a>(
        &'a self,
        connection_id: &'a str,
        locator: &'a RepositoryLocator,
    ) -> ImportProviderFuture<'a, StackImportProviderRepository> {
        Box::pin(async move {
            let connection = self.connection(connection_id).await?;
            let summary = connection.adapter.repository(locator).await?;
            let identity = RepositoryIdentity::new(
                connection.adapter.scope().clone(),
                summary.remote_id.clone(),
                locator.clone(),
            );
            Ok(StackImportProviderRepository { identity, summary })
        })
    }

    fn request<'a>(
        &'a self,
        connection_id: &'a str,
        identity: &'a RepositoryIdentity,
        number: u64,
    ) -> ImportProviderFuture<'a, ChangeRequest> {
        Box::pin(async move {
            let connection = self.connection(connection_id).await?;
            connection.adapter.request(identity, number).await
        })
    }
}

fn stack_store(window: &tauri::Window) -> Result<Arc<store::SqlStore>, IpcError> {
    store_with_reason(window, STACK_STORE_UNAVAILABLE)
}

pub use gitvane_core::stack_commands::{
    NODE_BOUNDARY_CANCELLATION, StackRestackCancellationSource,
};

pub(crate) fn path_to_utf8_owned(path: &Path) -> shared_errors::Result<String> {
    gitvane_core::stack_commands::path_to_utf8_owned(path)
}

fn stack_read_error(error: Error) -> IpcError {
    match error {
        Error::RecordNotFound { detail, .. } => IpcError::not_found(detail),
        other => IpcError::from(other),
    }
}

pub async fn list_stacks_for_repository_impl(
    store: &store::SqlStore,
    repo_path: String,
) -> Result<StackListing, IpcError> {
    let discovery_path = repo_path.clone();
    let admitted = dispatch::run_repository_identity_operation(
        repo_path.clone(),
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<(PathBuf, StackListing)> {
            let identity = gitvane_core::stack_commands::path_to_utf8_owned(&identity_path)?;
            let discovery =
                gitvane_core::stack_commands::discover_stack_listing(&discovery_path, &identity)?;
            Ok((identity_path, discovery))
        },
    )
    .await;
    let (identity, discovery) = match admitted {
        Ok(admitted) => admitted,
        Err(error) if error.code == crate::error::IpcErrorCode::RepositoryPathUnavailable => {
            let path = match shared_types::endpoint::parse_repository_endpoint(&repo_path)
                .map_err(IpcError::from)?
            {
                shared_types::RepositoryEndpoint::Local { path } => path,
                shared_types::RepositoryEndpoint::Remote { .. } => return Err(error),
            };
            match dispatch::repository_scope()
                .granted_common_for_path(&path)
                .map_err(IpcError::from)?
            {
                Some(identity) => {
                    (identity, gitvane_core::stack_commands::unavailable_stack_discovery())
                }
                None => return Err(error),
            }
        }
        Err(error) => return Err(error),
    };
    gitvane_core::stack_commands::list_stacks_from_discovery_impl(
        &STACK_SERVICES,
        store,
        identity,
        discovery,
    )
    .await
    .map_err(stack_read_error)
}

pub async fn adopt_stack_candidate_impl(
    store: Arc<store::SqlStore>,
    repo_path: String,
    candidate_id: String,
    into_stack_id: Option<String>,
) -> Result<Stack, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, context| {
        gitvane_core::stack_commands::adopt_stack_candidate_impl(
            &STACK_SERVICES,
            store,
            target,
            candidate_id,
            into_stack_id,
            canonical,
            &context,
        )
    })
    .await
}

async fn list_stacks_with_identity(
    store: &store::SqlStore,
    repo_path: String,
    kind: GitOperationKind,
) -> Result<(PathBuf, StackListing), IpcError> {
    let discovery_path = repo_path.clone();
    let (identity_path, discovery) = dispatch::run_repository_identity_operation(
        repo_path,
        kind,
        move |identity_path| -> shared_errors::Result<(PathBuf, StackListing)> {
            let identity = gitvane_core::stack_commands::path_to_utf8_owned(&identity_path)?;
            let discovery =
                gitvane_core::stack_commands::discover_stack_listing(&discovery_path, &identity)?;
            Ok((identity_path, discovery))
        },
    )
    .await?;
    let stacks = gitvane_core::stack_commands::list_stacks_from_discovery_impl(
        &STACK_SERVICES,
        store,
        identity_path.clone(),
        discovery,
    )
    .await
    .map_err(stack_read_error)?;
    Ok((identity_path, stacks))
}

pub async fn stack_revision_impl(
    store: &store::SqlStore,
    repo_path: String,
) -> Result<i64, IpcError> {
    let identity_path = dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<PathBuf> { Ok(identity_path) },
    )
    .await?;
    let identity = path_to_utf8_owned(&identity_path).map_err(stack_read_error)?;
    store.stack_revision(identity).await.map_err(stack_read_error)
}

pub async fn list_dropped_entity_changes_impl(
    store: &store::SqlStore,
    repo_path: String,
    stack_id: String,
) -> Result<Vec<DroppedEntityChange>, IpcError> {
    let identity_path = dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<PathBuf> { Ok(identity_path) },
    )
    .await?;
    let identity = path_to_utf8_owned(&identity_path)?;
    store.list_dropped_entity_changes(identity, stack_id).await.map_err(IpcError::from)
}

pub async fn mark_dropped_entity_change_reviewed_impl(
    store: &store::SqlStore,
    repo_path: String,
    stack_id: String,
    id: i64,
) -> Result<bool, IpcError> {
    let identity_path = dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<PathBuf> { Ok(identity_path) },
    )
    .await?;
    let identity = path_to_utf8_owned(&identity_path)?;
    gitvane_core::stack_commands::mark_dropped_entity_change_reviewed_impl(
        store, identity, stack_id, id,
    )
    .await
    .map_err(IpcError::from)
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
    gitvane_core::stack_commands::get_stack_impl(&STACK_SERVICES, store, identity_path, stack_id)
        .await
        .map_err(stack_read_error)
}

pub async fn reconcile_stack_impl(
    repo_path: String,
    stack: Stack,
) -> Result<Vec<StackReconciliation>, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| {
            gitvane_core::stack_commands::reconcile_stack_impl(
                &STACK_SERVICES,
                target,
                stack,
                identity_path,
            )
        },
    )
    .await
}

pub async fn read_stack_branch_summaries_impl(
    repo_path: String,
    stack: Stack,
    store: &store::SqlStore,
) -> Result<Vec<StackBranchSummary>, IpcError> {
    let saved = get_stack_impl(store, repo_path.clone(), stack.id.as_str().to_string()).await?;
    if saved != stack {
        return Err(IpcError::from(Error::Validation {
            reason: STACK_BRANCH_SUMMARY_STALE.to_string(),
        }));
    }
    let cache_stack = saved.clone();
    let target = repo_path.clone();
    let mut rows =
        dispatch::run_repository_identity_operation(repo_path, GitOperationKind::Read, move |_| {
            gitvane_core::stack_commands::read_stack_branch_summaries_impl(&target, &saved)
        })
        .await?;
    gitvane_core::stack_commands::read_stack_pull_request_facts(store, &cache_stack, &mut rows)
        .await
        .map_err(IpcError::from)?;
    Ok(rows)
}

pub async fn update_stack_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    repo_path: String,
    stack: Stack,
    display_name: Option<String>,
) -> Result<Stack, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_stack_mutation(route, repo_path, None, move |canonical, context| {
        match display_name {
            Some(display_name) => gitvane_core::stack_commands::rename_stack_impl(
                &STACK_SERVICES,
                store,
                stack,
                display_name,
                canonical,
            ),
            None => gitvane_core::stack_commands::update_stack_impl(
                &STACK_SERVICES,
                store,
                target,
                stack,
                canonical,
                &context,
            ),
        }
    })
    .await
}

pub async fn create_stack_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    repo_path: String,
    display_name: String,
    trunk_branch: String,
    initial_branch: String,
) -> Result<Stack, IpcError> {
    dispatch::run_repository_stack_mutation(route, repo_path, None, move |canonical, context| {
        gitvane_core::stack_commands::create_named_stack_impl(
            &STACK_SERVICES,
            store,
            canonical,
            display_name,
            trunk_branch,
            initial_branch,
            &context,
        )
    })
    .await
}

pub async fn preview_stack_restack_impl(
    repo_path: String,
    stack: Stack,
) -> Result<StackPreview, IpcError> {
    preview_stack_subtree_restack_impl(repo_path, stack, None).await
}

pub async fn preview_stack_subtree_restack_impl(
    repo_path: String,
    stack: Stack,
    root_branch: Option<String>,
) -> Result<StackPreview, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| {
            gitvane_core::stack_commands::preview_stack_subtree_restack_impl(
                &STACK_SERVICES,
                target,
                stack,
                identity_path,
                root_branch,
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
            gitvane_core::stack_commands::apply_stack_restack_impl(
                StackExecutionScope { services: &STACK_SERVICES, store, canonical },
                stack,
                preview,
                job_marker,
                cancellation,
                &job_context,
            )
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
            gitvane_core::stack_commands::continue_stack_restack_impl(
                StackExecutionScope { services: &STACK_SERVICES, store, canonical },
                operation_id,
                branch_name,
                job_marker,
                &job_context,
            )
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
            gitvane_core::stack_commands::skip_stack_restack_node_impl(
                StackExecutionScope { services: &STACK_SERVICES, store, canonical },
                operation_id,
                branch_name,
                job_marker,
                &job_context,
            )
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
    let target = repo_path.clone();
    let job_marker = job.clone();
    dispatch::run_repository_stack_mutation(
        route,
        repo_path,
        Some(job),
        move |canonical, job_context| {
            gitvane_core::stack_commands::abort_stack_restack_impl(
                &STACK_SERVICES,
                store,
                target,
                operation_id,
                job_marker,
                canonical,
                &job_context,
            )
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
            gitvane_core::stack_commands::restore_stack_backup_impl(
                StackExecutionScope { services: &STACK_SERVICES, store, canonical },
                operation_id,
                job_marker,
                &job_context,
                None,
            )
        },
    )
    .await
}

pub async fn refresh_stack_restore_checkouts_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    repo_path: String,
    operation_id: String,
    job: JobId,
) -> Result<StackCheckoutRefresh, IpcError> {
    let target = repo_path.clone();
    let job_marker = job.clone();
    dispatch::run_repository_stack_mutation(
        route,
        repo_path,
        Some(job),
        move |canonical, job_context| {
            gitvane_core::stack_commands::refresh_stack_restore_checkouts_impl(
                &STACK_SERVICES,
                store,
                target,
                operation_id,
                job_marker,
                canonical,
                &job_context,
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
    gitvane_core::stack_commands::get_stack_operation_impl(
        &STACK_SERVICES,
        store,
        identity_path,
        operation_id,
    )
    .await
    .map_err(stack_read_error)
}

pub async fn recover_uncertain_stack_submission_impl(
    route: Option<RemoteRoute<'_>>,
    store: Arc<store::SqlStore>,
    credentials: Arc<dyn RepositoryCredentials>,
    repo_path: String,
    operation_id: String,
) -> Result<StackOperation, IpcError> {
    dispatch::run_repository_stack_mutation(route, repo_path, None, move |canonical, _| {
        dispatch::with_repository_credentials(credentials.as_ref(), &canonical, |source| {
            gitvane_core::stack_submission_recovery::recover_uncertain_submission(
                &store,
                &canonical,
                &operation_id,
                source,
            )
        })
    })
    .await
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
    gitvane_core::stack_commands::list_incomplete_stack_operations_impl(
        &STACK_SERVICES,
        store,
        identity_path,
    )
    .await
    .map_err(stack_read_error)
}

pub async fn list_recoverable_stack_operations_impl(
    store: &store::SqlStore,
    repo_path: String,
) -> Result<Vec<StackOperation>, IpcError> {
    let dispatch_path = repo_path.clone();
    let identity_path = dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |identity_path| -> shared_errors::Result<PathBuf> { Ok(identity_path) },
    )
    .await?;
    let candidates =
        gitvane_core::stack_commands::list_recoverable_stack_operation_candidates_impl(
            &STACK_SERVICES,
            store,
            identity_path,
        )
        .await
        .map_err(stack_read_error)?;
    let working_directory = PathBuf::from(&dispatch_path);
    dispatch::run_repository_operation(dispatch_path, GitOperationKind::Read, move || {
        gitvane_core::stack_commands::filter_recoverable_stack_operations_impl(
            &working_directory,
            candidates,
        )
    })
    .await
}

pub async fn list_stack_restore_points_impl(
    store: Arc<store::SqlStore>,
    repo_path: String,
) -> Result<Vec<StackRestorePoint>, IpcError> {
    let target = repo_path.clone();
    dispatch::run_repository_operation(repo_path, GitOperationKind::Read, move || {
        gitvane_core::stack_commands::list_stack_restore_points_impl(
            &STACK_SERVICES,
            store.as_ref(),
            &target,
        )
    })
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
            gitvane_core::stack_commands::preview_stack_import_impl(
                &STACK_SERVICES,
                store,
                target,
                tool,
                identity_path,
            )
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
    observations: ImportProviderObservations,
) -> Result<StackImportOutcome, IpcError> {
    dispatch::run_repository_stack_mutation(
        None,
        repo_path,
        None,
        move |canonical, _context| -> shared_errors::Result<StackImportOutcome> {
            gitvane_core::stack_commands::confirm_stack_import_impl(
                StackExecutionScope { services: &STACK_SERVICES, store, canonical },
                tool,
                preview,
                choices,
                observations,
                None,
            )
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
            gitvane_core::stack_commands::get_stack_provider_projection_impl(
                &STACK_SERVICES,
                target,
                stack,
                identity_path,
            )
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
            gitvane_core::stack_commands::get_stack_navigation_view_impl(
                &STACK_SERVICES,
                target,
                stack,
                branch_name,
                identity_path,
            )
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
        move |identity_path| -> shared_errors::Result<StackMergeDetection> {
            gitvane_core::stack_commands::detect_stack_merge_impl(
                &STACK_SERVICES,
                target,
                parent_tip_oid,
                fork_oid,
                upstream_tip_oid,
                provider_hint,
                identity_path,
            )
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
            gitvane_core::stack_commands::reparent_stack_onto_merged_upstream_impl(
                StackExecutionScope { services: &STACK_SERVICES, store, canonical },
                target,
                gitvane_core::stack_commands::ReparentStackPlan {
                    stack_id,
                    edge,
                    upstream_branch,
                    recorded_parent_tip_oid,
                    detection,
                },
                None,
            )
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_stacks_for_repository(
    repo_path: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<StackListing, IpcError> {
    list_stacks_for_repository_impl(store.inner(), repo_path).await
}

#[tauri::command]
#[specta::specta]
pub async fn adopt_stack_candidate(
    repo_path: String,
    candidate_id: String,
    into_stack_id: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Stack, IpcError> {
    adopt_stack_candidate_impl(Arc::clone(store.inner()), repo_path, candidate_id, into_stack_id)
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_worktree_overlaps(
    repo_path: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<WorktreeOverlapReport, IpcError> {
    let pending = overlap_coordinator().begin(&repo_path).map_err(IpcError::from)?;
    let (identity, listing) = list_stacks_with_identity(
        store.inner(),
        repo_path.clone(),
        GitOperationKind::BackgroundRead,
    )
    .await?;
    let request = pending.request(&repo_path, identity).map_err(IpcError::from)?;
    let _assessment = request.enter().await.map_err(IpcError::from)?;
    let path = repo_path.clone();
    dispatch::run_repository_operation(repo_path, GitOperationKind::BackgroundRead, move || {
        let worktrees = git_engine::list_worktrees(&path)?;
        request.assess(&path, &worktrees, &listing.stacks)
    })
    .await
}

pub async fn evaluate_worktree_overlaps(
    repo_path: String,
    store: Arc<store::SqlStore>,
) -> Result<WorktreeOverlapReport, IpcError> {
    let pending = overlap_coordinator().begin(&repo_path).map_err(IpcError::from)?;
    let (identity, listing) = list_stacks_with_identity(
        store.as_ref(),
        repo_path.clone(),
        GitOperationKind::BackgroundRead,
    )
    .await?;
    let request = pending.request(&repo_path, identity).map_err(IpcError::from)?;
    let _assessment = request.enter().await.map_err(IpcError::from)?;
    dispatch::run_repository_workdir_operation(
        repo_path,
        GitOperationKind::BackgroundRead,
        move |path| {
            let path = path
                .to_str()
                .ok_or_else(|| Error::Validation { reason: OVERLAP_PATH_NOT_UTF8.to_owned() })?;
            let worktrees = git_engine::list_worktrees(path)?;
            request.assess(path, &worktrees, &listing.stacks)
        },
    )
    .await
}

pub fn cancel_worktree_overlaps(repo_path: &str) -> shared_errors::Result<()> {
    overlap_coordinator().invalidate(repo_path)
}

fn overlap_coordinator() -> &'static workspace_runtime::overlap::OverlapCoordinator {
    OVERLAP_COORDINATOR.get_or_init(workspace_runtime::overlap::OverlapCoordinator::default)
}

#[tauri::command]
#[specta::specta]
pub async fn stack_revision(
    repo_path: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<i64, IpcError> {
    stack_revision_impl(store.inner(), repo_path).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_dropped_entity_changes(
    repo_path: String,
    stack_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<DroppedEntityChange>, IpcError> {
    list_dropped_entity_changes_impl(store.inner(), repo_path, stack_id).await
}

#[tauri::command]
#[specta::specta]
pub async fn mark_dropped_entity_change_reviewed(
    repo_path: String,
    stack_id: String,
    id: i64,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<bool, IpcError> {
    mark_dropped_entity_change_reviewed_impl(store.inner(), repo_path, stack_id, id).await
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
pub async fn reconcile_stack(
    repo_path: String,
    stack: Stack,
) -> Result<Vec<StackReconciliation>, IpcError> {
    reconcile_stack_impl(repo_path, stack).await
}

#[tauri::command]
#[specta::specta]
pub async fn read_stack_branch_summaries(
    repo_path: String,
    stack: Stack,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<StackBranchSummary>, IpcError> {
    read_stack_branch_summaries_impl(repo_path, stack, store.inner()).await
}

#[tauri::command]
#[specta::specta]
pub async fn create_stack(
    repo_path: String,
    request: CreateStackRequest,
    store: State<'_, Arc<store::SqlStore>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Stack, IpcError> {
    create_stack_impl(
        crate::ipc::route(&window, &remote, &windows),
        Arc::clone(store.inner()),
        repo_path,
        request.display_name,
        request.trunk_branch,
        request.initial_branch,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn update_stack(
    repo_path: String,
    stack: Stack,
    display_name: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Stack, IpcError> {
    update_stack_impl(
        crate::ipc::route(&window, &remote, &windows),
        Arc::clone(store.inner()),
        repo_path,
        stack,
        display_name,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn preview_stack_restack(
    repo_path: String,
    stack: Stack,
    root_branch: Option<String>,
) -> Result<StackPreview, IpcError> {
    preview_stack_subtree_restack_impl(repo_path, stack, root_branch).await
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
    credentials: State<'_, Arc<dyn RepositoryCredentials>>,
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
    credentials: State<'_, Arc<dyn RepositoryCredentials>>,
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
pub async fn recover_uncertain_stack_submission(
    repo_path: String,
    operation_id: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
    credentials: State<'_, Arc<dyn RepositoryCredentials>>,
) -> Result<StackOperation, IpcError> {
    let store = stack_store(&window)?;
    recover_uncertain_stack_submission_impl(
        crate::ipc::route(&window, &remote, &windows),
        store,
        Arc::clone(credentials.inner()),
        repo_path,
        operation_id,
    )
    .await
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
pub async fn list_stack_restore_points(
    repo_path: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<StackRestorePoint>, IpcError> {
    list_stack_restore_points_impl(store.inner().clone(), repo_path).await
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
    provider: State<'_, Arc<ProviderService>>,
) -> Result<StackImportOutcome, IpcError> {
    validate_import_preview_hints(tool, &preview)?;
    let target = repo_path.clone();
    let remotes =
        dispatch::run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
            git_engine::list_remotes(&target)
        })
        .await?;
    let observations =
        import_provider_observations(provider.inner().as_ref(), &remotes, tool, &preview).await?;
    confirm_stack_import_impl(
        store.inner().clone(),
        repo_path,
        tool,
        preview,
        choices,
        observations,
    )
    .await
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
