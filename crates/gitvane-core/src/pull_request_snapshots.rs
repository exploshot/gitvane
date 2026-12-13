use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use providers::contract::auth::ApiToken;
use providers::contract::dto::ChangeRequest;
use providers::contract::identity;
use providers::contract::time::{Clock, SystemClock};
use providers::review_repository::ReviewRepositoryIdentity;
use providers::transport::SpendCaller;
use providers::transport::conditional::ConditionalFetch;
use providers::transport::pagination::PageCursor;
use providers::transport::rate_limit::process_ledger;
use shared_errors::{Error, ReviewRepositoryRejection};
use shared_types::CommitNode;
use shared_types::outbox::{OutboxConflictReason, OutboxEntry, OutboxState, ReplayReport};
use shared_types::provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment};
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotStatus, SnapshotDelta, SnapshotMark,
    SnapshotResource, SnapshotUpsert,
};
use tokio::sync::Mutex;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::open_reviews::OpenReviews;
use workspace_runtime::pull_request_offline::{OfflineSync, OfflineSyncer};
use workspace_runtime::pull_request_snapshot::{
    DeltaSource, FallbackSource, SNAPSHOT_METADATA_ID, SnapshotFuture, SnapshotMetadata,
    list_pull_request_snapshots, open_pull_request_snapshot, pin_pull_request_snapshot,
    read_pull_request_snapshot, run_pull_request_snapshot_sync, snapshot_delta,
    unpin_pull_request_snapshot,
};
use workspace_runtime::pull_request_snapshot_remote::{
    PullRequestSnapshotOperation, PullRequestSnapshotResult, SnapshotSyncFailure,
    SnapshotSyncReport,
};
use workspace_runtime::pull_request_sync_coordinator::{DeltaSourceFactory, SyncBudget};
use workspace_runtime::team_thread_mirror::{mirror_pull_request_threads, provider_threads};

use crate::cli_provider::LinkedAccount;
use crate::outbox_provider::replay_repository_outbox;
use crate::outbox_replay::resolve_outbox_anchor;
use crate::pr_fact_refresh::read_only_repository;
use crate::provider_adapter::Adapter;
use crate::provider_commands::repository_identity_from_parts;
use crate::provider_environment::ProviderEnvironment;
use crate::provider_service::ProviderService;
use crate::review_analysis::{managed_review_identity, managed_review_request};
use crate::snapshot_quota::{
    SnapshotEviction, enforce_snapshot_budget, enforce_with_budget, evict_snapshot,
    eviction_report, offline_quota_bytes, pinned_review_keys, pull_request_snapshot_usage,
    total_snapshot_usage,
};
use crate::stack_submission::SubmissionConnection;
use crate::team_thread_post_back::{open_local_thread, post_back_local_thread};

const MAX_SNAPSHOT_PAGES: usize = 100;
const SNAPSHOT_PAGE_LIMIT: &str = "provider listing exceeds the snapshot page limit";
const SNAPSHOT_PAGE_CURSOR_REPEATED: &str = "provider listing repeated a page cursor";
const SNAPSHOT_RECORD_NOT_CACHED: &str = "snapshot record is not in the local cache";
const SNAPSHOT_SERVER_TIME_MISSING: &str = "conditional response carried no server time";
const SNAPSHOT_HEAD_MOVED: &str = "pull request head moved while the snapshot was syncing";
const OUTBOX_ENTRY_NOT_IN_REPOSITORY: &str = "outbox entry does not belong to this repository";
const COMMIT_COUNT_INVALID: &str = "pull request commit count exceeds the supported range";

pub async fn snapshot_key(
    linked: &LinkedAccount,
    store: &store::SqlStore,
    number: u64,
) -> Result<PullRequestSnapshotKey, Error> {
    let repository = linked.cached_repository(store).await?;
    Ok(PullRequestSnapshotKey { provider_repository_id: repository.id.as_str().to_owned(), number })
}

pub struct SyncedSnapshot {
    pub status: PullRequestSnapshotStatus,
    pub budget_failure: Option<Error>,
    pub fallback_reason: Option<Error>,
    pub mirror_failure: Option<Error>,
}

fn not_cached(table: &'static str) -> Error {
    Error::RecordNotFound { table, detail: SNAPSHOT_RECORD_NOT_CACHED.to_owned() }
}

pub struct SnapshotServiceTarget {
    pub scheduler: GitScheduler,
    pub app_data_dir: PathBuf,
    pub store: Arc<store::SqlStore>,
    pub open_reviews: Arc<OpenReviews>,
}

pub async fn execute_snapshot_operation(
    target: SnapshotServiceTarget,
    linked: &LinkedAccount,
    token: Option<ApiToken>,
    caller: SpendCaller,
    operation: PullRequestSnapshotOperation,
) -> Result<PullRequestSnapshotResult, Error> {
    match operation {
        PullRequestSnapshotOperation::Sync { number, open_reviews } => {
            sync_snapshots(target, linked, token, caller, number, &open_reviews)
                .await
                .map(PullRequestSnapshotResult::Synced)
        }
        PullRequestSnapshotOperation::Pin { number } => {
            let key = snapshot_key(linked, &target.store, number).await?;
            pin_pull_request_snapshot(
                &target.store,
                key,
                linked.account.id.as_str().to_owned(),
                SystemClock.unix_seconds()?,
            )
            .await?;
            sync_snapshots(target, linked, token, caller, Some(number), &[])
                .await
                .map(PullRequestSnapshotResult::Synced)
        }
        PullRequestSnapshotOperation::Unpin { number } => {
            let key = snapshot_key(linked, &target.store, number).await?;
            unpin_pull_request_snapshot(&target.store, key)
                .await
                .map(PullRequestSnapshotResult::Unpinned)
        }
        PullRequestSnapshotOperation::Read { number } => {
            let key = snapshot_key(linked, &target.store, number).await?;
            read_pull_request_snapshot(&target.store, key)
                .await
                .map(PullRequestSnapshotResult::Snapshot)
        }
        PullRequestSnapshotOperation::Evict { number: Some(number), open_reviews } => {
            let key = snapshot_key(linked, &target.store, number).await?;
            let _caller = target.open_reviews.hold(open_reviews)?;
            let open = target.open_reviews.keys()?;
            evict_snapshot(&target.store, &target.app_data_dir, key, &open)
                .await
                .map(PullRequestSnapshotResult::Evicted)
        }
        PullRequestSnapshotOperation::Evict { number: None, open_reviews } => {
            enforce_for_request(&target, &open_reviews, offline_quota_bytes(&target.store)?)
                .await
                .map(|eviction| PullRequestSnapshotResult::Evicted(eviction_report(&eviction)))
        }
        PullRequestSnapshotOperation::Usage { number: Some(number) } => {
            let key = snapshot_key(linked, &target.store, number).await?;
            pull_request_snapshot_usage(&target.store, target.app_data_dir.clone(), key)
                .await?
                .map(PullRequestSnapshotResult::Usage)
                .ok_or_else(|| Error::RecordNotFound {
                    table: store::PULL_REQUEST_SNAPSHOT_TABLE,
                    detail: SNAPSHOT_RECORD_NOT_CACHED.to_owned(),
                })
        }
        PullRequestSnapshotOperation::Usage { number: None } => {
            total_snapshot_usage(&target.store, &target.app_data_dir)
                .await
                .map(PullRequestSnapshotResult::Usage)
        }
        PullRequestSnapshotOperation::OutboxRetry { pull_request_id, idempotency_key } => {
            transition_repository_outbox(
                &target.store,
                linked,
                &pull_request_id,
                &idempotency_key,
                OutboxState::Queued,
            )
            .await
            .map(PullRequestSnapshotResult::OutboxTransitioned)
        }
        PullRequestSnapshotOperation::OutboxDiscard { pull_request_id, idempotency_key } => {
            transition_repository_outbox(
                &target.store,
                linked,
                &pull_request_id,
                &idempotency_key,
                OutboxState::Conflict(OutboxConflictReason::Discarded),
            )
            .await
            .map(PullRequestSnapshotResult::OutboxTransitioned)
        }
        PullRequestSnapshotOperation::OutboxResolve {
            pull_request_id,
            idempotency_key,
            resolution,
        } => {
            find_repository_outbox_entry(&target.store, linked, &pull_request_id, &idempotency_key)
                .await?;
            resolve_outbox_anchor(&target.store, &pull_request_id, &idempotency_key, resolution)
                .await
                .map(PullRequestSnapshotResult::OutboxTransitioned)
        }
        PullRequestSnapshotOperation::ThreadOpen { number, path, line, body } => {
            open_local_thread(&target.store, linked, number, path, line, body)
                .await
                .map(PullRequestSnapshotResult::ThreadOpened)
        }
        PullRequestSnapshotOperation::ThreadPostBack { number, local_id } => {
            post_back_local_thread(target.store, linked, caller, number, &local_id)
                .await
                .map(PullRequestSnapshotResult::ThreadPostedBack)
        }
        PullRequestSnapshotOperation::List => {
            let repository = linked.cached_repository(&target.store).await?;
            list_pull_request_snapshots(&target.store, repository.id.as_str().to_owned())
                .await
                .map(PullRequestSnapshotResult::List)
        }
        PullRequestSnapshotOperation::OutboxList => list_repository_outbox(&target.store, linked)
            .await
            .map(PullRequestSnapshotResult::OutboxList),
        PullRequestSnapshotOperation::OutboxFlush => {
            flush_repository_outbox(target.store, linked, caller)
                .await
                .map(PullRequestSnapshotResult::OutboxFlushed)
        }
    }
}

async fn find_repository_outbox_entry(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    pull_request_id: &str,
    idempotency_key: &str,
) -> Result<OutboxEntry, Error> {
    list_repository_outbox(store, linked)
        .await?
        .into_iter()
        .find(|entry| {
            entry.pull_request_id == pull_request_id && entry.idempotency_key == idempotency_key
        })
        .ok_or_else(|| Error::RecordNotFound {
            table: store::OUTBOX_TABLE,
            detail: OUTBOX_ENTRY_NOT_IN_REPOSITORY.to_owned(),
        })
}

async fn transition_repository_outbox(
    store: &store::SqlStore,
    linked: &LinkedAccount,
    pull_request_id: &str,
    idempotency_key: &str,
    next: OutboxState,
) -> Result<OutboxEntry, Error> {
    let entry =
        find_repository_outbox_entry(store, linked, pull_request_id, idempotency_key).await?;
    if entry.state == OutboxState::Uncertain && next == OutboxState::Queued {
        return Err(Error::OutboxTransitionRefused {
            from: entry.state.to_string(),
            to: next.to_string(),
        });
    }
    store
        .transition_outbox(
            entry.pull_request_id,
            entry.idempotency_key,
            entry.state,
            next,
            SystemClock.unix_seconds()?,
        )
        .await
}

pub async fn enforce_for_request(
    target: &SnapshotServiceTarget,
    caller_open_reviews: &[PullRequestSnapshotKey],
    budget_bytes: u64,
) -> Result<SnapshotEviction, Error> {
    let _caller = target.open_reviews.hold(caller_open_reviews.iter().cloned())?;
    let open = target.open_reviews.keys()?;
    enforce_with_budget(&target.store, &target.app_data_dir, &open, budget_bytes).await
}

pub async fn sync_snapshots(
    target: SnapshotServiceTarget,
    linked: &LinkedAccount,
    token: Option<ApiToken>,
    caller: SpendCaller,
    number: Option<u64>,
    caller_open_reviews: &[PullRequestSnapshotKey],
) -> Result<SnapshotSyncReport, Error> {
    let _caller = target.open_reviews.hold(caller_open_reviews.iter().cloned())?;
    let explicit = number.is_some();
    let repository_id = linked.cached_repository(&target.store).await?.id.as_str().to_owned();
    let numbers = match number {
        Some(number) => vec![number],
        None => list_pull_request_snapshots(&target.store, repository_id.clone())
            .await?
            .into_iter()
            .filter(|status| status.manifest.pinned)
            .map(|status| status.manifest.key.number)
            .collect(),
    };
    let connection: Arc<dyn SubmissionConnection> = Arc::new(linked.connect(token, caller)?);
    let _syncing = target.open_reviews.hold(numbers.iter().map(|&number| {
        PullRequestSnapshotKey { provider_repository_id: repository_id.clone(), number }
    }))?;
    let mut report = SnapshotSyncReport::default();
    for number in numbers {
        let synced = sync_pull_request_impl(
            &target.scheduler,
            &target.app_data_dir,
            &target.store,
            Arc::clone(&connection),
            PullRequestSnapshotKey { provider_repository_id: repository_id.clone(), number },
            &target.open_reviews,
        )
        .await;
        match synced {
            Ok(synced) => {
                if let Some(error) = synced.budget_failure {
                    report
                        .budget_failed
                        .push(SnapshotSyncFailure { number, reason: error.to_string() });
                }
                if let Some(error) = synced.fallback_reason {
                    report.fallback.push(SnapshotSyncFailure { number, reason: error.to_string() });
                }
                if let Some(error) = synced.mirror_failure {
                    report
                        .mirror_failed
                        .push(SnapshotSyncFailure { number, reason: error.to_string() });
                }
                report.synced.push(synced.status);
            }
            Err(error) if explicit => return Err(error),
            Err(error) => {
                report.failed.push(SnapshotSyncFailure { number, reason: error.to_string() })
            }
        }
    }
    Ok(report)
}

pub async fn list_repository_outbox(
    store: &store::SqlStore,
    linked: &LinkedAccount,
) -> Result<Vec<OutboxEntry>, Error> {
    let repository = linked.cached_repository(store).await?;
    Ok(store
        .list_repository_outbox(repository.id)
        .await?
        .into_iter()
        .map(|(_, entry)| entry)
        .collect())
}

pub async fn flush_repository_outbox(
    store: Arc<store::SqlStore>,
    linked: &LinkedAccount,
    caller: SpendCaller,
) -> Result<ReplayReport, Error> {
    let repository = linked.cached_repository(&store).await?;
    let provider_repository = read_only_repository(
        &linked.profile.account,
        repository.remote_repository_id,
        repository.full_path,
    );
    let environment = ProviderEnvironment::from_store(store, caller)?;
    replay_repository_outbox(&environment, provider_repository, linked.account.id.as_str()).await
}

struct ResolvedKey {
    repository: store::ProviderRepositoryRecord,
    account: store::ProviderAccountRecord,
}

async fn resolve_key(
    store: &store::SqlStore,
    key: &PullRequestSnapshotKey,
) -> Result<ResolvedKey, Error> {
    let repository = store
        .find_provider_repository(store::RecordId::parse(&key.provider_repository_id)?)
        .await?
        .ok_or_else(|| not_cached(store::PROVIDER_REPOSITORY_TABLE))?;
    let account = store
        .find_provider_account(repository.provider_account_id.clone())
        .await?
        .ok_or_else(|| not_cached(store::PROVIDER_ACCOUNT_TABLE))?;
    Ok(ResolvedKey { repository, account })
}

fn adapter_source(
    store: &Arc<store::SqlStore>,
    app_data_dir: &Path,
    connection: Arc<dyn SubmissionConnection>,
    key: &PullRequestSnapshotKey,
    resolved: &ResolvedKey,
) -> Result<AdapterSnapshotSource, Error> {
    let ResolvedKey { repository, account } = resolved;
    let adapter = connection.adapter();
    Ok(AdapterSnapshotSource {
        store: Arc::clone(store),
        repository_identity: repository_identity_from_parts(
            adapter.scope(),
            &repository.remote_repository_id,
            &repository.full_path,
        )?,
        review_identity: managed_review_identity(adapter, account, repository)?,
        login: account.login.clone().ok_or(Error::ReviewRepository {
            reason: ReviewRepositoryRejection::CredentialUnavailable,
        })?,
        connection,
        app_data_dir: app_data_dir.to_path_buf(),
        number: key.number,
        provider_account_id: account.id.as_str().to_owned(),
        key: key.clone(),
        mirror_failure: Mutex::new(None),
        fetched_request: Mutex::new(None),
    })
}

pub async fn snapshot_source(
    store: &Arc<store::SqlStore>,
    app_data_dir: &Path,
    connection: Arc<dyn SubmissionConnection>,
    key: &PullRequestSnapshotKey,
) -> Result<AdapterSnapshotSource, Error> {
    let resolved = resolve_key(store, key).await?;
    adapter_source(store, app_data_dir, connection, key, &resolved)
}

pub struct ProviderSnapshotSources {
    pub provider: Arc<ProviderService>,
    pub store: Arc<store::SqlStore>,
    pub app_data_dir: PathBuf,
}

impl DeltaSourceFactory for ProviderSnapshotSources {
    fn source_for(&self, key: PullRequestSnapshotKey) -> SnapshotFuture<'_, Arc<dyn DeltaSource>> {
        Box::pin(async move {
            let resolved = resolve_key(&self.store, &key).await?;
            let connection =
                self.provider.connection_for_account(resolved.account.id.as_str()).await?;
            let source =
                adapter_source(&self.store, &self.app_data_dir, connection, &key, &resolved)?;
            Ok(Arc::new(source) as Arc<dyn DeltaSource>)
        })
    }
}

pub struct LedgerSyncBudget;

impl SyncBudget for LedgerSyncBudget {
    fn retry_after(&self) -> Result<Option<Duration>, Error> {
        let now = SystemClock.now()?;
        Ok(process_ledger()?.longest_retry_in_seconds(&now)?.map(Duration::from_secs))
    }
}

async fn sync_pull_request_impl(
    scheduler: &GitScheduler,
    app_data_dir: &Path,
    store: &Arc<store::SqlStore>,
    connection: Arc<dyn SubmissionConnection>,
    key: PullRequestSnapshotKey,
    open_reviews: &Arc<OpenReviews>,
) -> Result<SyncedSnapshot, Error> {
    let _syncing = open_reviews.hold([key.clone()])?;
    let resolved = resolve_key(store, &key).await?;
    let now = SystemClock.unix_seconds()?;
    open_pull_request_snapshot(store, key.clone(), resolved.account.id.as_str().to_owned(), now)
        .await?;
    let direct = Arc::new(adapter_source(store, app_data_dir, connection, &key, &resolved)?);
    let source = Arc::new(FallbackSource::new(None, Arc::clone(&direct) as Arc<dyn DeltaSource>));
    let status = run_pull_request_snapshot_sync(
        scheduler,
        app_data_dir,
        Arc::clone(store),
        Arc::clone(&source) as Arc<dyn DeltaSource>,
        key.clone(),
        now,
        None,
    )
    .await?;
    let mirror_failure = direct.take_mirror_failure().await;
    let open = open_reviews.keys()?;
    let budget_failure = enforce_snapshot_budget(store, app_data_dir, &open).await.err();
    Ok(SyncedSnapshot {
        status,
        budget_failure,
        fallback_reason: source.take_fallback_reason().await,
        mirror_failure,
    })
}

pub struct ProviderOfflineSyncer {
    pub scheduler: GitScheduler,
    pub app_data_dir: PathBuf,
    pub store: Arc<store::SqlStore>,
    pub provider: Arc<ProviderService>,
    pub open_reviews: Arc<OpenReviews>,
}

impl OfflineSyncer for ProviderOfflineSyncer {
    fn sync(
        &self,
        provider_account_id: &str,
        key: PullRequestSnapshotKey,
    ) -> SnapshotFuture<'_, OfflineSync> {
        let provider_account_id = provider_account_id.to_owned();
        Box::pin(async move {
            let connection = self.provider.connection_for_account(&provider_account_id).await?;
            let synced = sync_pull_request_impl(
                &self.scheduler,
                &self.app_data_dir,
                &self.store,
                connection,
                key,
                &self.open_reviews,
            )
            .await?;
            Ok(OfflineSync {
                status: synced.status,
                budget_failure: synced.budget_failure,
                fallback_reason: synced.fallback_reason,
                mirror_failure: synced.mirror_failure,
            })
        })
    }
}

pub struct AdapterSnapshotSource {
    store: Arc<store::SqlStore>,
    connection: Arc<dyn SubmissionConnection>,
    repository_identity: identity::RepositoryIdentity,
    review_identity: ReviewRepositoryIdentity,
    login: String,
    app_data_dir: PathBuf,
    number: u64,
    provider_account_id: String,
    key: PullRequestSnapshotKey,
    mirror_failure: Mutex<Option<Error>>,
    fetched_request: Mutex<Option<ChangeRequest>>,
}

fn observed_mark(validator: Option<String>, cursor: Option<String>) -> Result<SnapshotMark, Error> {
    Ok(SnapshotMark { validator, cursor, server_at: SystemClock.unix_seconds()? })
}

fn server_mark(
    validator: Option<String>,
    cursor: Option<String>,
    server_at: Option<i64>,
) -> Result<SnapshotMark, Error> {
    let server_at = server_at
        .ok_or_else(|| Error::Validation { reason: SNAPSHOT_SERVER_TIME_MISSING.to_owned() })?;
    Ok(SnapshotMark { validator, cursor, server_at })
}

async fn collect_listing<T, F, Fut>(mut read: F) -> Result<Vec<T>, Error>
where
    F: FnMut(PageCursor) -> Fut,
    Fut: Future<Output = Result<(Vec<T>, Option<String>), Error>>,
{
    let first = read(PageCursor::First).await?;
    collect_pages(first, read).await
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
    pub async fn take_mirror_failure(&self) -> Option<Error> {
        self.mirror_failure.lock().await.take()
    }

    async fn mirror_threads(&self, comments: &[ProviderReviewComment]) -> Result<(), Error> {
        let threads = provider_threads(&self.provider_account_id, comments)?;
        mirror_pull_request_threads(&self.store, &self.key, &threads).await
    }

    fn adapter(&self) -> &Adapter {
        self.connection.adapter()
    }

    async fn current_request(&self, head_oid: &str) -> Result<ChangeRequest, Error> {
        if let Some(request) = &*self.fetched_request.lock().await
            && request.head_oid == head_oid
        {
            return Ok(request.clone());
        }
        match self
            .adapter()
            .request_if_changed(&self.repository_identity, self.number, None)
            .await?
        {
            ConditionalFetch::Fresh { value, .. } if value.head_oid == head_oid => {
                *self.fetched_request.lock().await = Some(value.clone());
                Ok(value)
            }
            ConditionalFetch::Fresh { .. } | ConditionalFetch::NotModified { .. } => {
                Err(Error::Validation { reason: SNAPSHOT_HEAD_MOVED.to_owned() })
            }
        }
    }

    async fn commit_oids(&self) -> Result<Vec<String>, Error> {
        collect_listing(|cursor| async move {
            let page = self
                .adapter()
                .change_request_commit_oids(&self.repository_identity, self.number, cursor)
                .await?;
            Ok((page.items, page.next.map(String::from)))
        })
        .await
    }

    async fn pin_objects(
        &self,
        from: Option<String>,
        head_oid: &str,
        base_oid: &str,
    ) -> Result<git_engine::ManagedReviewCommitDelta, Error> {
        let range_commits = match self.current_request(head_oid).await?.commit_count {
            Some(count) => usize::try_from(count)
                .map_err(|_| Error::Validation { reason: COMMIT_COUNT_INVALID.to_owned() })?,
            None => self.commit_oids().await?.len(),
        };
        let mut request =
            managed_review_request(&self.review_identity, base_oid, head_oid, self.number)?;
        request.range_commits = range_commits;
        let credentials = self
            .adapter()
            .review_repository_credentials(&self.review_identity, &self.login)
            .await?;
        let app_data_dir = self.app_data_dir.clone();
        let protected = pinned_review_keys(&self.store).await?;
        let settings_store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || {
            let quota_bytes = offline_quota_bytes(&settings_store)?;
            let root = git_engine::ManagedReviewRoot::open(&app_data_dir)?;
            let control = git_engine::ManagedReviewControl::new()
                .with_protected(protected)
                .with_sandbox_quota(quota_bytes.max(git_engine::managed_review::MAX_SANDBOX_BYTES));
            let lease = git_engine::ensure_managed_review_repository(
                &root,
                &request,
                &credentials,
                &control,
            )?;
            drop(lease);
            git_engine::managed_review_commit_nodes_since(
                &root,
                &request,
                &control,
                from.as_deref(),
            )
        })
        .await
        .map_err(|_| Error::ReviewRepository {
            reason: ReviewRepositoryRejection::PreparationPanicked,
        })?
    }
}

impl DeltaSource for AdapterSnapshotSource {
    fn health(&self) -> SnapshotFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn metadata(
        &self,
        head_oid: String,
        mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<SnapshotMetadata>> {
        Box::pin(async move {
            let validator = mark.and_then(|mark| mark.validator);
            let fetched = self
                .adapter()
                .request_if_changed(&self.repository_identity, self.number, validator.as_deref())
                .await?;
            let (upserts, validator, server_at) = match fetched {
                ConditionalFetch::NotModified { server_at } => (Vec::new(), validator, server_at),
                ConditionalFetch::Fresh { value, validator, server_at } => {
                    *self.fetched_request.lock().await = Some(value.clone());
                    (
                        vec![SnapshotUpsert {
                            id: SNAPSHOT_METADATA_ID.to_owned(),
                            provider_version: validator.clone(),
                            body: SnapshotMetadata {
                                head_oid: value.head_oid,
                                base_oid: value.base_oid,
                            },
                        }],
                        validator,
                        server_at,
                    )
                }
            };
            Ok(SnapshotDelta {
                resource: SnapshotResource::Metadata,
                synced_head: head_oid,
                mark: server_mark(validator, None, server_at)?,
                upserts,
                deletes: Vec::new(),
                replace: false,
            })
        })
    }

    fn files_page(
        &self,
        head_oid: String,
        _base_oid: Option<String>,
        _mark: Option<SnapshotMark>,
        page: Option<String>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderChangedFile>> {
        Box::pin(async move {
            let replace = page.is_none();
            let cursor = match page {
                Some(next) => PageCursor::from_next(&next)?,
                None => PageCursor::First,
            };
            let listed =
                self.adapter().files(&self.repository_identity, self.number, cursor).await?;
            if listed.next_cursor.is_none() {
                self.current_request(&head_oid).await?;
            }
            let mark = observed_mark(None, listed.next_cursor)?;
            Ok(snapshot_delta(&head_oid, listed.items, mark, replace))
        })
    }

    fn threads_since(
        &self,
        mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderReviewComment>> {
        Box::pin(async move {
            let (validator, since) = match mark {
                Some(mark) => (mark.validator, Some(mark.server_at)),
                None => (None, None),
            };
            let fetched = self
                .adapter()
                .comments_if_changed(
                    &self.repository_identity,
                    self.number,
                    PageCursor::First,
                    since,
                    validator.as_deref(),
                )
                .await?;
            match fetched {
                ConditionalFetch::NotModified { server_at } => Ok(SnapshotDelta {
                    resource: SnapshotResource::Threads,
                    synced_head: String::new(),
                    mark: server_mark(validator, None, server_at)?,
                    upserts: Vec::new(),
                    deletes: Vec::new(),
                    replace: false,
                }),
                ConditionalFetch::Fresh { value: page, validator, server_at } => {
                    let comments =
                        collect_pages((page.items, page.next_cursor), |cursor| async move {
                            let page = self
                                .adapter()
                                .comments(&self.repository_identity, self.number, cursor)
                                .await?;
                            Ok((page.items, page.next_cursor))
                        })
                        .await?;
                    let validator = match self.mirror_threads(&comments).await {
                        Ok(()) => validator,
                        Err(error) => {
                            *self.mirror_failure.lock().await = Some(error);
                            None
                        }
                    };
                    Ok(snapshot_delta("", comments, server_mark(validator, None, server_at)?, true))
                }
            }
        })
    }

    fn thread_ids(&self) -> SnapshotFuture<'_, Vec<String>> {
        Box::pin(async move {
            let comments = collect_listing(|cursor| async move {
                let page =
                    self.adapter().comments(&self.repository_identity, self.number, cursor).await?;
                Ok((page.items, page.next_cursor))
            })
            .await?;
            Ok(comments.into_iter().map(|comment| comment.id).collect())
        })
    }

    fn checks(
        &self,
        head_oid: String,
        mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderCheck>> {
        Box::pin(async move {
            let request = self.current_request(&head_oid).await?;
            let validator = mark.and_then(|mark| mark.validator);
            let fetched = self
                .adapter()
                .checks_if_changed(&self.repository_identity, &request, validator.as_deref())
                .await?;
            match fetched {
                ConditionalFetch::NotModified { server_at } => Ok(SnapshotDelta {
                    resource: SnapshotResource::CiChecks,
                    synced_head: head_oid,
                    mark: server_mark(validator, None, server_at)?,
                    upserts: Vec::new(),
                    deletes: Vec::new(),
                    replace: false,
                }),
                ConditionalFetch::Fresh { value, validator, server_at } => {
                    let request = &request;
                    let mut checks = collect_pages(
                        (value.runs.items, value.runs.next_cursor),
                        |cursor| async move {
                            let page = self
                                .adapter()
                                .checks(&self.repository_identity, request, cursor, false)
                                .await?;
                            Ok((page.items, page.next_cursor))
                        },
                    )
                    .await?;
                    checks.extend(
                        collect_pages(
                            (value.statuses.items, value.statuses.next_cursor),
                            |cursor| async move {
                                let page = self
                                    .adapter()
                                    .checks(&self.repository_identity, request, cursor, true)
                                    .await?;
                                Ok((page.items, page.next_cursor))
                            },
                        )
                        .await?,
                    );
                    let mark = server_mark(validator, None, server_at)?;
                    Ok(snapshot_delta(&head_oid, checks, mark, true))
                }
            }
        })
    }

    fn commits_since(
        &self,
        from: Option<String>,
        head_oid: String,
        base_oid: String,
    ) -> SnapshotFuture<'_, SnapshotDelta<CommitNode>> {
        Box::pin(async move {
            let commits = self.pin_objects(from, &head_oid, &base_oid).await?;
            Ok(snapshot_delta(
                &head_oid,
                commits.nodes,
                observed_mark(None, None)?,
                commits.replace,
            ))
        })
    }
}
