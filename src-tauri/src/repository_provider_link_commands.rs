use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use git2::{Direction, ErrorCode, Reference, Repository};
use serde::Serialize;
use shared_errors::Error;
use shared_types::provider::ProviderRepository;
use shared_types::{
    ForwardRepositoryLinkOutcome, ForwardRepositoryLinkResolution, LinkedProviderRepository,
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewRequest,
    ResolveRemoteBranchReviewResolution, ReverseRepositoryLinkResolution,
    ReviewTabRepositoryResolution, UnrecognizedRemote,
};
use tauri::State;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    admitted_worktree_for_common_directory, run_repository_identity_operation, GitOperationKind,
};
use crate::provider_commands::ProviderService;

const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not valid UTF-8";
const UNNAMEABLE_REPOSITORY_PATH: &str = "repository path has no final component to name it";
const CLOCK_OPERATION: &str = "repository_provider_link_clock";
const UNREPRESENTABLE_TIMESTAMP: &str = "current time does not fit in a stored timestamp";
const REVERSE_LINK_OPERATION: &str = "resolve_reverse_repository_provider_link";
const DANGLING_LINK_REPOSITORY: &str =
    "repository provider link references a repository that is absent";
const REMOTE_REF_PREFIX: &str = "refs/remotes/";
const REMOTE_BRANCH_REVIEW_SNAPSHOT_OPERATION: &str = "resolve_remote_branch_review_snapshot";
pub const REVIEW_TAB_RESOLUTION_OPERATION: &str = "resolve_review_tab_repository";
pub const REVIEW_TAB_ACCOUNT_NOT_IN_STORE: &str =
    "provider account for this connection is not recorded in the local store";
pub const REVIEW_TAB_REPO_NOT_CACHED: &str =
    "provider repository for this pull request is not in the local cache";
pub const REVIEW_TAB_NO_LOCAL_LINK: &str = "provider repository is not linked to a local clone";
pub const REVIEW_TAB_DANGLING_LINK: &str =
    "repository provider link references a repository that is absent";

#[derive(Debug, Clone, Serialize)]
pub struct RemoteRepositoryIdentitySnapshot {
    pub host: String,
    pub full_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepositoryLinkDiscovery {
    pub canonical_git_dir: String,
    pub display_name: String,
    pub identities: Vec<RemoteRepositoryIdentitySnapshot>,
    pub failures: Vec<UnrecognizedRemote>,
}

#[derive(Debug, Clone, Serialize)]
struct RemoteBranchReviewSnapshot {
    canonical_git_dir: String,
    remote_ref_name: String,
    remote_url: String,
    source_branch: String,
    observed_oid: String,
}

#[derive(Debug, Clone, Serialize)]
enum RemoteBranchReviewSnapshotOutcome {
    Snapshot(RemoteBranchReviewSnapshot),
    Unavailable(RemoteBranchReviewUnavailableReason),
}

struct RemoteBranchReviewProviderTarget {
    provider_account_id: store::RecordId,
    repository: ProviderRepository,
}

// see NGG-344: partitions instead of an `if let Ok` that silently drops the
// error, so every unrecognized remote is reported with its reason.
pub fn partition_remote_identities(
    remotes: &[git_engine::RemoteEntry],
) -> (Vec<RemoteRepositoryIdentitySnapshot>, Vec<UnrecognizedRemote>) {
    let mut identities = Vec::with_capacity(remotes.len());
    let mut failures = Vec::new();
    for remote in remotes {
        match providers::parse_remote_repository_identity(&remote.sanitized_url) {
            Ok(identity) => identities.push(RemoteRepositoryIdentitySnapshot {
                host: identity.host().to_string(),
                full_path: identity.full_path(),
            }),
            Err(error) => failures.push(UnrecognizedRemote {
                sanitized_url: remote.sanitized_url.clone(),
                reason: error.to_string(),
            }),
        }
    }
    (identities, failures)
}

fn now_unix_seconds() -> shared_errors::Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::Validation { reason: format!("{CLOCK_OPERATION}: {error}") })?;
    i64::try_from(elapsed.as_secs())
        .map_err(|_| Error::Validation { reason: UNREPRESENTABLE_TIMESTAMP.to_string() })
}

fn repository_display_name(repo_path: &str) -> shared_errors::Result<String> {
    let name = Path::new(repo_path).file_name().ok_or_else(|| Error::Validation {
        reason: format!("{UNNAMEABLE_REPOSITORY_PATH}: {repo_path}"),
    })?;
    name.to_str()
        .map(str::to_string)
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })
}

// see NGG-344: the provider repository must already be cached; a git remote
// alone cannot produce the provider's numeric remote_repository_id.
pub async fn persist_forward_link(
    store: &store::SqlStore,
    canonical_git_dir: String,
    display_name: String,
    provider_repository: store::ProviderRepositoryRecord,
    linked: LinkedProviderRepository,
) -> Result<ForwardRepositoryLinkResolution, IpcError> {
    let local_directory =
        store::LocalDirectoryPath::parse(&canonical_git_dir).map_err(IpcError::from)?;
    let existing_repository = store
        .find_repository_by_canonical_git_dir(local_directory.clone())
        .await
        .map_err(IpcError::from)?;
    let repository = match existing_repository {
        Some(record) => record,
        None => {
            let id = store::RecordId::generate().map_err(IpcError::from)?;
            let last_opened_at = now_unix_seconds().map_err(IpcError::from)?;
            store::RepositoryRecord {
                id,
                canonical_git_dir: local_directory,
                display_name,
                last_opened_at,
                pinned_rank: None,
            }
        }
    };

    let updated_at = now_unix_seconds().map_err(IpcError::from)?;
    let outcome = store
        .persist_repository_provider_link(repository, provider_repository, updated_at)
        .await
        .map_err(IpcError::from)?;
    match outcome {
        store::RepositoryProviderLinkOutcome::Linked(_) => {
            Ok(ForwardRepositoryLinkResolution::Resolved { repository: linked })
        }
        store::RepositoryProviderLinkOutcome::AlreadyLinkedElsewhere(_) => {
            Ok(ForwardRepositoryLinkResolution::AlreadyLinkedElsewhere { repository: linked })
        }
        store::RepositoryProviderLinkOutcome::ProviderRepositoryAlreadyLinked(_) => {
            Ok(ForwardRepositoryLinkResolution::ProviderRepositoryAlreadyLinked {
                repository: linked,
            })
        }
    }
}

pub async fn resolve_forward_link(
    store: &store::SqlStore,
    discovery: RepositoryLinkDiscovery,
) -> Result<ForwardRepositoryLinkOutcome, IpcError> {
    let RepositoryLinkDiscovery { canonical_git_dir, display_name, identities, failures } =
        discovery;
    // see NGG-344: one unreadable remote reports alongside the resolution
    // instead of refusing an otherwise unambiguous link.
    if identities.is_empty() {
        let resolution = if failures.is_empty() {
            ForwardRepositoryLinkResolution::NoRemote
        } else {
            ForwardRepositoryLinkResolution::UnrecognizedRemotes
        };
        return Ok(ForwardRepositoryLinkOutcome {
            resolution,
            unrecognized_remotes: failures,
            unconnected_hosts: Vec::new(),
        });
    }

    let mut unconnected_hosts: Vec<String> = Vec::new();
    let mut candidates: Vec<(store::RecordId, LinkedProviderRepository)> = Vec::new();
    for identity in &identities {
        let lookup_host = store::ProviderHost::parse(&identity.host).map_err(IpcError::from)?;
        let accounts =
            store.find_provider_accounts_by_host(lookup_host).await.map_err(IpcError::from)?;
        if accounts.is_empty() {
            if !unconnected_hosts.contains(&identity.host) {
                unconnected_hosts.push(identity.host.clone());
            }
            continue;
        }
        for account in accounts {
            let linked = LinkedProviderRepository {
                provider_account_id: account.id.as_str().to_string(),
                host: identity.host.clone(),
                full_path: identity.full_path.clone(),
            };
            let already_present = candidates.iter().any(|(existing_id, existing_linked)| {
                *existing_id == account.id && *existing_linked == linked
            });
            if !already_present {
                candidates.push((account.id.clone(), linked));
            }
        }
    }

    if candidates.is_empty() {
        return Ok(ForwardRepositoryLinkOutcome {
            resolution: ForwardRepositoryLinkResolution::UnconnectedHost,
            unrecognized_remotes: failures,
            unconnected_hosts,
        });
    }

    // see NGG-344: the cache check is mandatory on every path, single
    // candidate included, so an unverified folding never resolves silently.
    let mut cached_matches: Vec<(store::ProviderRepositoryRecord, LinkedProviderRepository)> =
        Vec::new();
    for (account_id, linked) in &candidates {
        let cached = store
            .find_provider_repository_by_full_path(account_id.clone(), linked.full_path.clone())
            .await
            .map_err(IpcError::from)?;
        if let Some(record) = cached {
            cached_matches.push((record, linked.clone()));
        }
    }

    let resolution = if cached_matches.len() == 1 {
        let (provider_repository, linked) = cached_matches.remove(0);
        persist_forward_link(store, canonical_git_dir, display_name, provider_repository, linked)
            .await?
    } else if cached_matches.is_empty() && candidates.len() == 1 {
        let (_, linked) = candidates.remove(0);
        ForwardRepositoryLinkResolution::Unverified { repository: linked }
    } else if cached_matches.is_empty() {
        ForwardRepositoryLinkResolution::Ambiguous {
            candidates: candidates.into_iter().map(|(_, linked)| linked).collect(),
        }
    } else {
        // see NGG-344: a cache narrowing that found several accounts offers
        // those, never the wider unverified candidate list it replaced.
        ForwardRepositoryLinkResolution::Ambiguous {
            candidates: cached_matches.into_iter().map(|(_, linked)| linked).collect(),
        }
    };

    Ok(ForwardRepositoryLinkOutcome {
        resolution,
        unrecognized_remotes: failures,
        unconnected_hosts,
    })
}

pub async fn resolve_reverse_link(
    store: &store::SqlStore,
    host: store::ProviderHost,
    full_path: String,
) -> Result<ReverseRepositoryLinkResolution, IpcError> {
    let reported_host = host.as_str().to_string();
    let accounts = store.find_provider_accounts_by_host(host).await.map_err(IpcError::from)?;
    if accounts.is_empty() {
        return Ok(ReverseRepositoryLinkResolution::UnconnectedHost { host: reported_host });
    }

    let mut resolved: Vec<(LinkedProviderRepository, String)> = Vec::new();
    for account in &accounts {
        let matching = store
            .find_provider_repository_by_full_path(account.id.clone(), full_path.clone())
            .await
            .map_err(IpcError::from)?;
        let Some(provider_repository) = matching else { continue };
        let link = store
            .find_repository_provider_link_by_provider_repository(provider_repository.id.clone())
            .await
            .map_err(IpcError::from)?;
        let Some(link) = link else { continue };
        let local_repository_id = link.local_repository_id.clone();
        let repository =
            store.find_repository(link.local_repository_id).await.map_err(IpcError::from)?;
        let Some(repository) = repository else {
            return Err(IpcError::from(Error::Store {
                operation: REVERSE_LINK_OPERATION,
                table: store::REPOSITORY_TABLE.to_string(),
                detail: format!("{DANGLING_LINK_REPOSITORY}: {local_repository_id}"),
            }));
        };
        resolved.push((
            LinkedProviderRepository {
                provider_account_id: account.id.as_str().to_string(),
                host: reported_host.clone(),
                full_path: full_path.clone(),
            },
            repository.canonical_git_dir.as_str().to_string(),
        ));
    }

    match resolved.len() {
        0 => Ok(ReverseRepositoryLinkResolution::NotLocal),
        1 => {
            let (_, repo_path) = resolved.remove(0);
            Ok(ReverseRepositoryLinkResolution::Resolved { repo_path })
        }
        _ => Ok(ReverseRepositoryLinkResolution::Ambiguous {
            candidates: resolved.into_iter().map(|(linked, _)| linked).collect(),
        }),
    }
}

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
    resolve_forward_link(store.inner(), discovery).await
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
    resolve_reverse_link(store.inner(), host, identity.full_path()).await
}

fn unavailable(reason: RemoteBranchReviewUnavailableReason) -> ResolveRemoteBranchReviewResolution {
    ResolveRemoteBranchReviewResolution::Unavailable { reason }
}

async fn snapshot_remote_branch_review(
    repo_path: String,
    remote_ref_name: String,
) -> Result<RemoteBranchReviewSnapshotOutcome, IpcError> {
    let target = repo_path.clone();
    run_repository_identity_operation(repo_path, GitOperationKind::Read, move |canonical_git_dir| {
        snapshot_remote_branch_review_at(&target, canonical_git_dir, remote_ref_name)
    })
    .await
}

fn snapshot_remote_branch_review_at(
    repo_path: &str,
    canonical_git_dir: std::path::PathBuf,
    remote_ref_name: String,
) -> shared_errors::Result<RemoteBranchReviewSnapshotOutcome> {
    if !Reference::is_valid_name(&remote_ref_name)
        || !remote_ref_name.starts_with(REMOTE_REF_PREFIX)
    {
        return Ok(RemoteBranchReviewSnapshotOutcome::Unavailable(
            RemoteBranchReviewUnavailableReason::InvalidRemoteReference,
        ));
    }
    let repository = Repository::open(repo_path).map_err(|error| Error::Repo {
        operation: REMOTE_BRANCH_REVIEW_SNAPSHOT_OPERATION,
        path: Some(std::path::PathBuf::from(repo_path)),
        detail: error.message().to_string(),
    })?;
    let reference = match repository.find_reference(&remote_ref_name) {
        Ok(reference) => reference,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(RemoteBranchReviewSnapshotOutcome::Unavailable(
                RemoteBranchReviewUnavailableReason::InvalidRemoteReference,
            ));
        }
        Err(error) => {
            return Err(Error::Git {
                operation: REMOTE_BRANCH_REVIEW_SNAPSHOT_OPERATION,
                detail: error.message().to_string(),
            });
        }
    };
    let Some(oid) = reference.target() else {
        return Ok(RemoteBranchReviewSnapshotOutcome::Unavailable(
            RemoteBranchReviewUnavailableReason::InvalidRemoteReference,
        ));
    };
    let remote_name = match repository.branch_remote_name(&remote_ref_name) {
        Ok(remote_name) => remote_name,
        Err(_) => {
            return Ok(RemoteBranchReviewSnapshotOutcome::Unavailable(
                RemoteBranchReviewUnavailableReason::MissingSelectedRemote,
            ));
        }
    };
    let remote_name = match remote_name.as_str() {
        Ok(remote_name) => remote_name,
        Err(_) => {
            return Ok(RemoteBranchReviewSnapshotOutcome::Unavailable(
                RemoteBranchReviewUnavailableReason::MissingSelectedRemote,
            ));
        }
    };
    let remote = match repository.find_remote(remote_name) {
        Ok(remote) => remote,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(RemoteBranchReviewSnapshotOutcome::Unavailable(
                RemoteBranchReviewUnavailableReason::MissingSelectedRemote,
            ));
        }
        Err(error) => {
            return Err(Error::Git {
                operation: REMOTE_BRANCH_REVIEW_SNAPSHOT_OPERATION,
                detail: error.message().to_string(),
            });
        }
    };
    let Some(fetch_spec) = remote
        .refspecs()
        .find(|spec| spec.direction() == Direction::Fetch && spec.dst_matches(&remote_ref_name))
    else {
        return Ok(RemoteBranchReviewSnapshotOutcome::Unavailable(
            RemoteBranchReviewUnavailableReason::MissingSelectedRemote,
        ));
    };
    let source_ref = fetch_spec.rtransform(&remote_ref_name).map_err(|error| Error::Git {
        operation: REMOTE_BRANCH_REVIEW_SNAPSHOT_OPERATION,
        detail: error.message().to_string(),
    })?;
    let source_ref = match source_ref.as_str() {
        Ok(source_ref) => source_ref,
        Err(_) => {
            return Ok(RemoteBranchReviewSnapshotOutcome::Unavailable(
                RemoteBranchReviewUnavailableReason::InvalidRemoteReference,
            ));
        }
    };
    let Some(source_branch) = source_ref.strip_prefix("refs/heads/") else {
        return Ok(RemoteBranchReviewSnapshotOutcome::Unavailable(
            RemoteBranchReviewUnavailableReason::InvalidRemoteReference,
        ));
    };
    if source_branch.is_empty() {
        return Ok(RemoteBranchReviewSnapshotOutcome::Unavailable(
            RemoteBranchReviewUnavailableReason::InvalidRemoteReference,
        ));
    }
    let remotes = git_engine::list_remotes(repo_path)?;
    let Some(remote_url) = remotes
        .into_iter()
        .find(|entry| entry.name == remote_name)
        .map(|entry| entry.sanitized_url)
    else {
        return Ok(RemoteBranchReviewSnapshotOutcome::Unavailable(
            RemoteBranchReviewUnavailableReason::MissingSelectedRemote,
        ));
    };
    let canonical_git_dir = canonical_git_dir
        .to_str()
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })?;
    Ok(RemoteBranchReviewSnapshotOutcome::Snapshot(RemoteBranchReviewSnapshot {
        canonical_git_dir: canonical_git_dir.to_string(),
        remote_ref_name,
        remote_url,
        source_branch: source_branch.to_string(),
        observed_oid: oid.to_string(),
    }))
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

pub async fn resolve_remote_branch_review_impl(
    store: &store::SqlStore,
    provider: &ProviderService,
    request: ResolveRemoteBranchReviewRequest,
) -> Result<ResolveRemoteBranchReviewResolution, IpcError> {
    let first =
        snapshot_remote_branch_review(request.repo_path.clone(), request.remote_ref_name).await?;
    let first = match first {
        RemoteBranchReviewSnapshotOutcome::Snapshot(snapshot) => snapshot,
        RemoteBranchReviewSnapshotOutcome::Unavailable(reason) => return Ok(unavailable(reason)),
    };
    if first.observed_oid != request.expected_oid {
        return Ok(unavailable(RemoteBranchReviewUnavailableReason::StaleExpectedOid));
    }
    let target = resolve_remote_branch_review_provider_target(store, provider, &first).await?;
    let target = match target {
        Ok(target) => target,
        Err(reason) => return Ok(unavailable(reason)),
    };
    let resolution = provider
        .resolve_live_remote_branch_review(
            &target.provider_account_id,
            target.repository.clone(),
            &first.source_branch,
            &first.observed_oid,
        )
        .await
        .map_err(IpcError::from)?;
    if !matches!(resolution, ResolveRemoteBranchReviewResolution::Resolved { .. }) {
        return Ok(resolution);
    }
    if provider
        .require_connection_registered_account(
            &target.repository.connection_id,
            &target.provider_account_id,
        )
        .await
        .is_err()
    {
        return Ok(unavailable(RemoteBranchReviewUnavailableReason::DisconnectedAccount));
    }
    let second =
        snapshot_remote_branch_review(request.repo_path, first.remote_ref_name.clone()).await?;
    let RemoteBranchReviewSnapshotOutcome::Snapshot(second) = second else {
        return Ok(unavailable(RemoteBranchReviewUnavailableReason::StaleExpectedOid));
    };
    if second.canonical_git_dir != first.canonical_git_dir
        || second.remote_ref_name != first.remote_ref_name
        || second.remote_url != first.remote_url
        || second.source_branch != first.source_branch
        || second.observed_oid != first.observed_oid
    {
        return Ok(unavailable(RemoteBranchReviewUnavailableReason::StaleExpectedOid));
    }
    let current_target =
        resolve_remote_branch_review_provider_target(store, provider, &second).await?;
    let current_target = match current_target {
        Ok(target) => target,
        Err(reason) => return Ok(unavailable(reason)),
    };
    if current_target.provider_account_id != target.provider_account_id
        || current_target.repository.connection_id != target.repository.connection_id
        || current_target.repository.remote_id != target.repository.remote_id
        || current_target.repository.full_path != target.repository.full_path
    {
        return Ok(unavailable(RemoteBranchReviewUnavailableReason::AmbiguousProviderRepository));
    }
    Ok(resolution)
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
    let identity =
        provider.connected_account_identity(&connection_id).await.map_err(IpcError::from)?;
    let account = store
        .find_provider_account_by_natural_key(
            identity.provider_kind,
            identity.host,
            identity.remote_account_id,
        )
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| {
            IpcError::not_found(format!(
                "{REVIEW_TAB_RESOLUTION_OPERATION}: {REVIEW_TAB_ACCOUNT_NOT_IN_STORE}: \
                 connection {connection_id}"
            ))
        })?;
    let provider_repository = store
        .find_provider_repository_by_remote_id(account.id.clone(), remote_id.clone())
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| {
            IpcError::not_found(format!(
                "{REVIEW_TAB_RESOLUTION_OPERATION}: {REVIEW_TAB_REPO_NOT_CACHED}: \
                 remote_id {remote_id}"
            ))
        })?;
    let link = store
        .find_repository_provider_link_by_provider_repository(provider_repository.id.clone())
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| {
            IpcError::not_found(format!(
                "{REVIEW_TAB_RESOLUTION_OPERATION}: {REVIEW_TAB_NO_LOCAL_LINK}: \
                 remote_id {remote_id}"
            ))
        })?;
    let local_repository_id = link.local_repository_id.clone();
    let repository =
        store.find_repository(link.local_repository_id).await.map_err(IpcError::from)?.ok_or_else(
            || {
                IpcError::from(Error::Store {
                    operation: REVIEW_TAB_RESOLUTION_OPERATION,
                    table: store::REPOSITORY_TABLE.to_string(),
                    detail: format!("{REVIEW_TAB_DANGLING_LINK}: {local_repository_id}"),
                })
            },
        )?;
    let repo_path =
        admitted_worktree_for_common_directory(Path::new(repository.canonical_git_dir.as_str()))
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
