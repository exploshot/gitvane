use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use gitvane_core::provider_commands::ProviderCommandConnection;
use providers::contract::identity;
use shared_errors::{Error, PullRequestStartRejection};
use shared_types::provider::ProviderRepository;
use shared_types::{
    ForwardRepositoryLinkOutcome, RemoteBranchReviewUnavailableReason,
    ResolveRemoteBranchReviewRequest, ResolveRemoteBranchReviewResolution,
    ReverseRepositoryLinkResolution, ReviewTabRepositoryResolution,
};
use tauri::State;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    admitted_worktree_for_common_directory, run_persistence_write,
    run_repository_identity_operation, GitOperationKind,
};
use crate::provider_commands::ProviderService;
use gitvane_core::repository_provider_links::{
    partition_remote_identities, repository_display_name, resolve_forward_link,
    resolve_reverse_link, resolve_review_tab_repository_impl as resolve_review_tab_store,
    RemoteBranchReviewProviderTarget, RemoteBranchReviewSnapshot,
    RemoteBranchReviewSnapshotOutcome, RemoteBranchReviewSource, RepositoryLinkDiscovery,
};

const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not valid UTF-8";
const LOCAL_REPOSITORY_NOT_FOUND: &str = "local repository is not recorded";
const LOCAL_REPOSITORY_NOT_ADMITTED: &str = "local repository has no admitted worktree";

#[tauri::command]
#[specta::specta]
pub async fn resolve_repository_provider_link(
    repo_path: String,
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<ForwardRepositoryLinkOutcome, IpcError> {
    let target = repo_path.clone();
    let discovery = run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |repository_identity| -> shared_errors::Result<RepositoryLinkDiscovery> {
            let canonical_git_dir = match repository_identity.to_str() {
                Some(text) => text.to_string(),
                None => {
                    return Err(Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })
                }
            };
            let display_name = repository_display_name(&target)?;
            let remotes = git_engine::list_remotes(&target)?;
            let (identities, failures) = partition_remote_identities(&remotes);
            Ok(RepositoryLinkDiscovery { canonical_git_dir, display_name, identities, failures })
        },
    )
    .await?;
    run_persistence_write(resolve_forward_link(store.inner(), discovery)).await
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
    resolve_reverse_link(store.inner(), host, identity.full_path()).await.map_err(IpcError::from)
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
            .map_err(|_| IpcError::not_found(LOCAL_REPOSITORY_NOT_ADMITTED))?;
    root.to_str().map(str::to_string).ok_or_else(|| {
        IpcError::from(Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })
    })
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
    let snapshot = git_engine::capture_remote_tracking_snapshot(
        canonical_git_dir
            .to_str()
            .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })?,
        &remote_ref_name,
    )?;
    let canonical_git_dir = canonical_git_dir
        .to_str()
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })?;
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
    let host = store::ProviderHost::parse(remote_identity.host()).map_err(IpcError::from)?;
    let accounts = provider.registered_inbox_accounts().await.map_err(IpcError::from)?;
    let mut matching_accounts = Vec::new();
    for account in accounts {
        let identity =
            match provider.registered_connected_account_identity(&account.connection_id).await {
                Ok((identity, registered_id)) => (identity, registered_id),
                Err(_) => continue,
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

impl RemoteBranchReviewSource<IpcError> for RemoteBranchReviewServices<'_> {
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

pub async fn start_pull_request_url_impl(
    store: &store::SqlStore,
    provider: &ProviderService,
    request: ResolveRemoteBranchReviewRequest,
) -> Result<String, IpcError> {
    let first =
        snapshot_remote_branch_review(request.repo_path.clone(), request.remote_ref_name.clone())
            .await?;
    let RemoteBranchReviewSnapshotOutcome::Snapshot(first) = first else {
        return Err(start_refused(PullRequestStartRejection::RemoteNotLinked));
    };
    if first.observed_oid != request.expected_oid {
        return Err(start_refused(PullRequestStartRejection::StaleRemoteBranch));
    }
    let remote = providers::parse_remote_repository_identity(&first.remote_url)
        .map_err(|_| start_refused(PullRequestStartRejection::RemoteNotLinked))?;
    if !providers::pull_request_start::supported_cloud_host(remote.host()) {
        return Err(start_refused(PullRequestStartRejection::UnsupportedHost));
    }
    let target = resolve_remote_branch_review_provider_target(store, provider, &first)
        .await?
        .map_err(|reason| match reason {
            RemoteBranchReviewUnavailableReason::DisconnectedAccount => {
                start_refused(PullRequestStartRejection::DisconnectedAccount)
            }
            _ => start_refused(PullRequestStartRejection::RemoteNotLinked),
        })?;
    let connection = provider
        .connection(&target.repository.connection_id)
        .await
        .map_err(|_| start_refused(PullRequestStartRejection::DisconnectedAccount))?;
    let scope = connection.scope();
    let locator =
        identity::RepositoryLocator::parse(&target.repository.full_path).map_err(IpcError::from)?;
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
        &first.source_branch,
    )
    .map_err(IpcError::from)?;
    let url = gitvane_core::provider_commands::validate_change_request_browser_url(
        scope.instance().web_origin(),
        &url,
    )
    .map_err(IpcError::from)?;
    provider
        .require_connection_registered_account(
            &target.repository.connection_id,
            &target.provider_account_id,
        )
        .await
        .map_err(|_| start_refused(PullRequestStartRejection::DisconnectedAccount))?;
    let second =
        snapshot_remote_branch_review(request.repo_path, first.remote_ref_name.clone()).await?;
    let RemoteBranchReviewSnapshotOutcome::Snapshot(second) = second else {
        return Err(start_refused(PullRequestStartRejection::StaleRemoteBranch));
    };
    if second.canonical_git_dir != first.canonical_git_dir
        || second.remote_url != first.remote_url
        || second.source_branch != first.source_branch
        || second.observed_oid != first.observed_oid
    {
        return Err(start_refused(PullRequestStartRejection::StaleRemoteBranch));
    }
    let current = resolve_remote_branch_review_provider_target(store, provider, &second)
        .await?
        .map_err(|_| start_refused(PullRequestStartRejection::RemoteNotLinked))?;
    if current.provider_account_id != target.provider_account_id
        || current.repository.connection_id != target.repository.connection_id
        || current.repository.remote_id != target.repository.remote_id
    {
        return Err(start_refused(PullRequestStartRejection::RemoteNotLinked));
    }
    Ok(url)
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
    let (local_repository_id, canonical_git_dir) =
        resolve_review_tab_store(store, &identity, &connection_id, &remote_id).await.map_err(
            |error| match error {
                Error::RecordNotFound { detail, .. } => IpcError::not_found(detail),
                other => IpcError::from(other),
            },
        )?;
    let repo_path = admitted_worktree_for_common_directory(Path::new(&canonical_git_dir))
        .map_err(IpcError::from)?;
    let repo_path = repo_path.to_str().ok_or_else(|| {
        IpcError::from(Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })
    })?;
    Ok(ReviewTabRepositoryResolution {
        local_repository_id: local_repository_id.as_str().to_string(),
        repo_path: repo_path.to_string(),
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
