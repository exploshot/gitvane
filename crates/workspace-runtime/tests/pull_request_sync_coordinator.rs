use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use shared_errors::Error;
use shared_types::CommitNode;
use shared_types::provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment};
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, SnapshotDelta, SnapshotMark};
use store::{
    CommitOid, CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord,
    PullRequestRecord, PullRequestState, RecordId, SqlStore, StoredDeployment, StoredProviderKind,
    open_app_sql_store,
};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::pull_request_snapshot::{
    DeltaSource, SnapshotFuture, SnapshotMetadata, open_pull_request_snapshot,
};
use workspace_runtime::pull_request_sync_coordinator::{
    ProviderState, PullRequestListObservation, PullRequestSyncCoordinator, SnapshotBudgetEnforcer,
    SyncBudget, SyncEvent,
};

const CACHED_NUMBER: u64 = 7;
const UNCACHED_NUMBER: u64 = 8;
const OPENED_AT: i64 = 1_700_000_000;
const UPDATED_AT: i64 = 1_700_000_500;
const CACHED_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MOVED_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CONCURRENCY: usize = 2;
const DEFERRAL: Duration = Duration::from_secs(3600);

struct SaturatedBudget;

impl SyncBudget for SaturatedBudget {
    fn retry_after(&self) -> Result<Option<Duration>, Error> {
        Ok(Some(DEFERRAL))
    }
}

struct NoopEnforcer;

impl SnapshotBudgetEnforcer for NoopEnforcer {
    fn enforce(&self, _open: HashSet<PullRequestSnapshotKey>) -> SnapshotFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

struct UnusedSource;

fn unused<T>() -> SnapshotFuture<'static, T> {
    Box::pin(async { Err(Error::Validation { reason: "unused".to_owned() }) })
}

impl DeltaSource for UnusedSource {
    fn health(&self) -> SnapshotFuture<'_, ()> {
        unused()
    }

    fn metadata(
        &self,
        _head_oid: String,
        _mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<SnapshotMetadata>> {
        unused()
    }

    fn files_page(
        &self,
        _head_oid: String,
        _base_oid: Option<String>,
        _mark: Option<SnapshotMark>,
        _page: Option<String>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderChangedFile>> {
        unused()
    }

    fn threads_since(
        &self,
        _mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderReviewComment>> {
        unused()
    }

    fn thread_ids(&self) -> SnapshotFuture<'_, Vec<String>> {
        unused()
    }

    fn checks(
        &self,
        _head_oid: String,
        _mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderCheck>> {
        unused()
    }

    fn commits_since(
        &self,
        _from: Option<String>,
        _head_oid: String,
        _base_oid: String,
    ) -> SnapshotFuture<'_, SnapshotDelta<CommitNode>> {
        unused()
    }
}

async fn seed_repository(store: &SqlStore) -> RecordId {
    let account = RecordId::generate().expect("account id");
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: ProviderHost::parse("github.com").expect("host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "4711".to_owned(),
            credential_reference: CredentialReference::parse("keychain:github.com/ngg")
                .expect("credential"),
            login: Some("octocat".to_owned()),
        })
        .await
        .expect("account");
    let repository = RecordId::generate().expect("repository id");
    store
        .upsert_provider_repository(ProviderRepositoryRecord {
            id: repository.clone(),
            provider_account_id: account,
            remote_repository_id: "99001".to_owned(),
            display_name: "exploshot/ngg".to_owned(),
            full_path: "exploshot/ngg".to_owned(),
        })
        .await
        .expect("repository");
    repository
}

async fn cache_pull_request(store: &SqlStore, repository: &RecordId, number: u64) {
    store
        .upsert_pull_request(PullRequestRecord {
            id: RecordId::generate().expect("pull request id"),
            provider_repository_id: repository.clone(),
            remote_pull_request_id: format!("pr-{number}"),
            number: i32::try_from(number).expect("number"),
            title: "snapshot".to_owned(),
            state: PullRequestState::Open,
            head_oid: CommitOid::parse(CACHED_HEAD).expect("head"),
            fetched_at: OPENED_AT,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: Default::default(),
            display: Default::default(),
        })
        .await
        .expect("pull request");
}

fn key(repository: &RecordId, number: u64) -> PullRequestSnapshotKey {
    PullRequestSnapshotKey { provider_repository_id: repository.as_str().to_owned(), number }
}

fn observation(number: u64) -> PullRequestListObservation {
    PullRequestListObservation { number, updated_at: UPDATED_AT, head_oid: MOVED_HEAD.to_owned() }
}

#[tokio::test]
async fn list_update_queues_delta_only_for_cached_pr() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let repository = seed_repository(&store).await;
    cache_pull_request(&store, &repository, CACHED_NUMBER).await;
    cache_pull_request(&store, &repository, UNCACHED_NUMBER).await;
    open_pull_request_snapshot(
        &store,
        key(&repository, CACHED_NUMBER),
        "account".to_owned(),
        OPENED_AT,
    )
    .await
    .expect("open");
    let coordinator = PullRequestSyncCoordinator::new(
        Arc::clone(&store),
        Arc::new(UnusedSource),
        Arc::new(SaturatedBudget),
        Arc::new(NoopEnforcer),
        Arc::new(GitScheduler::new(Default::default()).expect("scheduler")),
        directory.path().to_owned(),
        CONCURRENCY,
    );
    let mut events = coordinator.subscribe();

    let queued = coordinator
        .on_list_page(
            repository.as_str(),
            &[observation(CACHED_NUMBER), observation(UNCACHED_NUMBER)],
        )
        .await
        .expect("list page");
    let repeated = coordinator
        .on_list_page(repository.as_str(), &[observation(CACHED_NUMBER)])
        .await
        .expect("repeated list page");

    assert_eq!(queued, 1);
    assert_eq!(repeated, 0);
    assert_eq!(
        events.recv().await.expect("queued event"),
        SyncEvent::DeltaQueued(key(&repository, CACHED_NUMBER))
    );
    assert_eq!(
        events.recv().await.expect("provider event"),
        SyncEvent::ProviderState(ProviderState::RateLimited)
    );
    assert!(events.try_recv().is_err());
}
