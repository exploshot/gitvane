use std::collections::BTreeMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::time::{SystemTime, UNIX_EPOCH};

use providers::contract::identity;
use serde::Serialize;
use shared_errors::{Error, PullRequestStartRejection};
use shared_types::provider::ProviderKind;
use shared_types::provider::ProviderRepository;
use shared_types::{
    ForwardRepositoryLinkOutcome, ForwardRepositoryLinkResolution, LinkedProviderRepository,
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewRequest,
    ResolveRemoteBranchReviewResolution, ReverseRepositoryLinkResolution, UnrecognizedRemote,
};
use workspace_runtime::repository_scope::{RepositoryAdmission, RepositoryScope};

const NON_UTF8_REPOSITORY_PATH: &str = "repository path is not valid UTF-8";
const CLOCK_OPERATION: &str = "repository_provider_link_clock";
const UNREPRESENTABLE_TIMESTAMP: &str = "current time does not fit in a stored timestamp";
const REVERSE_LINK_OPERATION: &str = "resolve_reverse_repository_provider_link";
const REPOSITORY_PATH_CHECK_OPERATION: &str = "check_repository_path";
const DANGLING_LINK_REPOSITORY: &str =
    "repository provider link references a repository that is absent";
pub const REVIEW_TAB_RESOLUTION_OPERATION: &str = "resolve_review_tab_repository";
pub const REVIEW_TAB_ACCOUNT_NOT_IN_STORE: &str =
    "provider account for this connection is not recorded in the local store";
pub const REVIEW_TAB_REPO_NOT_CACHED: &str =
    "provider repository for this pull request is not in the local cache";
pub const REVIEW_TAB_NO_LOCAL_LINK: &str = "provider repository is not linked to a local clone";
pub const REVIEW_TAB_NO_MATCHING_REMOTE: &str =
    "no known local clone has a matching repository remote";
pub const REVIEW_TAB_AMBIGUOUS_LOCAL_LINK: &str =
    "multiple local clones have a matching repository remote";
pub const REVIEW_TAB_DANGLING_LINK: &str =
    "repository provider link references a repository that is absent";
pub const REVIEW_TAB_SELECTED_REMOTE_MISMATCH: &str =
    "selected local repository does not match the pull request repository";
const REVIEW_TAB_STALE_LINK_CHANGED: &str = "stale repository provider link changed during removal";
const REVIEW_TAB_RELINK_CHANGED: &str = "repository provider link changed during automatic relink";
pub const REVIEW_TAB_REPOSITORY_IDENTITY_CHANGED: &str =
    "review tab repository identity changed during inspection";
const ORIGIN_REMOTE_NAME: &str = "origin";
const MALFORMED_PROVIDER_ORIGIN: &str = "stored provider origin is malformed";
const DEFAULT_SSH_PORT: u16 = 22;
const DEFAULT_HTTPS_PORT: u16 = 443;
const LOCAL_REPOSITORY_NOT_FOUND: &str = "local repository is not recorded";
pub const LOCAL_REPOSITORY_NOT_ADMITTED: &str = "local repository has no admitted worktree";
const LOCAL_REPOSITORY_WORKTREE_UNAVAILABLE: &str = "local repository has no available worktree";
const GIT_DIRECTORY_NAME: &str = ".git";
const REMOTE_BRANCH_REVIEW_REPOSITORY_CHANGED: &str =
    "remote branch review repository identity changed during inspection";
const GITHUB_CLOUD_HOST: &str = "github.com";
const GITLAB_CLOUD_HOST: &str = "gitlab.com";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum LocalRepositoryIdResolution {
    Resolved { repo_path: String },
    Unavailable { reason: &'static str },
    NotAdmitted,
}

pub(crate) fn remote_matches_repository(
    remote: &RemoteRepositoryIdentitySnapshot,
    host: &str,
    port: u16,
    full_path: &str,
) -> bool {
    endpoint_matches_repository(
        (&remote.host, remote.port, remote.is_ssh, &remote.full_path),
        host,
        port,
        full_path,
    )
}

fn endpoint_matches_repository(
    (remote_host, remote_port, is_ssh, remote_path): (&str, u16, bool, &str),
    host: &str,
    port: u16,
    full_path: &str,
) -> bool {
    remote_host.eq_ignore_ascii_case(host)
        && ports_match(remote_port, port, is_ssh)
        && remote_path.eq_ignore_ascii_case(full_path)
}

pub(crate) fn ports_match(remote_port: u16, provider_port: u16, is_ssh: bool) -> bool {
    remote_port == provider_port
        || (is_ssh && remote_port == DEFAULT_SSH_PORT && provider_port == DEFAULT_HTTPS_PORT)
}

pub(crate) fn provider_origin_port(origin: &str) -> Result<u16, Error> {
    url::Url::parse(origin)
        .map_err(|_| Error::Validation { reason: MALFORMED_PROVIDER_ORIGIN.to_string() })?
        .port_or_known_default()
        .ok_or_else(|| Error::Validation { reason: MALFORMED_PROVIDER_ORIGIN.to_string() })
}

pub fn require_remote_url_linked(
    remote_url: &str,
    host: &str,
    origin: &str,
    full_path: &str,
) -> Result<(), Error> {
    let identity = providers::parse_remote_repository_identity(remote_url)
        .map_err(|_| start_refused::<Error>(PullRequestStartRejection::RemoteNotLinked))?;
    if endpoint_matches_repository(
        (identity.host(), identity.port(), identity.is_ssh(), &identity.full_path()),
        host,
        provider_origin_port(origin)?,
        full_path,
    ) {
        Ok(())
    } else {
        Err(start_refused(PullRequestStartRejection::RemoteNotLinked))
    }
}

fn repository_path_exists(path: &Path) -> Result<bool, Error> {
    path.try_exists().map_err(|source| Error::Repo {
        operation: REPOSITORY_PATH_CHECK_OPERATION,
        path: Some(path.to_path_buf()),
        detail: source.to_string(),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteRepositoryIdentitySnapshot {
    pub remote_name: String,
    pub host: String,
    pub port: u16,
    pub is_ssh: bool,
    pub full_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepositoryLinkDiscovery {
    pub canonical_git_dir: String,
    pub identities: Vec<RemoteRepositoryIdentitySnapshot>,
    pub failures: Vec<UnrecognizedRemote>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteBranchReviewSnapshot {
    pub canonical_git_dir: String,
    pub remote_ref_name: String,
    pub remote_url: String,
    pub source_branch: String,
    pub observed_oid: String,
}

#[derive(Debug, Clone, Serialize)]
pub enum RemoteBranchReviewSnapshotOutcome {
    Snapshot(RemoteBranchReviewSnapshot),
    Unavailable(RemoteBranchReviewUnavailableReason),
}

pub struct RemoteBranchReviewProviderTarget {
    pub provider_account_id: store::RecordId,
    pub repository: ProviderRepository,
}

pub type ReviewFuture<'a, T, E> = Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'a>>;

pub trait ReviewTabRepositoryAdmission {
    fn worktree(&self, git_dir: &Path) -> Result<Option<String>, Error>;

    fn candidate_git_dirs(&self) -> Result<Option<Vec<String>>, Error> {
        Ok(None)
    }

    fn discover(
        &self,
        repo_path: String,
        git_dir: String,
    ) -> ReviewFuture<'_, RepositoryLinkDiscovery, Error>;

    fn discover_for_relink(
        &self,
        repo_path: String,
        git_dir: String,
    ) -> ReviewFuture<'_, RepositoryLinkDiscovery, Error> {
        self.discover(repo_path, git_dir)
    }

    fn persist<'a>(
        &'a self,
        store: &'a store::SqlStore,
        repository: store::RepositoryRecord,
        provider_repository: store::ProviderRepositoryRecord,
        expected_link: Option<store::RepositoryProviderLinkRecord>,
        endpoint: ProviderEndpoint,
        updated_at: i64,
    ) -> ReviewFuture<'a, store::RepositoryProviderLinkOutcome, Error>;
}

pub struct ProviderEndpoint {
    pub host: String,
    pub port: u16,
}

pub async fn persist_review_tab_link(
    store: &store::SqlStore,
    admission: &impl ReviewTabRepositoryAdmission,
    repository: store::RepositoryRecord,
    provider_repository: store::ProviderRepositoryRecord,
    expected_link: Option<store::RepositoryProviderLinkRecord>,
    endpoint: &ProviderEndpoint,
    updated_at: i64,
) -> Result<store::RepositoryProviderLinkOutcome, Error> {
    let _guard = store.lock_provider_repository(provider_repository.id.clone()).await?;
    match expected_link {
        Some(link) => {
            let current = store
                .find_repository_provider_link_by_provider_repository(
                    provider_repository.id.clone(),
                )
                .await?;
            if current.as_ref() != Some(&link) {
                return Err(Error::Store {
                    operation: REVIEW_TAB_RESOLUTION_OPERATION,
                    table: store::REPOSITORY_PROVIDER_LINK_TABLE.to_string(),
                    detail: REVIEW_TAB_RELINK_CHANGED.to_string(),
                });
            }
            let (valid, _) = review_tab_link_validity(
                store,
                admission,
                &link,
                &endpoint.host,
                endpoint.port,
                &provider_repository.full_path,
                LinkInspection::Mutation,
            )
            .await?;
            if valid {
                return Ok(store::RepositoryProviderLinkOutcome::ProviderRepositoryAlreadyLinked(
                    link,
                ));
            }
            store
                .relink_repository_provider_link_if_current(
                    repository,
                    provider_repository,
                    updated_at,
                    link,
                )
                .await
        }
        None => {
            store
                .persist_repository_provider_link(repository, provider_repository, updated_at)
                .await
        }
    }
}

pub trait RemoteBranchReviewSource<E> {
    fn snapshot(
        &self,
        repo_path: String,
        remote_ref_name: String,
    ) -> ReviewFuture<'_, RemoteBranchReviewSnapshotOutcome, E>;

    fn target<'a>(
        &'a self,
        snapshot: &'a RemoteBranchReviewSnapshot,
    ) -> ReviewFuture<
        'a,
        Result<RemoteBranchReviewProviderTarget, RemoteBranchReviewUnavailableReason>,
        E,
    >;

    fn resolve_live<'a>(
        &'a self,
        target: &'a RemoteBranchReviewProviderTarget,
        source_branch: &'a str,
        observed_oid: &'a str,
    ) -> ReviewFuture<'a, ResolveRemoteBranchReviewResolution, E>;

    fn account_connected<'a>(
        &'a self,
        target: &'a RemoteBranchReviewProviderTarget,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;
}

pub trait PullRequestStartSource<E>: RemoteBranchReviewSource<E> {
    fn start_url<'a>(
        &'a self,
        target: &'a RemoteBranchReviewProviderTarget,
        source_branch: &'a str,
    ) -> ReviewFuture<'a, String, E>;
}

pub fn snapshot_remote_branch_review_at(
    canonical_git_dir: &Path,
    remote_ref_name: String,
) -> Result<RemoteBranchReviewSnapshotOutcome, Error> {
    let canonical_git_dir = canonical_git_dir
        .to_str()
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })?;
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

pub async fn resolve_remote_branch_review_provider_target(
    store: &store::SqlStore,
    provider: &crate::provider_service::ProviderService,
    snapshot: &RemoteBranchReviewSnapshot,
) -> Result<Result<RemoteBranchReviewProviderTarget, RemoteBranchReviewUnavailableReason>, Error> {
    let remote_identity = match providers::parse_remote_repository_identity(&snapshot.remote_url) {
        Ok(identity) => identity,
        Err(_) => return Ok(Err(RemoteBranchReviewUnavailableReason::UnrecognizedSelectedRemote)),
    };
    let accounts = provider.registered_inbox_accounts().await?;
    resolve_remote_branch_review_provider_target_with_accounts(
        store,
        provider,
        snapshot,
        remote_identity,
        accounts,
    )
    .await
}

pub async fn resolve_remote_branch_review_provider_target_with_accounts(
    store: &store::SqlStore,
    provider: &crate::provider_service::ProviderService,
    snapshot: &RemoteBranchReviewSnapshot,
    remote_identity: providers::RemoteRepositoryIdentity,
    accounts: Vec<crate::provider_service::InboxAccountId>,
) -> Result<Result<RemoteBranchReviewProviderTarget, RemoteBranchReviewUnavailableReason>, Error> {
    let host = store::ProviderHost::parse(remote_identity.host())?;
    let mut matching_accounts = Vec::new();
    for account in accounts {
        let identity =
            match provider.registered_connected_account_identity(&account.connection_id).await {
                Ok(identity) => identity,
                Err(Error::Validation { reason })
                    if reason == crate::provider_service::PROVIDER_ACCOUNT_NOT_CONNECTED =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            };
        if identity.0.host != host {
            continue;
        }
        let Some(stored) = store.find_provider_account(identity.1.clone()).await? else {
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
    let Some(repository) =
        store.find_provider_repository_by_full_path(account.id.clone(), full_path.clone()).await?
    else {
        return Ok(Err(RemoteBranchReviewUnavailableReason::ProviderRepositoryNotCached));
    };
    let local = store::LocalDirectoryPath::parse(&snapshot.canonical_git_dir)?;
    let Some(local) = store.find_repository_by_canonical_git_dir(local).await? else {
        return Ok(Err(RemoteBranchReviewUnavailableReason::RepositoryNotLinked));
    };
    let link =
        store.find_repository_provider_link_by_provider_repository(repository.id.clone()).await?;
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

pub async fn start_pull_request_url_for_target(
    provider: &crate::provider_service::ProviderService,
    target: &RemoteBranchReviewProviderTarget,
    source_branch: &str,
) -> Result<String, Error> {
    let connection = provider.connection(&target.repository.connection_id).await.map_err(
        |error| match error {
            Error::Validation { reason }
                if reason == crate::provider_service::PROVIDER_ACCOUNT_NOT_CONNECTED =>
            {
                Error::PullRequestStart { reason: PullRequestStartRejection::DisconnectedAccount }
            }
            other => other,
        },
    )?;
    let scope = connection.adapter.scope();
    let locator = identity::RepositoryLocator::parse(&target.repository.full_path)?;
    let detail = connection.adapter.repository(&locator).await?;
    if detail.remote_id.as_str() != target.repository.remote_id
        || detail.full_path != target.repository.full_path
    {
        return Err(Error::PullRequestStart { reason: PullRequestStartRejection::RemoteNotLinked });
    }
    let url = providers::pull_request_start::new_change_request_url(
        scope.instance().kind(),
        scope.instance().deployment(),
        scope.instance().web_origin(),
        &detail.full_path,
        detail.default_branch.as_deref(),
        source_branch,
    )?;
    crate::provider_commands::validate_change_request_browser_url(
        scope.instance().web_origin(),
        &url,
    )
}

pub struct LocalRemoteBranchReviewSource<'a> {
    pub store: &'a store::SqlStore,
    pub provider: &'a crate::provider_service::ProviderService,
    pub canonical_git_dir: &'a Path,
}

impl RemoteBranchReviewSource<Error> for LocalRemoteBranchReviewSource<'_> {
    fn snapshot(
        &self,
        repo_path: String,
        remote_ref_name: String,
    ) -> ReviewFuture<'_, RemoteBranchReviewSnapshotOutcome, Error> {
        Box::pin(async move {
            let metadata = git_engine::repository_metadata(&repo_path)?;
            if metadata.common() != self.canonical_git_dir {
                return Err(Error::Validation {
                    reason: REMOTE_BRANCH_REVIEW_REPOSITORY_CHANGED.to_string(),
                });
            }
            snapshot_remote_branch_review_at(self.canonical_git_dir, remote_ref_name)
        })
    }

    fn target<'a>(
        &'a self,
        snapshot: &'a RemoteBranchReviewSnapshot,
    ) -> ReviewFuture<
        'a,
        Result<RemoteBranchReviewProviderTarget, RemoteBranchReviewUnavailableReason>,
        Error,
    > {
        Box::pin(resolve_remote_branch_review_provider_target(self.store, self.provider, snapshot))
    }

    fn resolve_live<'a>(
        &'a self,
        target: &'a RemoteBranchReviewProviderTarget,
        source_branch: &'a str,
        observed_oid: &'a str,
    ) -> ReviewFuture<'a, ResolveRemoteBranchReviewResolution, Error> {
        Box::pin(self.provider.resolve_live_remote_branch_review(
            &target.provider_account_id,
            target.repository.clone(),
            source_branch,
            observed_oid,
        ))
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

impl PullRequestStartSource<Error> for LocalRemoteBranchReviewSource<'_> {
    fn start_url<'a>(
        &'a self,
        target: &'a RemoteBranchReviewProviderTarget,
        source_branch: &'a str,
    ) -> ReviewFuture<'a, String, Error> {
        Box::pin(start_pull_request_url_for_target(self.provider, target, source_branch))
    }
}

pub async fn resolve_remote_branch_review_for_local(
    store: &store::SqlStore,
    provider: &crate::provider_service::ProviderService,
    canonical_git_dir: &Path,
    request: ResolveRemoteBranchReviewRequest,
) -> Result<ResolveRemoteBranchReviewResolution, Error> {
    let source = LocalRemoteBranchReviewSource { store, provider, canonical_git_dir };
    let first = source.snapshot(request.repo_path.clone(), request.remote_ref_name.clone()).await?;
    resolve_remote_branch_review_impl(&source, request, first).await
}

pub async fn start_pull_request_url_for_local(
    store: &store::SqlStore,
    provider: &crate::provider_service::ProviderService,
    canonical_git_dir: &Path,
    request: ResolveRemoteBranchReviewRequest,
) -> Result<String, Error> {
    let source = LocalRemoteBranchReviewSource { store, provider, canonical_git_dir };
    let first = source.snapshot(request.repo_path.clone(), request.remote_ref_name.clone()).await?;
    start_pull_request_url_impl(&source, request, first).await
}

pub async fn check_start_pull_request_for_local(
    store: &store::SqlStore,
    provider: &crate::provider_service::ProviderService,
    canonical_git_dir: &Path,
    request: ResolveRemoteBranchReviewRequest,
) -> Result<(), Error> {
    start_pull_request_url_for_local(store, provider, canonical_git_dir, request).await?;
    Ok(())
}

pub fn start_refused<E: From<Error>>(reason: PullRequestStartRejection) -> E {
    Error::PullRequestStart { reason }.into()
}

pub async fn start_pull_request_url_impl<S, E>(
    source: &S,
    request: ResolveRemoteBranchReviewRequest,
    first: RemoteBranchReviewSnapshotOutcome,
) -> Result<String, E>
where
    S: PullRequestStartSource<E>,
    E: From<Error>,
{
    let RemoteBranchReviewSnapshotOutcome::Snapshot(first) = first else {
        return Err(start_refused::<E>(PullRequestStartRejection::RemoteNotLinked));
    };
    if first.observed_oid != request.expected_oid {
        return Err(start_refused::<E>(PullRequestStartRejection::StaleRemoteBranch));
    }
    let remote = providers::parse_remote_repository_identity(&first.remote_url)
        .map_err(|_| start_refused::<E>(PullRequestStartRejection::RemoteNotLinked))?;
    if !providers::pull_request_start::supported_cloud_host(remote.host()) {
        return Err(start_refused::<E>(PullRequestStartRejection::UnsupportedHost));
    }
    let target = source.target(&first).await?.map_err(|reason| match reason {
        RemoteBranchReviewUnavailableReason::DisconnectedAccount => {
            start_refused::<E>(PullRequestStartRejection::DisconnectedAccount)
        }
        _ => start_refused::<E>(PullRequestStartRejection::RemoteNotLinked),
    })?;
    let url = source.start_url(&target, &first.source_branch).await?;
    if !source.account_connected(&target).await {
        return Err(start_refused::<E>(PullRequestStartRejection::DisconnectedAccount));
    }
    let second = source.snapshot(request.repo_path, first.remote_ref_name.clone()).await?;
    let RemoteBranchReviewSnapshotOutcome::Snapshot(second) = second else {
        return Err(start_refused::<E>(PullRequestStartRejection::StaleRemoteBranch));
    };
    if second.canonical_git_dir != first.canonical_git_dir
        || second.remote_url != first.remote_url
        || second.source_branch != first.source_branch
        || second.observed_oid != first.observed_oid
    {
        return Err(start_refused::<E>(PullRequestStartRejection::StaleRemoteBranch));
    }
    let current = source
        .target(&second)
        .await?
        .map_err(|_| start_refused::<E>(PullRequestStartRejection::RemoteNotLinked))?;
    if current.provider_account_id != target.provider_account_id
        || current.repository.connection_id != target.repository.connection_id
        || current.repository.remote_id != target.repository.remote_id
        || current.repository.full_path != target.repository.full_path
    {
        return Err(start_refused::<E>(PullRequestStartRejection::RemoteNotLinked));
    }
    Ok(url)
}

fn unavailable(reason: RemoteBranchReviewUnavailableReason) -> ResolveRemoteBranchReviewResolution {
    ResolveRemoteBranchReviewResolution::Unavailable { reason }
}

pub async fn resolve_remote_branch_review_impl<S, E>(
    source: &S,
    request: ResolveRemoteBranchReviewRequest,
    first: RemoteBranchReviewSnapshotOutcome,
) -> Result<ResolveRemoteBranchReviewResolution, E>
where
    S: RemoteBranchReviewSource<E>,
{
    let first = match first {
        RemoteBranchReviewSnapshotOutcome::Snapshot(snapshot) => snapshot,
        RemoteBranchReviewSnapshotOutcome::Unavailable(reason) => return Ok(unavailable(reason)),
    };
    if first.observed_oid != request.expected_oid {
        return Ok(unavailable(RemoteBranchReviewUnavailableReason::StaleExpectedOid));
    }
    let target = source.target(&first).await?;
    let target = match target {
        Ok(target) => target,
        Err(reason) => return Ok(unavailable(reason)),
    };
    let resolution =
        source.resolve_live(&target, &first.source_branch, &first.observed_oid).await?;
    if !matches!(resolution, ResolveRemoteBranchReviewResolution::Resolved { .. }) {
        return Ok(resolution);
    }
    if !source.account_connected(&target).await {
        return Ok(unavailable(RemoteBranchReviewUnavailableReason::DisconnectedAccount));
    }
    let second = source.snapshot(request.repo_path, first.remote_ref_name.clone()).await?;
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
    let current_target = source.target(&second).await?;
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

pub fn partition_remote_identities(
    remotes: &[git_engine::RemoteEntry],
) -> (Vec<RemoteRepositoryIdentitySnapshot>, Vec<UnrecognizedRemote>) {
    let mut identities = Vec::with_capacity(remotes.len());
    let mut failures = Vec::new();
    for remote in remotes {
        match providers::parse_remote_repository_identity(&remote.sanitized_url) {
            Ok(identity) => identities.push(RemoteRepositoryIdentitySnapshot {
                remote_name: remote.name.clone(),
                host: identity.host().to_string(),
                port: identity.port(),
                is_ssh: identity.is_ssh(),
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

pub fn repository_link_discovery(
    repo_path: &Path,
    canonical_git_dir: &Path,
) -> shared_errors::Result<RepositoryLinkDiscovery> {
    let repo_path = repo_path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })?;
    let remotes = with_configured_urls(
        git_engine::list_remotes(repo_path)?,
        git_engine::list_configured_remotes(repo_path)?,
    );
    repository_link_discovery_from_remotes(canonical_git_dir, &remotes)
}

fn with_configured_urls(
    mut effective: Vec<git_engine::RemoteEntry>,
    configured: Vec<git_engine::RemoteEntry>,
) -> Vec<git_engine::RemoteEntry> {
    let rewritten: Vec<git_engine::RemoteEntry> =
        configured.into_iter().filter(|entry| !effective.contains(entry)).collect();
    effective.extend(rewritten);
    effective
}

fn repository_link_discovery_from_remotes(
    canonical_git_dir: &Path,
    remotes: &[git_engine::RemoteEntry],
) -> shared_errors::Result<RepositoryLinkDiscovery> {
    let utf8 = |path: &Path| {
        path.to_str()
            .map(str::to_string)
            .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_string() })
    };
    let canonical_git_dir = utf8(canonical_git_dir)?;
    let (identities, failures) = partition_remote_identities(remotes);
    Ok(RepositoryLinkDiscovery { canonical_git_dir, identities, failures })
}

pub fn checked_repository_link_discovery(
    repo_path: &Path,
    canonical_git_dir: &Path,
    expected_git_dir: &Path,
) -> shared_errors::Result<RepositoryLinkDiscovery> {
    if canonical_git_dir != expected_git_dir {
        return Err(Error::Validation {
            reason: REVIEW_TAB_REPOSITORY_IDENTITY_CHANGED.to_string(),
        });
    }
    repository_link_discovery(repo_path, canonical_git_dir)
}

pub fn checked_admitted_repository_link_discovery(
    scope: &RepositoryScope,
    admission: &RepositoryAdmission,
    expected_git_dir: &Path,
) -> shared_errors::Result<RepositoryLinkDiscovery> {
    validate_relink_admission(scope, admission)?;
    let discovery = discover_admitted_repository_link(admission, expected_git_dir);
    validate_relink_admission(scope, admission)?;
    discovery
}

pub fn discover_admitted_repository_link(
    admission: &RepositoryAdmission,
    expected_git_dir: &Path,
) -> shared_errors::Result<RepositoryLinkDiscovery> {
    admission
        .with_checked_directory(|directory| {
            if admission.common() != expected_git_dir {
                return Err(Error::Validation {
                    reason: REVIEW_TAB_REPOSITORY_IDENTITY_CHANGED.to_string(),
                });
            }
            let remotes = with_configured_urls(
                git_engine::list_remotes_pinned(directory)?,
                git_engine::list_configured_remotes_pinned(directory)?,
            );
            repository_link_discovery_from_remotes(admission.common(), &remotes)
        })
        .map_err(|error| match error {
            Error::Validation { .. } | Error::Repo { .. } | Error::RepositoryNotFound { .. } => {
                Error::RepositoryPathUnavailable { path: admission.local().to_path_buf() }
            }
            other => other,
        })
}

pub fn checked_relink_repository_link_discovery(
    scope: &RepositoryScope,
    repo_path: &Path,
    expected_git_dir: &Path,
) -> shared_errors::Result<RepositoryLinkDiscovery> {
    let admission = scope.admit(repo_path).map_err(|error| match error {
        Error::Validation { .. } => {
            Error::RepositoryPathUnavailable { path: repo_path.to_path_buf() }
        }
        other => other,
    })?;
    checked_admitted_repository_link_discovery(scope, &admission, expected_git_dir)
}

fn validate_relink_admission(
    scope: &RepositoryScope,
    admission: &RepositoryAdmission,
) -> shared_errors::Result<()> {
    scope.validate_repository_admission(admission).map_err(|error| match error {
        Error::Validation { .. } => {
            Error::RepositoryPathUnavailable { path: admission.local().to_path_buf() }
        }
        other => other,
    })
}

pub async fn resolve_forward_link_for_local(
    store: &store::SqlStore,
    repo_path: &Path,
    canonical_git_dir: &Path,
) -> Result<ForwardRepositoryLinkOutcome, Error> {
    let discovery = repository_link_discovery(repo_path, canonical_git_dir)?;
    resolve_forward_link(store, discovery).await
}

pub async fn resolve_reverse_link_for_remote_url(
    store: &store::SqlStore,
    remote_url: &str,
) -> Result<ReverseRepositoryLinkResolution, Error> {
    let identity = providers::parse_remote_repository_identity(remote_url)?;
    let host = store::ProviderHost::parse(identity.host())?;
    resolve_reverse_link(store, host, identity.port(), identity.is_ssh(), identity.full_path())
        .await
}

pub async fn resolve_local_repository_id_with_admission<A: ReviewTabRepositoryAdmission>(
    store: &store::SqlStore,
    local_repository_id: &str,
    admission: &A,
) -> Result<LocalRepositoryIdResolution, Error> {
    let id = store::RecordId::parse(local_repository_id)?;
    let Some(repository) = store.find_repository(id).await? else {
        return Ok(LocalRepositoryIdResolution::Unavailable { reason: LOCAL_REPOSITORY_NOT_FOUND });
    };
    let Some(repo_path) = admission.worktree(Path::new(repository.canonical_git_dir.as_str()))?
    else {
        return Ok(LocalRepositoryIdResolution::NotAdmitted);
    };
    Ok(LocalRepositoryIdResolution::Resolved { repo_path })
}

pub async fn resolve_local_repository_id(
    store: &store::SqlStore,
    local_repository_id: &str,
) -> Result<LocalRepositoryIdResolution, Error> {
    let id = store::RecordId::parse(local_repository_id)?;
    let Some(repository) = store.find_repository(id).await? else {
        return Ok(LocalRepositoryIdResolution::Unavailable { reason: LOCAL_REPOSITORY_NOT_FOUND });
    };
    let common = Path::new(repository.canonical_git_dir.as_str());
    Ok(match validated_local_worktree(common) {
        Ok(repo_path) => LocalRepositoryIdResolution::Resolved { repo_path },
        Err(unavailable) => unavailable,
    })
}

fn validated_local_worktree(common: &Path) -> Result<String, LocalRepositoryIdResolution> {
    let unavailable = || LocalRepositoryIdResolution::Unavailable {
        reason: LOCAL_REPOSITORY_WORKTREE_UNAVAILABLE,
    };
    let common = common.canonicalize().map_err(|_| unavailable())?;
    let listing_root = if common.file_name() == Some(std::ffi::OsStr::new(GIT_DIRECTORY_NAME)) {
        common.parent().ok_or_else(unavailable)?
    } else {
        common.as_path()
    };
    let listing_path = listing_root.to_str().ok_or_else(unavailable)?;
    let worktrees = git_engine::list_worktrees(listing_path).map_err(|_| unavailable())?;
    for worktree in worktrees {
        if worktree.unavailable_reason.is_some() {
            continue;
        }
        let path = Path::new(&worktree.path).canonicalize().map_err(|_| unavailable())?;
        let repo_path = path.to_str().ok_or_else(unavailable)?;
        let metadata = git_engine::repository_metadata(repo_path).map_err(|_| unavailable())?;
        if metadata.common() == common.as_path() {
            return Ok(repo_path.to_owned());
        }
    }
    Err(unavailable())
}

fn now_unix_seconds() -> shared_errors::Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::Validation { reason: format!("{CLOCK_OPERATION}: {error}") })?;
    i64::try_from(elapsed.as_secs())
        .map_err(|_| Error::Validation { reason: UNREPRESENTABLE_TIMESTAMP.to_string() })
}

// see NGG-344: the provider repository must already be cached; a git remote
// alone cannot produce the provider's numeric remote_repository_id.
pub async fn persist_forward_link(
    store: &store::SqlStore,
    canonical_git_dir: String,
    provider_repository: store::ProviderRepositoryRecord,
    linked: LinkedProviderRepository,
) -> Result<ForwardRepositoryLinkResolution, Error> {
    let _guard = store.lock_provider_repository(provider_repository.id.clone()).await?;
    let repository =
        local_repository_record(store, &canonical_git_dir, &provider_repository).await?;

    let updated_at = now_unix_seconds()?;
    let outcome =
        store.persist_repository_provider_link(repository, provider_repository, updated_at).await?;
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

async fn local_repository_record(
    store: &store::SqlStore,
    canonical_git_dir: &str,
    provider_repository: &store::ProviderRepositoryRecord,
) -> Result<store::RepositoryRecord, Error> {
    let local_directory = store::LocalDirectoryPath::parse(canonical_git_dir)?;
    let existing_repository =
        store.find_repository_by_canonical_git_dir(local_directory.clone()).await?;
    match existing_repository {
        Some(mut record) => {
            record.display_name = provider_repository.display_name.clone();
            Ok(record)
        }
        None => {
            let id = store::RecordId::generate()?;
            let last_opened_at = now_unix_seconds()?;
            Ok(store::RepositoryRecord {
                id,
                canonical_git_dir: local_directory,
                display_name: provider_repository.display_name.clone(),
                last_opened_at,
                pinned_rank: None,
            })
        }
    }
}

async fn persisted_link_remote_id(
    store: &store::SqlStore,
    canonical_git_dir: Option<&str>,
    account_id: &store::RecordId,
) -> Result<Option<String>, Error> {
    let Some(canonical_git_dir) = canonical_git_dir else {
        return Ok(None);
    };
    let local_directory = store::LocalDirectoryPath::parse(canonical_git_dir)?;
    let Some(repository) = store.find_repository_by_canonical_git_dir(local_directory).await?
    else {
        return Ok(None);
    };
    let Some(link) = store.find_repository_provider_link_by_local_repository(repository.id).await?
    else {
        return Ok(None);
    };
    let linked = store.find_provider_repository(link.provider_repository_id).await?;
    Ok(linked
        .filter(|record| record.provider_account_id == *account_id)
        .map(|record| record.remote_repository_id))
}

async fn superseded_local_link(
    store: &store::SqlStore,
    canonical_git_dir: Option<&str>,
    cached_matches: &[(store::ProviderRepositoryRecord, LinkedProviderRepository)],
) -> Result<Option<ForwardRepositoryLinkResolution>, Error> {
    let Some(canonical_git_dir) = canonical_git_dir else {
        return Ok(None);
    };
    let local_directory = store::LocalDirectoryPath::parse(canonical_git_dir)?;
    let Some(local) = store.find_repository_by_canonical_git_dir(local_directory).await? else {
        return Ok(None);
    };
    let Some(link) = store.find_repository_provider_link_by_local_repository(local.id).await?
    else {
        return Ok(None);
    };
    let Some(history) = store.find_provider_repository_history(link.provider_repository_id).await?
    else {
        return Ok(Some(ForwardRepositoryLinkResolution::Unavailable));
    };
    if !history.superseded {
        return Ok(None);
    }
    let replacement_remote_id = cached_matches
        .iter()
        .find(|(record, _)| {
            record.provider_account_id == history.repository.provider_account_id
                && record.full_path.eq_ignore_ascii_case(&history.repository.full_path)
        })
        .map(|(record, _)| record.remote_repository_id.clone());
    Ok(Some(ForwardRepositoryLinkResolution::Superseded {
        full_path: history.repository.full_path,
        replacement_remote_id,
    }))
}

pub async fn resolve_forward_link(
    store: &store::SqlStore,
    discovery: RepositoryLinkDiscovery,
) -> Result<ForwardRepositoryLinkOutcome, Error> {
    let RepositoryLinkDiscovery { canonical_git_dir, identities, failures } = discovery;
    resolve_forward_link_with_target(store, Some(canonical_git_dir), identities, failures).await
}

pub async fn resolve_remote_forward_link(
    store: &store::SqlStore,
    remotes: &[git_engine::RemoteEntry],
) -> Result<ForwardRepositoryLinkOutcome, Error> {
    let (identities, failures) = partition_remote_identities(remotes);
    resolve_forward_link_with_target(store, None, identities, failures).await
}

pub async fn resolve_ownership_provider_kind(
    store: &store::SqlStore,
    remotes: &[git_engine::RemoteEntry],
) -> Result<Option<ProviderKind>, Error> {
    let (identities, failures) = partition_remote_identities(remotes);
    if !failures.is_empty() {
        return Ok(None);
    }
    let mut kind = None;
    for identity in identities {
        let mut remote_kind = match identity.host.as_str() {
            GITHUB_CLOUD_HOST => Some(ProviderKind::GitHub),
            GITLAB_CLOUD_HOST => Some(ProviderKind::GitLab),
            _ => None,
        };
        let host = store::ProviderHost::parse(&identity.host)?;
        for account in store.find_provider_accounts_by_host(host).await? {
            if !ports_match(identity.port, provider_origin_port(&account.origin)?, identity.is_ssh)
            {
                continue;
            }
            let account_kind =
                crate::stack_convert::stored_provider_kind_to_dto(account.provider_kind);
            if remote_kind.is_some_and(|previous| previous != account_kind) {
                return Ok(None);
            }
            remote_kind = Some(account_kind);
        }
        let Some(current) = remote_kind else {
            return Ok(None);
        };
        if kind.is_some_and(|previous| previous != current) {
            return Ok(None);
        }
        kind = Some(current);
    }
    Ok(kind)
}

async fn resolve_forward_link_with_target(
    store: &store::SqlStore,
    canonical_git_dir: Option<String>,
    identities: Vec<RemoteRepositoryIdentitySnapshot>,
    failures: Vec<UnrecognizedRemote>,
) -> Result<ForwardRepositoryLinkOutcome, Error> {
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
    let mut cached_matches: Vec<(store::ProviderRepositoryRecord, LinkedProviderRepository)> =
        Vec::new();
    let mut origin_record_ids: Vec<store::RecordId> = Vec::new();
    for identity in &identities {
        let lookup_host = store::ProviderHost::parse(&identity.host)?;
        let accounts = store.find_provider_accounts_by_host(lookup_host).await?;
        let mut endpoint_accounts = Vec::new();
        for account in accounts {
            if ports_match(identity.port, provider_origin_port(&account.origin)?, identity.is_ssh) {
                endpoint_accounts.push(account);
            }
        }
        if endpoint_accounts.is_empty() {
            if !unconnected_hosts.contains(&identity.host) {
                unconnected_hosts.push(identity.host.clone());
            }
            continue;
        }
        let account_ids: Vec<store::RecordId> =
            endpoint_accounts.iter().map(|account| account.id.clone()).collect();
        let cached = store
            .find_provider_repositories_by_accounts_and_full_path(
                account_ids,
                identity.full_path.clone(),
            )
            .await?;
        for account in endpoint_accounts {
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
        for record in cached {
            if identity.remote_name == ORIGIN_REMOTE_NAME {
                origin_record_ids.push(record.id.clone());
            }
            if cached_matches.iter().any(|(existing, _)| existing.id == record.id) {
                continue;
            }
            let linked = LinkedProviderRepository {
                provider_account_id: record.provider_account_id.as_str().to_string(),
                host: identity.host.clone(),
                full_path: record.full_path.clone(),
            };
            cached_matches.push((record, linked));
        }
    }

    if let Some(resolution) =
        superseded_local_link(store, canonical_git_dir.as_deref(), &cached_matches).await?
    {
        return Ok(ForwardRepositoryLinkOutcome {
            resolution,
            unrecognized_remotes: failures,
            unconnected_hosts,
        });
    }

    if candidates.is_empty() {
        return Ok(ForwardRepositoryLinkOutcome {
            resolution: ForwardRepositoryLinkResolution::UnconnectedHost,
            unrecognized_remotes: failures,
            unconnected_hosts,
        });
    }

    let origin_positions: Vec<usize> = cached_matches
        .iter()
        .enumerate()
        .filter(|(_, (record, _))| origin_record_ids.contains(&record.id))
        .map(|(position, _)| position)
        .collect();
    if cached_matches.len() > 1
        && let [position] = origin_positions[..]
    {
        let preferred = cached_matches.swap_remove(position);
        cached_matches = vec![preferred];
    }

    // see NGG-344: the cache check is mandatory on every path, single
    // candidate included, so an unverified folding never resolves silently.
    let resolution = if cached_matches.len() == 1 {
        let (provider_repository, linked) = cached_matches.remove(0);
        match canonical_git_dir {
            Some(canonical_git_dir) => {
                persist_forward_link(store, canonical_git_dir, provider_repository, linked).await?
            }
            None => ForwardRepositoryLinkResolution::Resolved { repository: linked },
        }
    } else if cached_matches.is_empty() && candidates.len() == 1 {
        let (account_id, linked) = candidates.remove(0);
        let linked_remote_id =
            persisted_link_remote_id(store, canonical_git_dir.as_deref(), &account_id).await?;
        ForwardRepositoryLinkResolution::Unverified { repository: linked, linked_remote_id }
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
    port: u16,
    is_ssh: bool,
    full_path: String,
) -> Result<ReverseRepositoryLinkResolution, Error> {
    let reported_host = host.as_str().to_string();
    let accounts = store.find_provider_accounts_by_host(host).await?;
    let mut endpoint_accounts = Vec::new();
    for account in accounts {
        if ports_match(port, provider_origin_port(&account.origin)?, is_ssh) {
            endpoint_accounts.push(account);
        }
    }
    if endpoint_accounts.is_empty() {
        return Ok(ReverseRepositoryLinkResolution::UnconnectedHost { host: reported_host });
    }

    let account_ids: Vec<store::RecordId> =
        endpoint_accounts.iter().map(|account| account.id.clone()).collect();
    let linked = store
        .find_linked_repositories_by_accounts_and_full_path(account_ids, full_path.clone())
        .await?;
    let mut resolved: Vec<(LinkedProviderRepository, store::RecordId)> = Vec::new();
    for (provider_repository, link, repository) in linked {
        let local_repository_id = link.local_repository_id.clone();
        let Some(repository) = repository else {
            return Err(Error::Store {
                operation: REVERSE_LINK_OPERATION,
                table: store::REPOSITORY_TABLE.to_string(),
                detail: format!("{DANGLING_LINK_REPOSITORY}: {local_repository_id}"),
            });
        };
        resolved.push((
            LinkedProviderRepository {
                provider_account_id: provider_repository.provider_account_id.as_str().to_string(),
                host: reported_host.clone(),
                full_path: provider_repository.full_path.clone(),
            },
            repository.id,
        ));
    }

    match resolved.len() {
        0 => Ok(ReverseRepositoryLinkResolution::NotLocal),
        1 => {
            let (_, local_repository_id) = resolved.remove(0);
            Ok(ReverseRepositoryLinkResolution::Resolved {
                local_repository_id: local_repository_id.as_str().to_string(),
            })
        }
        _ => Ok(ReverseRepositoryLinkResolution::Ambiguous {
            candidates: resolved.into_iter().map(|(linked, _)| linked).collect(),
        }),
    }
}

enum LinkInspection {
    Admission,
    Mutation,
}

async fn review_tab_link_validity(
    store: &store::SqlStore,
    admission: &impl ReviewTabRepositoryAdmission,
    link: &store::RepositoryProviderLinkRecord,
    host: &str,
    port: u16,
    full_path: &str,
    inspection: LinkInspection,
) -> Result<(bool, bool), Error> {
    let local = store.find_repository(link.local_repository_id.clone()).await?;
    let Some(local) = local else {
        return Ok((false, false));
    };
    let git_dir = Path::new(local.canonical_git_dir.as_str());
    if !repository_path_exists(git_dir)? {
        return Ok((false, false));
    }
    match admission.worktree(git_dir) {
        Ok(Some(repo_path)) => {
            if !repository_path_exists(Path::new(&repo_path))? {
                return Ok((false, false));
            }
            let git_dir = local.canonical_git_dir.as_str().to_string();
            let discovery = match inspection {
                LinkInspection::Admission => admission.discover(repo_path, git_dir).await,
                LinkInspection::Mutation => admission.discover_for_relink(repo_path, git_dir).await,
            };
            match discovery {
                Ok(discovery) => Ok((
                    discovery
                        .identities
                        .iter()
                        .any(|remote| remote_matches_repository(remote, host, port, full_path)),
                    false,
                )),
                Err(Error::Repo { .. }) => Ok((false, false)),
                Err(error)
                    if error.is_repository_unavailable()
                        || matches!(error, Error::RepositoryNotInSession { .. }) =>
                {
                    Ok((false, true))
                }
                Err(error) => Err(error),
            }
        }
        Ok(None) => Ok((false, true)),
        Err(Error::Repo { .. }) => Ok((false, false)),
        Err(error) => Err(error),
    }
}

async fn find_cached_account_and_repository(
    store: &store::SqlStore,
    identity: &crate::review_drafts::ConnectedAccountIdentity,
    connection_id: &str,
    remote_id: &str,
    detail_prefix: &str,
) -> Result<(store::ProviderAccountRecord, store::ProviderRepositoryRecord), Error> {
    let account = store
        .find_provider_account_by_natural_key(
            identity.provider_kind,
            identity.host.clone(),
            identity.origin.canonical(),
            identity.remote_account_id.clone(),
        )
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PROVIDER_ACCOUNT_TABLE,
            detail: format!(
                "{detail_prefix}{REVIEW_TAB_ACCOUNT_NOT_IN_STORE}: connection {connection_id}"
            ),
        })?;
    let repository = store
        .find_provider_repository_by_remote_id(account.id.clone(), remote_id.to_string())
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PROVIDER_REPOSITORY_TABLE,
            detail: format!("{detail_prefix}{REVIEW_TAB_REPO_NOT_CACHED}: remote_id {remote_id}"),
        })?;
    Ok((account, repository))
}

pub async fn resolve_review_tab_repository_impl(
    store: &store::SqlStore,
    identity: &crate::review_drafts::ConnectedAccountIdentity,
    connection_id: &str,
    remote_id: &str,
    admission: impl ReviewTabRepositoryAdmission,
) -> Result<(store::RecordId, String, Vec<Error>), Error> {
    let operation_prefix = format!("{REVIEW_TAB_RESOLUTION_OPERATION}: ");
    let (account, provider_repository) = find_cached_account_and_repository(
        store,
        identity,
        connection_id,
        remote_id,
        &operation_prefix,
    )
    .await?;
    let origin_port = provider_origin_port(&account.origin)?;
    let existing_link = store
        .find_repository_provider_link_by_provider_repository(provider_repository.id.clone())
        .await?;
    let candidate_git_dirs = admission.candidate_git_dirs()?;
    if let (Some(link), Some(git_dirs)) = (&existing_link, &candidate_git_dirs) {
        let linked_repository = store.find_repository(link.local_repository_id.clone()).await?;
        let in_scope = linked_repository.is_some_and(|repository| {
            git_dirs.iter().any(|git_dir| {
                Path::new(git_dir) == Path::new(repository.canonical_git_dir.as_str())
            })
        });
        if !in_scope {
            return Err(Error::RepositoryNotInSession { path: None });
        }
    }
    let mut ungranted_link = None;
    let link = if let Some(link) = existing_link {
        let (valid, missing_grant) = review_tab_link_validity(
            store,
            &admission,
            &link,
            account.host.as_str(),
            origin_port,
            &provider_repository.full_path,
            LinkInspection::Admission,
        )
        .await?;
        if valid {
            Some(link)
        } else if missing_grant {
            ungranted_link = Some(link);
            None
        } else {
            let _guard = store.lock_provider_repository(provider_repository.id.clone()).await?;
            let current = store
                .find_repository_provider_link_by_provider_repository(
                    provider_repository.id.clone(),
                )
                .await?;
            if current.as_ref() != Some(&link) {
                return Err(Error::Store {
                    operation: REVIEW_TAB_RESOLUTION_OPERATION,
                    table: store::REPOSITORY_PROVIDER_LINK_TABLE.to_string(),
                    detail: REVIEW_TAB_STALE_LINK_CHANGED.to_string(),
                });
            }
            let (valid, missing_grant) = review_tab_link_validity(
                store,
                &admission,
                &link,
                account.host.as_str(),
                origin_port,
                &provider_repository.full_path,
                LinkInspection::Admission,
            )
            .await?;
            if valid {
                Some(link)
            } else if missing_grant {
                ungranted_link = Some(link);
                None
            } else {
                let removed = store
                    .remove_repository_provider_link(
                        provider_repository.id.clone(),
                        link.id,
                        link.local_repository_id,
                    )
                    .await?;
                if removed == 0 {
                    return Err(Error::Store {
                        operation: REVIEW_TAB_RESOLUTION_OPERATION,
                        table: store::REPOSITORY_PROVIDER_LINK_TABLE.to_string(),
                        detail: REVIEW_TAB_STALE_LINK_CHANGED.to_string(),
                    });
                }
                None
            }
        }
    } else {
        None
    };
    let (link, recoveries) = match link {
        Some(link) => (link, Vec::new()),
        None => {
            let (grant_ids, mut recoveries) = match candidate_git_dirs {
                Some(ids) => (ids, Vec::new()),
                None => {
                    let grants =
                        store::load_authorized_repositories(store, store::DurableGrantee::Gui)?;
                    (
                        grants.grants.into_iter().map(|grant| grant.identity).collect(),
                        grants.recoveries,
                    )
                }
            };
            let mut candidates = BTreeMap::new();
            for git_dir in grant_ids {
                match admission.worktree(Path::new(&git_dir)) {
                    Ok(Some(path)) => {
                        candidates.insert(git_dir, path);
                    }
                    Ok(None) => {}
                    Err(error) => recoveries.push(error),
                }
            }
            let candidate_count = candidates.len();
            let mut healthy_count = 0;
            let mut matching = Vec::new();
            for (git_dir, repo_path) in candidates {
                let path = Path::new(&repo_path);
                if !repository_path_exists(path)? {
                    continue;
                }
                let discovery = match admission.discover(repo_path, git_dir.clone()).await {
                    Ok(discovery) => discovery,
                    Err(error) => return Err(error),
                };
                healthy_count += 1;
                if discovery.identities.iter().any(|remote| {
                    remote_matches_repository(
                        remote,
                        account.host.as_str(),
                        origin_port,
                        &provider_repository.full_path,
                    )
                }) {
                    matching.push(git_dir);
                }
            }
            let git_dir = match matching.len() {
                1 => matching.remove(0),
                0 => {
                    if let Some(link) = ungranted_link {
                        let repository = store
                            .find_repository(link.local_repository_id)
                            .await?
                            .ok_or_else(|| Error::Store {
                                operation: REVIEW_TAB_RESOLUTION_OPERATION,
                                table: store::REPOSITORY_TABLE.to_string(),
                                detail: REVIEW_TAB_DANGLING_LINK.to_string(),
                            })?;
                        return Err(Error::RepositoryNotInSession {
                            path: Some(
                                Path::new(repository.canonical_git_dir.as_str()).to_path_buf(),
                            ),
                        });
                    }
                    if healthy_count == 0 && !recoveries.is_empty() {
                        return Err(recoveries.remove(0));
                    }
                    let reason = if candidate_count == 0 {
                        REVIEW_TAB_NO_LOCAL_LINK
                    } else {
                        REVIEW_TAB_NO_MATCHING_REMOTE
                    };
                    return Err(Error::RecordNotFound {
                        table: store::REPOSITORY_PROVIDER_LINK_TABLE,
                        detail: format!(
                            "{REVIEW_TAB_RESOLUTION_OPERATION}: {reason}: \
                             remote_id {remote_id}"
                        ),
                    });
                }
                _ => {
                    return Err(Error::RecordNotFound {
                        table: store::REPOSITORY_PROVIDER_LINK_TABLE,
                        detail: format!(
                            "{REVIEW_TAB_RESOLUTION_OPERATION}: {REVIEW_TAB_AMBIGUOUS_LOCAL_LINK}: \
                             remote_id {remote_id}"
                        ),
                    });
                }
            };
            let repository = local_repository_record(store, &git_dir, &provider_repository).await?;
            let expected_link = ungranted_link.clone();
            let outcome = admission
                .persist(
                    store,
                    repository.clone(),
                    provider_repository,
                    ungranted_link,
                    ProviderEndpoint { host: account.host.as_str().to_string(), port: origin_port },
                    now_unix_seconds()?,
                )
                .await?;
            let link = match outcome {
                store::RepositoryProviderLinkOutcome::Linked(link) => link,
                store::RepositoryProviderLinkOutcome::ProviderRepositoryAlreadyLinked(link) => {
                    if expected_link.as_ref() != Some(&link) {
                        let linked = store
                            .find_repository(link.local_repository_id.clone())
                            .await?
                            .ok_or_else(|| Error::Store {
                                operation: REVIEW_TAB_RESOLUTION_OPERATION,
                                table: store::REPOSITORY_TABLE.to_string(),
                                detail: REVIEW_TAB_DANGLING_LINK.to_string(),
                            })?;
                        if !linked.canonical_git_dir.as_str().eq_ignore_ascii_case(&git_dir) {
                            return Err(Error::RecordNotFound {
                                table: store::REPOSITORY_PROVIDER_LINK_TABLE,
                                detail: format!(
                                    "{REVIEW_TAB_RESOLUTION_OPERATION}: {REVIEW_TAB_AMBIGUOUS_LOCAL_LINK}: \
                                     remote_id {remote_id}"
                                ),
                            });
                        }
                    }
                    link
                }
                _ => {
                    return Err(Error::RecordNotFound {
                        table: store::REPOSITORY_PROVIDER_LINK_TABLE,
                        detail: format!(
                            "{REVIEW_TAB_RESOLUTION_OPERATION}: {REVIEW_TAB_AMBIGUOUS_LOCAL_LINK}: \
                             remote_id {remote_id}"
                        ),
                    });
                }
            };
            (link, recoveries)
        }
    };
    let local_repository_id = link.local_repository_id.clone();
    let repository =
        store.find_repository(link.local_repository_id).await?.ok_or_else(|| Error::Store {
            operation: REVIEW_TAB_RESOLUTION_OPERATION,
            table: store::REPOSITORY_TABLE.to_string(),
            detail: format!("{REVIEW_TAB_DANGLING_LINK}: {local_repository_id}"),
        })?;
    Ok((local_repository_id, repository.canonical_git_dir.as_str().to_string(), recoveries))
}

pub async fn link_review_tab_repository_impl(
    store: &store::SqlStore,
    identity: &crate::review_drafts::ConnectedAccountIdentity,
    connection_id: &str,
    remote_id: &str,
    discovery: RepositoryLinkDiscovery,
) -> Result<(), Error> {
    link_review_tab_repository_with_scope(
        store,
        identity,
        connection_id,
        remote_id,
        discovery,
        None,
    )
    .await
}

pub async fn link_review_tab_repository_admitted(
    store: &store::SqlStore,
    identity: &crate::review_drafts::ConnectedAccountIdentity,
    connection_id: &str,
    remote_id: &str,
    discovery: RepositoryLinkDiscovery,
    admitted_common: &Path,
) -> Result<(), Error> {
    link_review_tab_repository_with_scope(
        store,
        identity,
        connection_id,
        remote_id,
        discovery,
        Some(admitted_common),
    )
    .await
}

async fn link_review_tab_repository_with_scope(
    store: &store::SqlStore,
    identity: &crate::review_drafts::ConnectedAccountIdentity,
    connection_id: &str,
    remote_id: &str,
    discovery: RepositoryLinkDiscovery,
    admitted_common: Option<&Path>,
) -> Result<(), Error> {
    let (account, repository) =
        find_cached_account_and_repository(store, identity, connection_id, remote_id, "").await?;
    let origin_port = provider_origin_port(&account.origin)?;
    if !discovery.identities.iter().any(|remote| {
        remote_matches_repository(remote, account.host.as_str(), origin_port, &repository.full_path)
    }) {
        return Err(Error::RecordNotFound {
            table: store::REPOSITORY_PROVIDER_LINK_TABLE,
            detail: REVIEW_TAB_SELECTED_REMOTE_MISMATCH.to_string(),
        });
    }
    let _guard = store.lock_provider_repository(repository.id.clone()).await?;
    let local = local_repository_record(store, &discovery.canonical_git_dir, &repository).await?;
    if let Some(admitted_common) = admitted_common {
        if admitted_common != Path::new(&discovery.canonical_git_dir) {
            return Err(Error::RepositoryNotInSession {
                path: Some(Path::new(&discovery.canonical_git_dir).to_path_buf()),
            });
        }
        let current = store
            .find_repository_provider_link_by_provider_repository(repository.id.clone())
            .await?;
        if current.is_some_and(|link| link.local_repository_id != local.id) {
            return Err(Error::RepositoryNotInSession { path: None });
        }
    }
    let outcome =
        store.relink_repository_provider_link(local, repository, now_unix_seconds()?).await?;
    match outcome {
        store::RepositoryProviderLinkOutcome::Linked(_) => Ok(()),
        _ => Err(Error::RecordNotFound {
            table: store::REPOSITORY_PROVIDER_LINK_TABLE,
            detail: REVIEW_TAB_AMBIGUOUS_LOCAL_LINK.to_string(),
        }),
    }
}
