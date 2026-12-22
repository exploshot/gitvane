use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use shared_errors::Error;
use shared_types::CommitNode;
use shared_types::provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment};
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, SnapshotDelta, SnapshotMark, SnapshotResource, SnapshotUpsert,
};
use store::{
    CommitOid, CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord,
    PullRequestRecord, PullRequestState, RecordId, SqlStore, StoredDeployment, StoredProviderKind,
    open_app_sql_store,
};
use workspace_runtime::pull_request_snapshot::{
    DeltaSource, SNAPSHOT_METADATA_ID, SnapshotFuture, SnapshotMetadata,
    open_pull_request_snapshot, snapshot_delta,
};
use workspace_runtime::pull_request_sync_coordinator::{
    DeltaSourceFactory, ProviderState, PullRequestListObservation, PullRequestSyncCoordinator,
    SnapshotBudgetEnforcer, SyncBudget, SyncEvent,
};

const CACHED_NUMBER: u64 = 7;
const UNCACHED_NUMBER: u64 = 8;
const OPENED_AT: i64 = 1_700_000_000;
const UPDATED_AT: i64 = 1_700_000_500;
const CACHED_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MOVED_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CONCURRENCY: usize = 2;
const DEFERRAL: Duration = Duration::from_secs(3600);
const EVENT_TIMEOUT: Duration = Duration::from_secs(30);
const FACTORY_FAILURE: &str = "factory refused the key";
const FAILING_NUMBER: u64 = 7;
const FOLLOWING_NUMBER: u64 = 9;
const BASE_HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";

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

struct RecordingEnforcer {
    open_sets: Mutex<Vec<HashSet<PullRequestSnapshotKey>>>,
}

impl SnapshotBudgetEnforcer for RecordingEnforcer {
    fn enforce(&self, open: HashSet<PullRequestSnapshotKey>) -> SnapshotFuture<'_, ()> {
        Box::pin(async move {
            self.open_sets.lock().expect("open sets").push(open);
            Ok(())
        })
    }
}

struct CompleteSource;

struct CompleteSources;

impl DeltaSourceFactory for CompleteSources {
    fn source_for(&self, _key: PullRequestSnapshotKey) -> SnapshotFuture<'_, Arc<dyn DeltaSource>> {
        Box::pin(async { Ok(Arc::new(CompleteSource) as Arc<dyn DeltaSource>) })
    }
}

fn server_mark() -> SnapshotMark {
    SnapshotMark { validator: None, cursor: None, server_at: UPDATED_AT }
}

impl DeltaSource for CompleteSource {
    fn health(&self) -> SnapshotFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn metadata(
        &self,
        _head_oid: String,
        _mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<SnapshotMetadata>> {
        Box::pin(async {
            Ok(SnapshotDelta {
                resource: SnapshotResource::Metadata,
                synced_head: MOVED_HEAD.to_owned(),
                mark: server_mark(),
                upserts: vec![SnapshotUpsert {
                    id: SNAPSHOT_METADATA_ID.to_owned(),
                    provider_version: None,
                    body: SnapshotMetadata {
                        head_oid: MOVED_HEAD.to_owned(),
                        base_oid: Some(BASE_HEAD.to_owned()),
                    },
                }],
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
        _page: Option<String>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderChangedFile>> {
        Box::pin(async move { Ok(snapshot_delta(&head_oid, Vec::new(), server_mark(), true)) })
    }

    fn threads_since(
        &self,
        _mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderReviewComment>> {
        Box::pin(async { Ok(snapshot_delta("", Vec::new(), server_mark(), true)) })
    }

    fn checks(
        &self,
        head_oid: String,
        _mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderCheck>> {
        Box::pin(async move { Ok(snapshot_delta(&head_oid, Vec::new(), server_mark(), true)) })
    }

    fn commits_since(
        &self,
        _from: Option<String>,
        head_oid: String,
        _base_oid: String,
    ) -> SnapshotFuture<'_, SnapshotDelta<CommitNode>> {
        Box::pin(async move { Ok(snapshot_delta(&head_oid, Vec::new(), server_mark(), true)) })
    }
}

struct OpenBudget;

impl SyncBudget for OpenBudget {
    fn retry_after(&self) -> Result<Option<Duration>, Error> {
        Ok(None)
    }
}

struct FailingFirstSources {
    requested: Mutex<Vec<u64>>,
}

impl DeltaSourceFactory for FailingFirstSources {
    fn source_for(&self, key: PullRequestSnapshotKey) -> SnapshotFuture<'_, Arc<dyn DeltaSource>> {
        Box::pin(async move {
            self.requested.lock().expect("requested").push(key.number);
            if key.number == FAILING_NUMBER {
                return Err(Error::Validation { reason: FACTORY_FAILURE.to_owned() });
            }
            Ok(Arc::new(UnusedSource) as Arc<dyn DeltaSource>)
        })
    }
}

async fn next_terminal(events: &mut tokio::sync::broadcast::Receiver<SyncEvent>) -> SyncEvent {
    tokio::time::timeout(EVENT_TIMEOUT, async {
        loop {
            let event = events.recv().await.expect("event");
            if matches!(event, SyncEvent::Failed { .. } | SyncEvent::Synced(_)) {
                return event;
            }
        }
    })
    .await
    .expect("terminal event")
}

struct UnusedSource;

struct UnusedSources;

impl DeltaSourceFactory for UnusedSources {
    fn source_for(&self, _key: PullRequestSnapshotKey) -> SnapshotFuture<'_, Arc<dyn DeltaSource>> {
        Box::pin(async { Ok(Arc::new(UnusedSource) as Arc<dyn DeltaSource>) })
    }
}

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
    PullRequestListObservation {
        number,
        updated_at: Some(UPDATED_AT),
        head_oid: MOVED_HEAD.to_owned(),
    }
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
        Arc::new(UnusedSources),
        Arc::new(SaturatedBudget),
        Arc::new(NoopEnforcer),
        tokio::runtime::Handle::current(),
        NonZeroUsize::new(CONCURRENCY).expect("concurrency"),
    );
    let mut events = coordinator.subscribe();

    let queued = coordinator
        .on_list_page(
            repository.as_str(),
            &[observation(CACHED_NUMBER), observation(UNCACHED_NUMBER)],
        )
        .await;
    let repeated =
        coordinator.on_list_page(repository.as_str(), &[observation(CACHED_NUMBER)]).await;

    assert_eq!(queued, 1);
    assert_eq!(repeated, 0);
    assert!(matches!(
        events.recv().await.expect("queued event"),
        SyncEvent::DeltaQueued(queued) if queued == key(&repository, CACHED_NUMBER)
    ));
    assert!(matches!(
        events.recv().await.expect("provider event"),
        SyncEvent::ProviderState(ProviderState::RateLimited)
    ));
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn factory_error_emits_failed_and_the_next_queued_key_still_runs() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let repository = seed_repository(&store).await;
    for number in [FAILING_NUMBER, FOLLOWING_NUMBER] {
        cache_pull_request(&store, &repository, number).await;
        open_pull_request_snapshot(
            &store,
            key(&repository, number),
            "account".to_owned(),
            OPENED_AT,
        )
        .await
        .expect("open");
    }
    let sources = Arc::new(FailingFirstSources { requested: Mutex::new(Vec::new()) });
    let coordinator = PullRequestSyncCoordinator::new(
        Arc::clone(&store),
        Arc::clone(&sources) as Arc<dyn DeltaSourceFactory>,
        Arc::new(OpenBudget),
        Arc::new(NoopEnforcer),
        tokio::runtime::Handle::current(),
        NonZeroUsize::new(1).expect("concurrency"),
    );
    let mut events = coordinator.subscribe();

    let queued = coordinator
        .on_list_page(
            repository.as_str(),
            &[observation(FAILING_NUMBER), observation(FOLLOWING_NUMBER)],
        )
        .await;

    assert_eq!(queued, 2);
    match next_terminal(&mut events).await {
        SyncEvent::Failed { key: failed, error } => {
            assert_eq!(failed, key(&repository, FAILING_NUMBER));
            assert!(error.to_string().contains(FACTORY_FAILURE));
        }
        other => panic!("expected the factory failure first, got {other:?}"),
    }
    let following = next_terminal(&mut events).await;
    let followed_key = match following {
        SyncEvent::Failed { key, .. } | SyncEvent::Synced(key) => key,
        other => panic!("unexpected terminal event {other:?}"),
    };
    assert_eq!(followed_key, key(&repository, FOLLOWING_NUMBER));
    assert_eq!(
        *sources.requested.lock().expect("requested"),
        vec![FAILING_NUMBER, FOLLOWING_NUMBER]
    );
}

#[tokio::test]
async fn enforcement_after_a_sync_protects_queued_keys() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let repository = seed_repository(&store).await;
    for number in [CACHED_NUMBER, FOLLOWING_NUMBER] {
        cache_pull_request(&store, &repository, number).await;
        open_pull_request_snapshot(
            &store,
            key(&repository, number),
            "account".to_owned(),
            OPENED_AT,
        )
        .await
        .expect("open");
    }
    let enforcer = Arc::new(RecordingEnforcer { open_sets: Mutex::new(Vec::new()) });
    let coordinator = PullRequestSyncCoordinator::new(
        Arc::clone(&store),
        Arc::new(CompleteSources),
        Arc::new(OpenBudget),
        Arc::clone(&enforcer) as Arc<dyn SnapshotBudgetEnforcer>,
        tokio::runtime::Handle::current(),
        NonZeroUsize::new(1).expect("concurrency"),
    );
    let mut events = coordinator.subscribe();

    coordinator
        .on_list_page(
            repository.as_str(),
            &[observation(CACHED_NUMBER), observation(FOLLOWING_NUMBER)],
        )
        .await;
    next_terminal(&mut events).await;
    next_terminal(&mut events).await;

    let open_sets = enforcer.open_sets.lock().expect("open sets");
    assert!(!open_sets.is_empty());
    assert!(open_sets[0].contains(&key(&repository, CACHED_NUMBER)));
    assert!(open_sets[0].contains(&key(&repository, FOLLOWING_NUMBER)));
}

#[tokio::test]
async fn cancelling_the_visible_key_clears_its_eviction_protection() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let repository = seed_repository(&store).await;
    for number in [CACHED_NUMBER, FOLLOWING_NUMBER] {
        cache_pull_request(&store, &repository, number).await;
        open_pull_request_snapshot(
            &store,
            key(&repository, number),
            "account".to_owned(),
            OPENED_AT,
        )
        .await
        .expect("open");
    }
    let enforcer = Arc::new(RecordingEnforcer { open_sets: Mutex::new(Vec::new()) });
    let coordinator = PullRequestSyncCoordinator::new(
        Arc::clone(&store),
        Arc::new(CompleteSources),
        Arc::new(OpenBudget),
        Arc::clone(&enforcer) as Arc<dyn SnapshotBudgetEnforcer>,
        tokio::runtime::Handle::current(),
        NonZeroUsize::new(1).expect("concurrency"),
    );
    let mut events = coordinator.subscribe();
    let closed = key(&repository, CACHED_NUMBER);

    coordinator.prioritize(closed.clone(), Default::default()).expect("prioritize");
    next_terminal(&mut events).await;
    coordinator.cancel(&closed).expect("cancel");
    coordinator.on_list_page(repository.as_str(), &[observation(FOLLOWING_NUMBER)]).await;
    next_terminal(&mut events).await;

    let open_sets = enforcer.open_sets.lock().expect("open sets");
    assert_eq!(open_sets.len(), 2);
    assert!(open_sets[0].contains(&closed));
    assert!(!open_sets[1].contains(&closed));
}

#[tokio::test]
async fn list_row_enqueues_a_sync_only_when_updated_at_moved() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let repository = seed_repository(&store).await;
    cache_pull_request(&store, &repository, CACHED_NUMBER).await;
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
        Arc::new(CompleteSources),
        Arc::new(OpenBudget),
        Arc::new(NoopEnforcer),
        tokio::runtime::Handle::current(),
        NonZeroUsize::new(1).expect("concurrency"),
    );
    let mut events = coordinator.subscribe();
    coordinator.on_list_page(repository.as_str(), &[observation(CACHED_NUMBER)]).await;
    next_terminal(&mut events).await;

    let unchanged = PullRequestListObservation {
        number: CACHED_NUMBER,
        updated_at: Some(UPDATED_AT),
        head_oid: MOVED_HEAD.to_owned(),
    };
    let moved =
        PullRequestListObservation { updated_at: Some(UPDATED_AT + 1), ..unchanged.clone() };
    let after_unchanged = coordinator.on_list_page(repository.as_str(), &[unchanged]).await;
    let after_moved = coordinator.on_list_page(repository.as_str(), &[moved]).await;

    assert_eq!(after_unchanged, 0);
    assert_eq!(after_moved, 1);
}

#[tokio::test]
async fn row_without_provider_updated_at_is_enqueued() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let repository = seed_repository(&store).await;
    cache_pull_request(&store, &repository, CACHED_NUMBER).await;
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
        Arc::new(CompleteSources),
        Arc::new(OpenBudget),
        Arc::new(NoopEnforcer),
        tokio::runtime::Handle::current(),
        NonZeroUsize::new(1).expect("concurrency"),
    );
    let mut events = coordinator.subscribe();
    coordinator.on_list_page(repository.as_str(), &[observation(CACHED_NUMBER)]).await;
    next_terminal(&mut events).await;

    let undated = PullRequestListObservation { updated_at: None, ..observation(CACHED_NUMBER) };
    let queued = coordinator.on_list_page(repository.as_str(), &[undated]).await;

    assert_eq!(queued, 1);
}

pub(super) fn watch_coordinator() -> (tempfile::TempDir, Arc<PullRequestSyncCoordinator>) {
    let directory = tempfile::tempdir().expect("directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let coordinator = PullRequestSyncCoordinator::new(
        store,
        Arc::new(UnusedSources),
        Arc::new(SaturatedBudget),
        Arc::new(NoopEnforcer),
        tokio::runtime::Handle::current(),
        NonZeroUsize::new(CONCURRENCY).expect("concurrency"),
    );
    (directory, coordinator)
}

#[tokio::test]
async fn hint_refreshes_unchanged_open_reviews_only_in_its_repository_without_duplicates() {
    let directory = tempfile::tempdir().expect("directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let repository = seed_repository(&store).await;
    let other = seed_repository(&store).await;
    let keys = [
        key(&repository, CACHED_NUMBER),
        key(&repository, FOLLOWING_NUMBER),
        key(&other, CACHED_NUMBER),
    ];
    let coordinator = PullRequestSyncCoordinator::new(
        store.clone(),
        Arc::new(CompleteSources),
        Arc::new(OpenBudget),
        Arc::new(NoopEnforcer),
        tokio::runtime::Handle::current(),
        NonZeroUsize::new(1).expect("concurrency"),
    );
    let mut events = coordinator.subscribe();
    for key in &keys {
        let owner =
            if key.provider_repository_id == repository.as_str() { &repository } else { &other };
        cache_pull_request(&store, owner, key.number).await;
        open_pull_request_snapshot(&store, key.clone(), "account".to_owned(), OPENED_AT)
            .await
            .expect("open");
        coordinator.prioritize(key.clone(), Default::default()).expect("prioritize");
        assert!(matches!(next_terminal(&mut events).await, SyncEvent::Synced(_)));
    }
    assert_eq!(
        coordinator
            .on_list_page(
                repository.as_str(),
                &[observation(CACHED_NUMBER), observation(FOLLOWING_NUMBER)]
            )
            .await,
        0
    );
    while events.try_recv().is_ok() {}
    assert_eq!(
        coordinator.refresh_open_reviews(Some(std::slice::from_ref(&repository))).expect("refresh"),
        2
    );
    assert_eq!(
        coordinator.refresh_open_reviews(Some(std::slice::from_ref(&repository))).expect("repeat"),
        0
    );
    let mut queued = HashSet::new();
    while let Ok(event) = events.try_recv() {
        if let SyncEvent::DeltaQueued(key) = event {
            queued.insert(key);
        }
    }
    assert_eq!(queued, HashSet::from([keys[0].clone(), keys[1].clone()]));
    assert!(!coordinator.list_refresh_due(OPENED_AT).expect("repository refresh"));
    assert_eq!(coordinator.refresh_open_reviews(None).expect("all repositories"), 1);
    assert!(coordinator.list_refresh_due(OPENED_AT).expect("older list"));
    let later = jiff::Timestamp::now().as_second() + 60;
    assert!(!coordinator.list_refresh_due(later).expect("newer list"));
    assert!(matches!(events.try_recv().unwrap(), SyncEvent::DeltaQueued(key) if key == keys[2]));
    for key in &keys {
        coordinator.cancel(key).expect("cancel");
    }
    assert_eq!(
        coordinator.refresh_open_reviews(Some(std::slice::from_ref(&repository))).expect("closed"),
        0
    );
}

struct GatedEnforcer(tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<()>>);

impl SnapshotBudgetEnforcer for GatedEnforcer {
    fn enforce(&self, _open: HashSet<PullRequestSnapshotKey>) -> SnapshotFuture<'_, ()> {
        Box::pin(async move {
            let (release, wait) = tokio::sync::oneshot::channel();
            self.0.send(release).unwrap();
            wait.await.unwrap();
            Ok(())
        })
    }
}

#[tokio::test(start_paused = true)]
async fn running_review_coalesces_hints_into_one_rerun_and_cancel_drops_it() {
    let directory = tempfile::tempdir().expect("directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let repository = seed_repository(&store).await;
    cache_pull_request(&store, &repository, CACHED_NUMBER).await;
    let review = key(&repository, CACHED_NUMBER);
    open_pull_request_snapshot(&store, review.clone(), "account".to_owned(), OPENED_AT)
        .await
        .unwrap();
    let (calls, mut refreshes) = tokio::sync::mpsc::unbounded_channel();
    let coordinator = PullRequestSyncCoordinator::new(
        store,
        Arc::new(CompleteSources),
        Arc::new(OpenBudget),
        Arc::new(GatedEnforcer(calls)),
        tokio::runtime::Handle::current(),
        NonZeroUsize::new(1).unwrap(),
    );
    let mut events = coordinator.subscribe();
    coordinator.prioritize(review.clone(), Default::default()).unwrap();
    let first = tokio::time::timeout(EVENT_TIMEOUT, refreshes.recv()).await.unwrap().unwrap();
    for _ in 0..10 {
        assert_eq!(
            coordinator.refresh_open_reviews(Some(std::slice::from_ref(&repository))).unwrap(),
            0
        );
    }
    first.send(()).unwrap();
    assert!(matches!(next_terminal(&mut events).await, SyncEvent::Synced(_)));
    let second = tokio::time::timeout(EVENT_TIMEOUT, refreshes.recv()).await.unwrap().unwrap();
    assert!(refreshes.try_recv().is_err());
    second.send(()).unwrap();
    assert!(matches!(next_terminal(&mut events).await, SyncEvent::Synced(_)));
    assert!(tokio::time::timeout(EVENT_TIMEOUT, refreshes.recv()).await.is_err());
    assert_eq!(
        coordinator.refresh_open_reviews(Some(std::slice::from_ref(&repository))).unwrap(),
        1
    );
    let third = tokio::time::timeout(EVENT_TIMEOUT, refreshes.recv()).await.unwrap().unwrap();
    for _ in 0..10 {
        assert_eq!(
            coordinator.refresh_open_reviews(Some(std::slice::from_ref(&repository))).unwrap(),
            0
        );
    }
    coordinator.cancel(&review).unwrap();
    tokio::task::yield_now().await;
    assert!(third.is_closed());
    assert_eq!(
        coordinator.refresh_open_reviews(Some(std::slice::from_ref(&repository))).unwrap(),
        0
    );
    assert!(tokio::time::timeout(EVENT_TIMEOUT, refreshes.recv()).await.is_err());
}
