use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use providers::contract::dto::ChangeRequest;
use providers::contract::identity;
use providers::contract::time::{Clock, SystemClock};
use providers::review_repository::ReviewRepositoryIdentity;
use providers::transport::conditional::ConditionalFetch;
use providers::transport::pagination::PageCursor;
use shared_errors::{Error, ReviewRepositoryRejection};
use shared_types::CommitNode;
use shared_types::provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment};
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotStatus};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::pull_request_snapshot::{
    SnapshotFetch, SnapshotFuture, SnapshotMetadata, SnapshotSource, list_pull_request_snapshots,
    pin_pull_request_snapshot, read_pull_request_snapshot, run_pull_request_snapshot_sync,
    unpin_pull_request_snapshot,
};

use crate::cli_provider::{HeadlessConnection, LinkedAccount};
use crate::provider_adapter::Adapter;
use crate::review_analysis::{managed_review_identity, managed_review_request};
use crate::stack_submission::SubmissionConnection;

const MAX_SNAPSHOT_PAGES: usize = 100;
const SNAPSHOT_PAGE_LIMIT: &str = "provider listing exceeds the snapshot page limit";
const SNAPSHOT_PAGE_CURSOR_REPEATED: &str = "provider listing repeated a page cursor";
const SNAPSHOT_HEAD_MOVED: &str = "pull request head moved while the snapshot was syncing";

async fn snapshot_key(
    linked: &LinkedAccount,
    store: &store::SqlStore,
    number: u64,
) -> Result<PullRequestSnapshotKey, Error> {
    let repository = linked.cached_repository(store).await?;
    Ok(PullRequestSnapshotKey { provider_repository_id: repository.id.as_str().to_owned(), number })
}

pub async fn pin_pull_request_impl(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: u64,
) -> Result<PullRequestSnapshotStatus, Error> {
    let key = snapshot_key(linked, store, number).await?;
    pin_pull_request_snapshot(
        store,
        key,
        linked.account.id.as_str().to_owned(),
        SystemClock.unix_seconds()?,
    )
    .await
}

pub async fn unpin_pull_request_impl(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: u64,
) -> Result<bool, Error> {
    unpin_pull_request_snapshot(store, snapshot_key(linked, store, number).await?).await
}

pub async fn read_snapshot_manifest_impl(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    number: u64,
) -> Result<Option<PullRequestSnapshotStatus>, Error> {
    read_pull_request_snapshot(store, snapshot_key(linked, store, number).await?).await
}

pub async fn list_snapshot_manifests_impl(
    store: &store::SqlStore,
    linked: &LinkedAccount,
) -> Result<Vec<PullRequestSnapshotStatus>, Error> {
    let repository = linked.cached_repository(store).await?;
    list_pull_request_snapshots(store, repository.id.as_str().to_owned()).await
}

pub struct SnapshotSyncTarget {
    pub scheduler: GitScheduler,
    pub app_data_dir: PathBuf,
    pub store: Arc<store::SqlStore>,
    pub connection: Arc<HeadlessConnection>,
}

pub async fn sync_pull_request_impl(
    target: SnapshotSyncTarget,
    linked: &LinkedAccount,
    number: u64,
) -> Result<PullRequestSnapshotStatus, Error> {
    let key = snapshot_key(linked, &target.store, number).await?;
    let repository = linked.cached_repository(&target.store).await?;
    let adapter = target.connection.adapter();
    let source = AdapterSnapshotSource {
        repository_identity: linked.repository_identity(&target.store, &target.connection).await?,
        review_identity: managed_review_identity(adapter, &linked.account, &repository)?,
        login: linked.account.login.clone().ok_or(Error::ReviewRepository {
            reason: ReviewRepositoryRejection::CredentialUnavailable,
        })?,
        connection: Arc::clone(&target.connection),
        app_data_dir: target.app_data_dir.clone(),
        number,
    };
    run_pull_request_snapshot_sync(
        &target.scheduler,
        &target.app_data_dir,
        target.store,
        Arc::new(source),
        key,
        SystemClock.unix_seconds()?,
    )
    .await
}

struct AdapterSnapshotSource {
    connection: Arc<HeadlessConnection>,
    repository_identity: identity::RepositoryIdentity,
    review_identity: ReviewRepositoryIdentity,
    login: String,
    app_data_dir: PathBuf,
    number: u64,
}

fn into_snapshot_fetch<T, U>(
    fetched: ConditionalFetch<T>,
    convert: impl FnOnce(T) -> U,
) -> SnapshotFetch<U> {
    match fetched {
        ConditionalFetch::NotModified => SnapshotFetch::NotModified,
        ConditionalFetch::Fresh { value, validator } => {
            SnapshotFetch::Fresh { value: convert(value), validator }
        }
    }
}

async fn collect_pages<T, F, Fut>(
    first: (Vec<T>, Option<String>),
    mut read: F,
) -> Result<Vec<T>, Error>
where
    F: FnMut(PageCursor) -> Fut,
    Fut: Future<Output = Result<(Vec<T>, Option<String>), Error>>,
{
    let (mut items, mut next) = first;
    let mut visited = std::collections::HashSet::new();
    for _ in 0..MAX_SNAPSHOT_PAGES {
        let Some(cursor) = next else {
            return Ok(items);
        };
        if !visited.insert(cursor.clone()) {
            return Err(Error::Validation { reason: SNAPSHOT_PAGE_CURSOR_REPEATED.to_owned() });
        }
        let (page, following) = read(PageCursor::from_next(&cursor)?).await?;
        items.extend(page);
        next = following;
    }
    Err(Error::Validation { reason: SNAPSHOT_PAGE_LIMIT.to_owned() })
}

impl AdapterSnapshotSource {
    fn adapter(&self) -> &Adapter {
        self.connection.adapter()
    }

    async fn current_request(&self, head_oid: &str) -> Result<ChangeRequest, Error> {
        match self
            .adapter()
            .request_if_changed(&self.repository_identity, self.number, None)
            .await?
        {
            ConditionalFetch::Fresh { value, .. } if value.head_oid == head_oid => Ok(value),
            ConditionalFetch::Fresh { .. } | ConditionalFetch::NotModified => {
                Err(Error::Validation { reason: SNAPSHOT_HEAD_MOVED.to_owned() })
            }
        }
    }

    async fn check_listing(
        &self,
        request: &ChangeRequest,
        statuses: bool,
    ) -> Result<Vec<ProviderCheck>, Error> {
        let first = self
            .adapter()
            .checks(&self.repository_identity, request, PageCursor::First, statuses)
            .await?;
        collect_pages((first.items, first.next_cursor), |cursor| async move {
            let page =
                self.adapter().checks(&self.repository_identity, request, cursor, statuses).await?;
            Ok((page.items, page.next_cursor))
        })
        .await
    }

    async fn commit_oids(&self) -> Result<Vec<String>, Error> {
        let mut oids = Vec::new();
        let mut cursor = PageCursor::First;
        for _ in 0..MAX_SNAPSHOT_PAGES {
            let page = self
                .adapter()
                .change_request_commit_oids(&self.repository_identity, self.number, cursor)
                .await?;
            let next = page.cursor();
            oids.extend(page.items);
            match next {
                Some(following) => cursor = following,
                None => return Ok(oids),
            }
        }
        Err(Error::Validation { reason: SNAPSHOT_PAGE_LIMIT.to_owned() })
    }

    async fn pin_objects(&self, head_oid: &str, base_oid: &str) -> Result<Vec<CommitNode>, Error> {
        let request =
            managed_review_request(&self.review_identity, base_oid, head_oid, self.number)?;
        let oids = self.commit_oids().await?;
        let credentials = self
            .adapter()
            .review_repository_credentials(&self.review_identity, &self.login)
            .await?;
        let app_data_dir = self.app_data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let root = git_engine::ManagedReviewRoot::open(&app_data_dir)?;
            let control = git_engine::ManagedReviewControl::new();
            let lease = git_engine::ensure_managed_review_repository(
                &root,
                &request,
                &credentials,
                &control,
            )?;
            drop(lease);
            git_engine::managed_review_commit_nodes(&root, &request, &control, &oids)
        })
        .await
        .map_err(|_| Error::ReviewRepository {
            reason: ReviewRepositoryRejection::PreparationPanicked,
        })?
    }
}

impl SnapshotSource for AdapterSnapshotSource {
    fn metadata(
        &self,
        validator: Option<&str>,
    ) -> SnapshotFuture<'_, SnapshotFetch<SnapshotMetadata>> {
        let validator = validator.map(str::to_owned);
        Box::pin(async move {
            let fetched = self
                .adapter()
                .request_if_changed(&self.repository_identity, self.number, validator.as_deref())
                .await?;
            Ok(into_snapshot_fetch(fetched, |request| SnapshotMetadata {
                head_oid: request.head_oid,
                base_oid: request.base_oid,
            }))
        })
    }

    fn files(
        &self,
        validator: Option<&str>,
    ) -> SnapshotFuture<'_, SnapshotFetch<Vec<ProviderChangedFile>>> {
        let validator = validator.map(str::to_owned);
        Box::pin(async move {
            let fetched = self
                .adapter()
                .files_if_changed(
                    &self.repository_identity,
                    self.number,
                    PageCursor::First,
                    validator.as_deref(),
                )
                .await?;
            match fetched {
                ConditionalFetch::NotModified => Ok(SnapshotFetch::NotModified),
                ConditionalFetch::Fresh { value, validator } => {
                    let items =
                        collect_pages((value.items, value.next_cursor), |cursor| async move {
                            let page = self
                                .adapter()
                                .files(&self.repository_identity, self.number, cursor)
                                .await?;
                            Ok((page.items, page.next_cursor))
                        })
                        .await?;
                    Ok(SnapshotFetch::Fresh { value: items, validator })
                }
            }
        })
    }

    fn threads(
        &self,
        validator: Option<&str>,
    ) -> SnapshotFuture<'_, SnapshotFetch<Vec<ProviderReviewComment>>> {
        let validator = validator.map(str::to_owned);
        Box::pin(async move {
            let fetched = self
                .adapter()
                .comments_if_changed(
                    &self.repository_identity,
                    self.number,
                    PageCursor::First,
                    None,
                    validator.as_deref(),
                )
                .await?;
            match fetched {
                ConditionalFetch::NotModified => Ok(SnapshotFetch::NotModified),
                ConditionalFetch::Fresh { value, validator } => {
                    let items =
                        collect_pages((value.items, value.next_cursor), |cursor| async move {
                            let page = self
                                .adapter()
                                .comments(&self.repository_identity, self.number, cursor)
                                .await?;
                            Ok((page.items, page.next_cursor))
                        })
                        .await?;
                    Ok(SnapshotFetch::Fresh { value: items, validator })
                }
            }
        })
    }

    fn checks(&self, head_oid: &str) -> SnapshotFuture<'_, Vec<ProviderCheck>> {
        let head_oid = head_oid.to_owned();
        Box::pin(async move {
            let request = self.current_request(&head_oid).await?;
            let mut checks = self.check_listing(&request, false).await?;
            checks.extend(self.check_listing(&request, true).await?);
            Ok(checks)
        })
    }

    fn commits(&self, head_oid: &str, base_oid: &str) -> SnapshotFuture<'_, Vec<CommitNode>> {
        let head_oid = head_oid.to_owned();
        let base_oid = base_oid.to_owned();
        Box::pin(async move { self.pin_objects(&head_oid, &base_oid).await })
    }
}
