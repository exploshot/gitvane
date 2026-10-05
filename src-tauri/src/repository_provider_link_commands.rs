use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use gitvane_core::provider_commands::ProviderCommandConnection;
use providers::contract::identity;
use shared_errors::{Error, PullRequestStartRejection};
use shared_types::provider::ProviderRepository;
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
    GitOperationKind, admitted_worktree_for_common_directory, run_persistence_write,
    run_repository_identity_operation, run_repository_read,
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

const LOCAL_REPOSITORY_NOT_FOUND: &str = "local repository is not recorded";
const LOCAL_REPOSITORY_NOT_ADMITTED: &str = "local repository has no admitted worktree";
const REVIEW_TAB_REPOSITORY_IDENTITY_CHANGED: &str =
    "review tab repository identity changed during inspection";

struct ReviewTabAdmission;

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
                    if canonical_git_dir != Path::new(&git_dir) {
                        return Err(Error::Validation {
                            reason: REVIEW_TAB_REPOSITORY_IDENTITY_CHANGED.to_string(),
                        });
                    }
                    gitvane_core::repository_provider_links::repository_link_discovery(
                        Path::new(&target),
                        &canonical_git_dir,
                    )
                },
            )
            .await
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
    let target = repo_path.clone();
    let discovery = match run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |repository_identity| {
            gitvane_core::repository_provider_links::repository_link_discovery(
                Path::new(&target),
                &repository_identity,
            )
        },
    )
    .await
    {
        Ok(discovery) => discovery,
        Err(error) => return repository_link_discovery_error(error),
    };
    run_persistence_write(gitvane_core::repository_provider_links::resolve_forward_link(
        store.inner(),
        discovery,
    ))
    .await
}

pub fn repository_link_read_error(
    error: IpcError,
) -> Result<ForwardRepositoryLinkOutcome, IpcError> {
    if error.code == IpcErrorCode::RepositoryNotInSession {
        Ok(unavailable_link())
    } else {
        Err(error)
    }
}

pub fn repository_link_discovery_error(
    error: IpcError,
) -> Result<ForwardRepositoryLinkOutcome, IpcError> {
    if is_unavailable_repository_error(&error) { Ok(unavailable_link()) } else { Err(error) }
}

fn is_unavailable_repository_error(error: &IpcError) -> bool {
    matches!(
        error.code,
        IpcErrorCode::RepositoryNotFound
            | IpcErrorCode::RepositoryNotInSession
            | IpcErrorCode::RepositoryPathUnavailable
            | IpcErrorCode::RepositoryEndpointUnsupported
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
    let identity =
        providers::parse_remote_repository_identity(&remote_url).map_err(IpcError::from)?;
    let host = store::ProviderHost::parse(identity.host()).map_err(IpcError::from)?;
    gitvane_core::repository_provider_links::resolve_reverse_link(
        store.inner(),
        host,
        identity.port(),
        identity.is_ssh(),
        identity.full_path(),
    )
    .await
    .map_err(IpcError::from)
}

pub async fn resolve_local_repository_id_impl(
    store: &store::SqlStore,
    local_repository_id: String,
) -> Result<String, IpcError> {
    let id = store::RecordId::parse(&local_repository_id).map_err(IpcError::from)?;
    let repository = store
        .find_repository(id)
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::not_found(LOCAL_REPOSITORY_NOT_FOUND))?;
    let root =
        admitted_worktree_for_common_directory(Path::new(repository.canonical_git_dir.as_str()))
            .map_err(|error| match error {
                Error::RepositoryNotInSession { .. } => {
                    IpcError::not_found(LOCAL_REPOSITORY_NOT_ADMITTED)
                }
                other => IpcError::from(other),
            })?;
    repository_path_str(&root).map(str::to_string).map_err(IpcError::from)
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
    let canonical_git_dir = repository_path_str(&canonical_git_dir)?;
    let snapshot =
        git_engine::capture_remote_tracking_snapshot(canonical_git_dir, &remote_ref_name)?;
    Ok(match snapshot {
        git_engine::RemoteTrackingSnapshotOutcome::Snapshot(snapshot) => {
            RemoteBranchReviewSnapshotOutcome::Snapshot(RemoteBranchReviewSnapshot {
                canonical_git_dir: canonical_git_dir.to_string(),
                remote_ref_name: snapshot.remote_ref_name,
                remote_url: snapshot.sanitized_remote_url,
                source_branch: snapshot.source_branch,
                observed_oid: snapshot.observed_oid,
            })
        }
        git_engine::RemoteTrackingSnapshotOutcome::InvalidReference => {
            RemoteBranchReviewSnapshotOutcome::Unavailable(
                RemoteBranchReviewUnavailableReason::InvalidRemoteReference,
            )
        }
        git_engine::RemoteTrackingSnapshotOutcome::MissingRemote => {
            RemoteBranchReviewSnapshotOutcome::Unavailable(
                RemoteBranchReviewUnavailableReason::MissingSelectedRemote,
            )
        }
    })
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
    let host = store::ProviderHost::parse(remote_identity.host()).map_err(IpcError::from)?;
    let mut matching_accounts = Vec::new();
    for account in accounts {
        let identity =
            match provider.registered_connected_account_identity(&account.connection_id).await {
                Ok(identity) => identity,
                Err(shared_errors::Error::Validation { reason })
                    if reason == crate::provider_commands::PROVIDER_ACCOUNT_NOT_CONNECTED =>
                {
                    continue;
                }
                Err(error) => return Err(IpcError::from(error)),
            };
        if identity.0.host != host {
            continue;
        }
        let stored =
            store.find_provider_account(identity.1.clone()).await.map_err(IpcError::from)?;
        let Some(stored) = stored else {
            continue;
        };
        if stored.provider_kind != identity.0.provider_kind
            || stored.deployment != identity.0.deployment
            || stored.host != identity.0.host
            || stored.remote_account_id != identity.0.remote_account_id
        {
            continue;
        }
        matching_accounts.push((account.connection_id, stored));
    }
    if matching_accounts.is_empty() {
        return Ok(Err(RemoteBranchReviewUnavailableReason::DisconnectedAccount));
    }
    if matching_accounts.len() != 1 {
        return Ok(Err(RemoteBranchReviewUnavailableReason::AmbiguousProviderRepository));
    }
    let (connection_id, account) = matching_accounts.remove(0);
    let full_path = remote_identity.full_path();
    let repository = store
        .find_provider_repository_by_full_path(account.id.clone(), full_path.clone())
        .await
        .map_err(IpcError::from)?;
    let Some(repository) = repository else {
        return Ok(Err(RemoteBranchReviewUnavailableReason::ProviderRepositoryNotCached));
    };
    let local =
        store::LocalDirectoryPath::parse(&snapshot.canonical_git_dir).map_err(IpcError::from)?;
    let local = store.find_repository_by_canonical_git_dir(local).await.map_err(IpcError::from)?;
    let Some(local) = local else {
        return Ok(Err(RemoteBranchReviewUnavailableReason::RepositoryNotLinked));
    };
    let link = store
        .find_repository_provider_link_by_provider_repository(repository.id.clone())
        .await
        .map_err(IpcError::from)?;
    if !matches!(link, Some(link) if link.local_repository_id == local.id) {
        return Ok(Err(RemoteBranchReviewUnavailableReason::RepositoryNotLinked));
    }
    Ok(Ok(RemoteBranchReviewProviderTarget {
        provider_account_id: account.id,
        repository: ProviderRepository {
            connection_id,
            remote_id: repository.remote_repository_id,
            full_path,
            web_url: String::new(),
            can_write: false,
        },
    }))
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
            let connection = self
                .provider
                .connection(&target.repository.connection_id)
                .await
                .map_err(start_connection_error)?;
            let scope = connection.scope();
            let locator = identity::RepositoryLocator::parse(&target.repository.full_path)
                .map_err(IpcError::from)?;
            let detail = connection.repository(&locator).await.map_err(IpcError::from)?;
            if detail.remote_id.as_str() != target.repository.remote_id
                || detail.full_path != target.repository.full_path
            {
                return Err(start_refused(PullRequestStartRejection::RemoteNotLinked));
            }
            let url = providers::pull_request_start::new_change_request_url(
                scope.instance().kind(),
                scope.instance().deployment(),
                scope.instance().web_origin(),
                &detail.full_path,
                detail.default_branch.as_deref(),
                source_branch,
            )
            .map_err(IpcError::from)?;
            gitvane_core::provider_commands::validate_change_request_browser_url(
                scope.instance().web_origin(),
                &url,
            )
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

fn start_refused(reason: PullRequestStartRejection) -> IpcError {
    IpcError::from(Error::PullRequestStart { reason })
}

pub fn start_connection_error(error: Error) -> IpcError {
    match error {
        Error::Validation { reason }
            if reason == crate::provider_commands::PROVIDER_ACCOUNT_NOT_CONNECTED =>
        {
            start_refused(PullRequestStartRejection::DisconnectedAccount)
        }
        error => IpcError::from(error),
    }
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
    store: &store::SqlStore,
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
            ReviewTabAdmission,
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
    let target = repo_path.clone();
    let discovery = run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |repository_identity| {
            gitvane_core::repository_provider_links::repository_link_discovery(
                Path::new(&target),
                &repository_identity,
            )
        },
    )
    .await?;
    gitvane_core::repository_provider_links::link_review_tab_repository_impl(
        store.inner(),
        &identity,
        &connection_id,
        &remote_id,
        discovery,
    )
    .await
    .map_err(|error| match error {
        Error::RecordNotFound { detail, .. } => IpcError::not_found(detail),
        other => IpcError::from(other),
    })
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
