use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use shared_errors::Error;
use shared_types::{
    ForwardRepositoryLinkOutcome, ForwardRepositoryLinkResolution,
    RemoteBranchReviewUnavailableReason, RepositoryEndpoint, ResolveRemoteBranchReviewRequest,
    ResolveRemoteBranchReviewResolution, ReverseRepositoryLinkResolution,
    ReviewTabRepositoryResolution,
};
use tauri::State;
use workspace_runtime::reads::{ReadOperation, ReadServices};

use crate::error::{IpcError, IpcErrorCode};
use crate::ipc::dispatch::{
    GitOperationKind, admitted_worktree_for_common_directory, repository_scope,
    run_repository_identity_operation, run_repository_read, run_repository_stack_mutation,
};
use crate::ipc::route;
use crate::local_command_support::repository_path_str;
use crate::provider_commands::ProviderService;
use crate::remote_connections::RemoteWindowRegistry;
use crate::remote_connections::service::RemoteConnectionService;
type RemoteBranchReviewProviderTarget =
    gitvane_core::repository_provider_links::RemoteBranchReviewProviderTarget;
type RemoteBranchReviewSnapshot =
    gitvane_core::repository_provider_links::RemoteBranchReviewSnapshot;
type RemoteBranchReviewSnapshotOutcome =
    gitvane_core::repository_provider_links::RemoteBranchReviewSnapshotOutcome;

struct ReviewTabAdmission {
    store: Arc<store::SqlStore>,
}

#[derive(serde::Serialize)]
struct LinkMutationResult {
    #[serde(skip)]
    outcome: store::RepositoryProviderLinkOutcome,
}

impl gitvane_core::repository_provider_links::ReviewTabRepositoryAdmission for ReviewTabAdmission {
    fn worktree(&self, git_dir: &Path) -> Result<Option<String>, Error> {
        match admitted_worktree_for_common_directory(git_dir) {
            Ok(path) => repository_path_str(&path).map(|path| Some(path.to_string())),
            Err(Error::RepositoryNotInSession { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn discover(
        &self,
        repo_path: String,
        git_dir: String,
    ) -> gitvane_core::repository_provider_links::ReviewFuture<
        '_,
        gitvane_core::repository_provider_links::RepositoryLinkDiscovery,
        Error,
    > {
        Box::pin(async move {
            let target = repo_path.clone();
            run_repository_identity_operation(
                repo_path,
                GitOperationKind::Read,
                move |canonical_git_dir| {
                    gitvane_core::repository_provider_links::checked_repository_link_discovery(
                        Path::new(&target),
                        &canonical_git_dir,
                        Path::new(&git_dir),
                    )
                },
            )
            .await
            .map_err(IpcError::into_shared_error)
        })
    }

    fn discover_for_relink(
        &self,
        repo_path: String,
        git_dir: String,
    ) -> gitvane_core::repository_provider_links::ReviewFuture<
        '_,
        gitvane_core::repository_provider_links::RepositoryLinkDiscovery,
        Error,
    > {
        Box::pin(async move {
            let scope = repository_scope();
            gitvane_core::repository_provider_links::checked_relink_repository_link_discovery(
                scope,
                Path::new(&repo_path),
                Path::new(&git_dir),
            )
        })
    }

    fn persist<'a>(
        &'a self,
        _store: &'a store::SqlStore,
        repository: store::RepositoryRecord,
        provider_repository: store::ProviderRepositoryRecord,
        expected_link: Option<store::RepositoryProviderLinkRecord>,
        endpoint: gitvane_core::repository_provider_links::ProviderEndpoint,
        updated_at: i64,
    ) -> gitvane_core::repository_provider_links::ReviewFuture<
        'a,
        store::RepositoryProviderLinkOutcome,
        Error,
    > {
        let store = Arc::clone(&self.store);
        Box::pin(async move {
            let path = admitted_worktree_for_common_directory(Path::new(
                repository.canonical_git_dir.as_str(),
            ))?;
            let path = repository_path_str(&path)?.to_owned();
            run_repository_stack_mutation(None, path, None, move |canonical, context| {
                context.checkpoint()?;
                let identity = git_engine::repository_identity(repository_path_str(&canonical)?)?;
                if identity.as_path() != Path::new(repository.canonical_git_dir.as_str()) {
                    return Err(Error::Validation {
                        reason: gitvane_core::repository_provider_links::REVIEW_TAB_REPOSITORY_IDENTITY_CHANGED
                            .to_owned(),
                    });
                }
                let outcome = gitvane_core::stack_journal::block_on(
                    gitvane_core::repository_provider_links::persist_review_tab_link(
                        &store,
                        &ReviewTabAdmission { store: Arc::clone(&store) },
                        repository,
                        provider_repository,
                        expected_link,
                        &endpoint,
                        updated_at,
                    ),
                )?;
                Ok(LinkMutationResult { outcome })
            })
            .await
            .map(|result| result.outcome)
            .map_err(IpcError::into_shared_error)
        })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_repository_provider_link(
    repo_path: String,
    store: State<'_, Arc<store::SqlStore>>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<ForwardRepositoryLinkOutcome, IpcError> {
    let endpoint =
        shared_types::endpoint::parse_repository_endpoint(&repo_path).map_err(IpcError::from)?;
    if matches!(endpoint, RepositoryEndpoint::Remote { .. }) {
        let remotes = match run_repository_read(
            route(&window, &remote, &windows),
            repo_path,
            ReadOperation::ResolveRepositoryProviderLink {},
            ReadServices::default(),
            None,
        )
        .await
        {
            Ok(result) => result.into_resolve_repository_provider_link().map_err(IpcError::from)?,
            Err(error) => return repository_link_read_error(error),
        };
        return gitvane_core::repository_provider_links::resolve_remote_forward_link(
            store.inner(),
            &remotes,
        )
        .await
        .map_err(IpcError::from);
    }
    let outcome =
        resolve_local_repository_provider_link_impl(repo_path, Arc::clone(store.inner())).await;
    match outcome {
        Ok(outcome) => Ok(outcome),
        Err(error) => repository_link_discovery_error(error),
    }
}

pub async fn resolve_local_repository_provider_link_impl(
    repo_path: String,
    store: Arc<store::SqlStore>,
) -> Result<ForwardRepositoryLinkOutcome, IpcError> {
    run_repository_stack_mutation(None, repo_path, None, move |canonical, context| {
        context.checkpoint()?;
        let identity = git_engine::repository_identity(repository_path_str(&canonical)?)?;
        let discovery = gitvane_core::repository_provider_links::repository_link_discovery(
            &canonical, &identity,
        )?;
        gitvane_core::stack_journal::block_on(
            gitvane_core::repository_provider_links::resolve_forward_link(&store, discovery),
        )
    })
    .await
}

pub fn repository_link_read_error(
    error: IpcError,
) -> Result<ForwardRepositoryLinkOutcome, IpcError> {
    if is_unavailable_repository_error(&error) { Ok(unavailable_link()) } else { Err(error) }
}

pub fn repository_link_discovery_error(
    error: IpcError,
) -> Result<ForwardRepositoryLinkOutcome, IpcError> {
    if is_unavailable_repository_error(&error) { Ok(unavailable_link()) } else { Err(error) }
}

fn is_unavailable_repository_error(error: &IpcError) -> bool {
    error.is_repository_unavailable()
        || matches!(
            error.code,
            IpcErrorCode::RepositoryNotInSession | IpcErrorCode::RepositoryEndpointUnsupported
        )
        || matches!(
            crate::repository_insights_commands::insight_unavailability(error),
            Some(shared_errors::InsightUnavailability::Repository)
        )
}

fn unavailable_link() -> ForwardRepositoryLinkOutcome {
    ForwardRepositoryLinkOutcome {
        resolution: ForwardRepositoryLinkResolution::Unavailable,
        unrecognized_remotes: Vec::new(),
        unconnected_hosts: Vec::new(),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_local_repository_for_provider_remote(
    remote_url: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ReverseRepositoryLinkResolution, IpcError> {
    gitvane_core::repository_provider_links::resolve_reverse_link_for_remote_url(
        store.inner(),
        &remote_url,
    )
    .await
    .map_err(IpcError::from)
}

pub async fn resolve_local_repository_id_impl(
    store: &Arc<store::SqlStore>,
    local_repository_id: String,
) -> Result<String, IpcError> {
    match gitvane_core::repository_provider_links::resolve_local_repository_id_with_admission(
        store,
        &local_repository_id,
        &ReviewTabAdmission { store: Arc::clone(store) },
    )
    .await
    .map_err(|error| match error {
        error if shared_errors::is_repository_unavailable_code(error.code()) => {
            IpcError::repository_path_unavailable(
                gitvane_core::repository_provider_links::LOCAL_REPOSITORY_NOT_ADMITTED,
            )
        }
        other => IpcError::from(other),
    })? {
        gitvane_core::repository_provider_links::LocalRepositoryIdResolution::Resolved {
            repo_path,
        } => Ok(repo_path),
        gitvane_core::repository_provider_links::LocalRepositoryIdResolution::Unavailable {
            reason,
        } => Err(IpcError::not_found(reason)),
        gitvane_core::repository_provider_links::LocalRepositoryIdResolution::NotAdmitted => {
            Err(IpcError::repository_path_unavailable(
                gitvane_core::repository_provider_links::LOCAL_REPOSITORY_NOT_ADMITTED,
            ))
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_local_repository_id(
    local_repository_id: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<String, IpcError> {
    resolve_local_repository_id_impl(store.inner(), local_repository_id).await
}

async fn snapshot_remote_branch_review(
    repo_path: String,
    remote_ref_name: String,
) -> Result<RemoteBranchReviewSnapshotOutcome, IpcError> {
    run_repository_identity_operation(repo_path, GitOperationKind::Read, move |canonical_git_dir| {
        snapshot_remote_branch_review_at(canonical_git_dir, remote_ref_name)
    })
    .await
}

fn snapshot_remote_branch_review_at(
    canonical_git_dir: std::path::PathBuf,
    remote_ref_name: String,
) -> shared_errors::Result<RemoteBranchReviewSnapshotOutcome> {
    gitvane_core::repository_provider_links::snapshot_remote_branch_review_at(
        &canonical_git_dir,
        remote_ref_name,
    )
}

async fn resolve_remote_branch_review_provider_target(
    store: &store::SqlStore,
    provider: &ProviderService,
    snapshot: &RemoteBranchReviewSnapshot,
) -> Result<Result<RemoteBranchReviewProviderTarget, RemoteBranchReviewUnavailableReason>, IpcError>
{
    let remote_identity = match providers::parse_remote_repository_identity(&snapshot.remote_url) {
        Ok(identity) => identity,
        Err(_) => return Ok(Err(RemoteBranchReviewUnavailableReason::UnrecognizedSelectedRemote)),
    };
    let accounts = provider.registered_inbox_accounts().await.map_err(IpcError::from)?;
    resolve_remote_branch_review_provider_target_with_accounts(
        store,
        provider,
        snapshot,
        remote_identity,
        accounts,
    )
    .await
}

async fn resolve_remote_branch_review_provider_target_with_accounts(
    store: &store::SqlStore,
    provider: &ProviderService,
    snapshot: &RemoteBranchReviewSnapshot,
    remote_identity: providers::RemoteRepositoryIdentity,
    accounts: Vec<crate::pull_request_inbox_commands::InboxAccountId>,
) -> Result<Result<RemoteBranchReviewProviderTarget, RemoteBranchReviewUnavailableReason>, IpcError>
{
    gitvane_core::repository_provider_links::resolve_remote_branch_review_provider_target_with_accounts(
        store,
        provider,
        snapshot,
        remote_identity,
        accounts,
    )
    .await
    .map_err(IpcError::from)
}

struct RemoteBranchReviewServices<'a> {
    store: &'a store::SqlStore,
    provider: &'a ProviderService,
}

impl gitvane_core::repository_provider_links::RemoteBranchReviewSource<IpcError>
    for RemoteBranchReviewServices<'_>
{
    fn snapshot(
        &self,
        repo_path: String,
        remote_ref_name: String,
    ) -> gitvane_core::repository_provider_links::ReviewFuture<
        '_,
        RemoteBranchReviewSnapshotOutcome,
        IpcError,
    > {
        Box::pin(snapshot_remote_branch_review(repo_path, remote_ref_name))
    }

    fn target<'a>(
        &'a self,
        snapshot: &'a RemoteBranchReviewSnapshot,
    ) -> gitvane_core::repository_provider_links::ReviewFuture<
        'a,
        Result<RemoteBranchReviewProviderTarget, RemoteBranchReviewUnavailableReason>,
        IpcError,
    > {
        Box::pin(resolve_remote_branch_review_provider_target(self.store, self.provider, snapshot))
    }

    fn resolve_live<'a>(
        &'a self,
        target: &'a RemoteBranchReviewProviderTarget,
        source_branch: &'a str,
        observed_oid: &'a str,
    ) -> gitvane_core::repository_provider_links::ReviewFuture<
        'a,
        ResolveRemoteBranchReviewResolution,
        IpcError,
    > {
        Box::pin(async move {
            self.provider
                .resolve_live_remote_branch_review(
                    &target.provider_account_id,
                    target.repository.clone(),
                    source_branch,
                    observed_oid,
                )
                .await
                .map_err(IpcError::from)
        })
    }

    fn account_connected<'a>(
        &'a self,
        target: &'a RemoteBranchReviewProviderTarget,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            self.provider
                .require_connection_registered_account(
                    &target.repository.connection_id,
                    &target.provider_account_id,
                )
                .await
                .is_ok()
        })
    }
}

impl gitvane_core::repository_provider_links::PullRequestStartSource<IpcError>
    for RemoteBranchReviewServices<'_>
{
    fn start_url<'a>(
        &'a self,
        target: &'a RemoteBranchReviewProviderTarget,
        source_branch: &'a str,
    ) -> gitvane_core::repository_provider_links::ReviewFuture<'a, String, IpcError> {
        Box::pin(async move {
            gitvane_core::repository_provider_links::start_pull_request_url_for_target(
                self.provider,
                target,
                source_branch,
            )
            .await
            .map_err(IpcError::from)
        })
    }
}

pub async fn resolve_remote_branch_review_impl(
    store: &store::SqlStore,
    provider: &ProviderService,
    request: ResolveRemoteBranchReviewRequest,
) -> Result<ResolveRemoteBranchReviewResolution, IpcError> {
    let first =
        snapshot_remote_branch_review(request.repo_path.clone(), request.remote_ref_name.clone())
            .await?;
    gitvane_core::repository_provider_links::resolve_remote_branch_review_impl(
        &RemoteBranchReviewServices { store, provider },
        request,
        first,
    )
    .await
}

pub async fn start_pull_request_url_impl(
    store: &store::SqlStore,
    provider: &ProviderService,
    request: ResolveRemoteBranchReviewRequest,
) -> Result<String, IpcError> {
    let first =
        snapshot_remote_branch_review(request.repo_path.clone(), request.remote_ref_name.clone())
            .await?;
    gitvane_core::repository_provider_links::start_pull_request_url_impl(
        &RemoteBranchReviewServices { store, provider },
        request,
        first,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_remote_branch_review(
    request: ResolveRemoteBranchReviewRequest,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<ResolveRemoteBranchReviewResolution, IpcError> {
    resolve_remote_branch_review_impl(store.inner(), &provider, request).await
}

pub async fn resolve_review_tab_repository_impl(
    store: &Arc<store::SqlStore>,
    provider: &ProviderService,
    connection_id: String,
    remote_id: String,
) -> Result<ReviewTabRepositoryResolution, IpcError> {
    let identity = provider
        .connected_account_identity_from_connection(&connection_id)
        .await
        .map_err(IpcError::from)?;
    let (local_repository_id, canonical_git_dir, recoveries) =
        gitvane_core::repository_provider_links::resolve_review_tab_repository_impl(
            store,
            &identity,
            &connection_id,
            &remote_id,
            ReviewTabAdmission { store: Arc::clone(store) },
        )
        .await
        .map_err(|error| match error {
            Error::RecordNotFound { detail, .. } => IpcError::not_found(detail),
            other => IpcError::from(other),
        })?;
    let repo_path = admitted_worktree_for_common_directory(Path::new(&canonical_git_dir))
        .map_err(IpcError::from)?;
    let repo_path = repository_path_str(&repo_path).map_err(IpcError::from)?;
    Ok(ReviewTabRepositoryResolution {
        local_repository_id: local_repository_id.as_str().to_string(),
        repo_path: repo_path.to_string(),
        grant_recovery_count: recoveries.len(),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn link_review_tab_repository(
    repo_path: String,
    connection_id: String,
    remote_id: String,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<(), IpcError> {
    let identity = provider
        .connected_account_identity_from_connection(&connection_id)
        .await
        .map_err(IpcError::from)?;
    link_review_tab_repository_impl(
        repo_path,
        connection_id,
        remote_id,
        Arc::clone(store.inner()),
        identity,
    )
    .await
}

pub async fn link_review_tab_repository_impl(
    repo_path: String,
    connection_id: String,
    remote_id: String,
    store: Arc<store::SqlStore>,
    identity: gitvane_core::review_drafts::ConnectedAccountIdentity,
) -> Result<(), IpcError> {
    run_repository_stack_mutation(None, repo_path, None, move |canonical, context| {
        context.checkpoint()?;
        let repository_identity =
            git_engine::repository_identity(repository_path_str(&canonical)?)?;
        let discovery = gitvane_core::repository_provider_links::repository_link_discovery(
            &canonical,
            &repository_identity,
        )?;
        gitvane_core::stack_journal::block_on(
            gitvane_core::repository_provider_links::link_review_tab_repository_impl(
                &store,
                &identity,
                &connection_id,
                &remote_id,
                discovery,
            ),
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_review_tab_repository(
    connection_id: String,
    remote_id: String,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
) -> Result<ReviewTabRepositoryResolution, IpcError> {
    resolve_review_tab_repository_impl(store.inner(), &provider, connection_id, remote_id).await
}

#[cfg(test)]
#[path = "../tests/unit/remote_branch_review_command.rs"]
mod remote_branch_review_command_tests;
