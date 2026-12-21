use std::sync::Arc;
use std::sync::Mutex;

use serde_json::json;
use shared_errors::Error;
use shared_types::CommitNode;
use shared_types::provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment};
use shared_types::pull_request_snapshot::{
    DELTA_WIRE_VERSION, SnapshotDelta, SnapshotMark, SnapshotUpsert,
};
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, SnapshotResource, SnapshotResourceState,
};
use store::{
    CommitOid, CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord,
    PullRequestRecord, PullRequestState, RecordId, SqlStore, StoredDeployment, StoredProviderKind,
    open_app_sql_store,
};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::pull_request_snapshot::{
    CURSOR_OVERLAP_SECONDS, DeltaSource, FallbackSource, SNAPSHOT_METADATA_ID, SnapshotFuture,
    SnapshotMetadata, SnapshotPriority, THREAD_SWEEP_INTERVAL_SECONDS, open_pull_request_snapshot,
    pin_pull_request_snapshot, read_pull_request_snapshot, run_pull_request_snapshot_sync,
    snapshot_delta, sync_pull_request_snapshot_reporting,
};

const PULL_REQUEST_NUMBER: u64 = 7;
const PINNED_AT: i64 = 1_700_000_000;
const SYNCED_AT: i64 = 1_700_000_100;
const FIRST_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MOVED_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FIRST_COMMIT: &str = "dddddddddddddddddddddddddddddddddddddddd";
const SECOND_COMMIT: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const MIN_COMMITS: usize = 3;
const BASE: &str = "cccccccccccccccccccccccccccccccccccccccc";
const STREAM_CAPACITY: usize = 64;
const PRIMARY_CALLS_BEFORE_FAILURE: usize = 3;
const PAGED_FILES: [&str; 3] = ["src/a.rs", "src/b.rs", "src/c.rs"];
const UNCHANGED_PATCH: &str = "unchanged";
const PAGED_MOVED_FILES: [&str; 3] = ["src/a.rs", "src/b.rs", "src/d.rs"];

struct FixtureSource {
    head: Mutex<String>,
    calls: Mutex<Vec<String>>,
    fail_after: Option<usize>,
    versioned: bool,
    paged: bool,
    fail_on: Option<&'static str>,
    thread_marks: Mutex<Vec<Option<i64>>>,
}

impl FixtureSource {
    fn new(fail_after: Option<usize>) -> Self {
        Self {
            head: Mutex::new(FIRST_HEAD.to_owned()),
            calls: Mutex::new(Vec::new()),
            fail_after,
            versioned: false,
            paged: false,
            fail_on: None,
            thread_marks: Mutex::new(Vec::new()),
        }
    }

    fn paged() -> Self {
        Self { paged: true, ..Self::new(None) }
    }

    fn paged_failing_on(call: &'static str) -> Self {
        Self { fail_on: Some(call), ..Self::paged() }
    }

    fn versioned() -> Self {
        Self { versioned: true, ..Self::new(None) }
    }

    fn move_head(&self, head: &str) {
        *self.head.lock().expect("head lock") = head.to_owned();
    }

    fn head(&self) -> String {
        self.head.lock().expect("head lock").clone()
    }

    fn record(&self, call: String) -> Result<(), Error> {
        let mut calls = self.calls.lock().expect("calls lock");
        if self.fail_after.is_some_and(|limit| calls.len() >= limit)
            || self.fail_on == Some(call.as_str())
        {
            return Err(Error::Validation { reason: "primary is down".to_owned() });
        }
        calls.push(call);
        Ok(())
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("calls lock").clone()
    }
}

fn mark() -> SnapshotMark {
    SnapshotMark { validator: None, cursor: None, server_at: SYNCED_AT }
}

fn comment(id: &str) -> ProviderReviewComment {
    serde_json::from_value(json!({
        "id": id,
        "author": { "login": "reviewer", "kind": null },
        "body": "body",
        "createdAt": "2026-12-10T00:00:00Z",
        "minimized": { "kind": "unspecified" },
        "reactions": []
    }))
    .expect("comment")
}

fn check(id: &str, head: &str) -> ProviderCheck {
    serde_json::from_value(json!({
        "id": id,
        "name": "build",
        "status": "completed",
        "conclusion": "success",
        "headOid": head,
        "webUrl": null
    }))
    .expect("check")
}

fn file(path: &str) -> ProviderChangedFile {
    serde_json::from_value(json!({ "path": path, "kind": "modified" })).expect("file")
}

fn patched_file(path: &str, patch: &str) -> ProviderChangedFile {
    serde_json::from_value(json!({ "path": path, "kind": "modified", "patch": patch }))
        .expect("patched file")
}

fn commit(sha: &str) -> CommitNode {
    let signature = json!({ "name": "a", "email": "a@a", "timestamp": 1, "offsetMinutes": 0 });
    serde_json::from_value(json!({
        "sha": sha,
        "parents": [],
        "author": signature,
        "committer": signature,
        "summary": "summary"
    }))
    .expect("commit")
}

impl DeltaSource for FixtureSource {
    fn health(&self) -> SnapshotFuture<'_, ()> {
        Box::pin(async move { self.record("health".to_owned()) })
    }

    fn metadata(
        &self,
        _head_oid: String,
        _mark: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<SnapshotMetadata>> {
        Box::pin(async move {
            self.record("metadata".to_owned())?;
            let head = self.head();
            Ok(SnapshotDelta {
                resource: SnapshotResource::Metadata,
                synced_head: head.clone(),
                mark: mark(),
                upserts: vec![SnapshotUpsert {
                    id: SNAPSHOT_METADATA_ID.to_owned(),
                    provider_version: None,
                    body: SnapshotMetadata { head_oid: head, base_oid: Some(BASE.to_owned()) },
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
        page: Option<String>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderChangedFile>> {
        Box::pin(async move {
            if self.paged {
                let index = page.as_deref().map_or(0, |cursor| cursor.len());
                let paths = if head_oid == FIRST_HEAD { PAGED_FILES } else { PAGED_MOVED_FILES };
                self.record(format!("files:{index}"))?;
                let next = (index < PAGED_FILES.len() - 1).then(|| "n".repeat(index + 1));
                let paged_mark = SnapshotMark { cursor: next, ..mark() };
                let patch = if index == 0 { UNCHANGED_PATCH } else { head_oid.as_str() };
                return Ok(snapshot_delta(
                    &head_oid,
                    vec![patched_file(paths[index], patch)],
                    paged_mark,
                    index == 0,
                ));
            }
            self.record(format!("files:{head_oid}"))?;
            let files = vec![file("src/a.rs"), file("src/b.rs")];
            let mut delta =
                snapshot_delta(&head_oid, files, mark(), page.is_none() && !self.versioned);
            if self.versioned {
                for upsert in &mut delta.upserts {
                    upsert.provider_version = Some("v1".to_owned());
                }
            }
            Ok(delta)
        })
    }

    fn threads_since(
        &self,
        mark_since: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderReviewComment>> {
        Box::pin(async move {
            self.record(format!("threads:{}", mark_since.is_some()))?;
            self.thread_marks
                .lock()
                .expect("thread marks lock")
                .push(mark_since.as_ref().map(|mark| mark.server_at));
            Ok(snapshot_delta("", vec![comment("c1")], mark(), mark_since.is_none()))
        })
    }

    fn checks(
        &self,
        head_oid: String,
        mark_since: Option<SnapshotMark>,
    ) -> SnapshotFuture<'_, SnapshotDelta<ProviderCheck>> {
        Box::pin(async move {
            self.record(format!("checks:{head_oid}"))?;
            let checks = vec![check("k1", &head_oid)];
            Ok(snapshot_delta(&head_oid, checks, mark(), mark_since.is_none()))
        })
    }

    fn commits_since(
        &self,
        from: Option<String>,
        head_oid: String,
        _base_oid: String,
    ) -> SnapshotFuture<'_, SnapshotDelta<CommitNode>> {
        Box::pin(async move {
            self.record(format!("commits:{}:{head_oid}", from.as_deref().unwrap_or("none")))?;
            let commits = match from {
                Some(_) => vec![commit(&head_oid)],
                None => vec![commit(&head_oid), commit(FIRST_COMMIT), commit(SECOND_COMMIT)],
            };
            Ok(snapshot_delta(&head_oid, commits, mark(), from.is_none()))
        })
    }
}

fn record_id() -> RecordId {
    RecordId::generate().expect("record id")
}

pub(crate) async fn seed(store: &SqlStore) -> PullRequestSnapshotKey {
    let account = record_id();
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
    let repository = record_id();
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
    cache_head(store, &repository, FIRST_HEAD).await;
    PullRequestSnapshotKey {
        provider_repository_id: repository.as_str().to_owned(),
        number: PULL_REQUEST_NUMBER,
    }
}

async fn cache_head(store: &SqlStore, repository: &RecordId, head: &str) {
    store
        .upsert_pull_request(PullRequestRecord {
            id: RecordId::parse(&"7".repeat(store::RECORD_ID_LENGTH)).expect("pull request id"),
            provider_repository_id: repository.clone(),
            remote_pull_request_id: "pr-7".to_owned(),
            number: i32::try_from(PULL_REQUEST_NUMBER).expect("number"),
            title: "snapshot".to_owned(),
            state: PullRequestState::Open,
            head_oid: CommitOid::parse(head).expect("head"),
            fetched_at: PINNED_AT,
            base_oid: Some(CommitOid::parse(BASE).expect("base")),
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

#[tokio::test]
async fn sync_completes_every_resource_and_a_moved_head_flips_availability() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let key = seed(&store).await;
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let source = Arc::new(FixtureSource::new(None));

    let pinned = pin_pull_request_snapshot(&store, key.clone(), "account".to_owned(), PINNED_AT)
        .await
        .expect("pin");
    assert!(!pinned.available_offline);

    let synced = run_pull_request_snapshot_sync(
        &scheduler,
        directory.path(),
        Arc::clone(&store),
        source.clone(),
        key.clone(),
        SYNCED_AT,
        None,
    )
    .await
    .expect("sync");
    assert!(!SnapshotResource::ALL.is_empty());
    for resource in SnapshotResource::ALL {
        let state: &SnapshotResourceState = synced
            .manifest
            .resources
            .iter()
            .find(|state| state.resource == resource)
            .expect("resource recorded");
        assert!(state.complete, "{resource:?} must be complete");
    }
    assert!(synced.available_offline);
    assert_eq!(
        source.calls(),
        [
            "health".to_owned(),
            "metadata".to_owned(),
            format!("files:{FIRST_HEAD}"),
            "threads:false".to_owned(),
            format!("checks:{FIRST_HEAD}"),
            format!("commits:none:{FIRST_HEAD}"),
        ]
    );
    let files: Vec<ProviderChangedFile> =
        store.read_pull_request_snapshot_bodies(key.clone()).await.expect("files");
    assert_eq!(files.len(), 2);
    let commits: Vec<CommitNode> =
        store.read_pull_request_snapshot_bodies(key.clone()).await.expect("commits");
    assert!(commits.len() >= MIN_COMMITS);

    let record = store.read_pull_request_snapshot(key.clone()).await.expect("manifest");
    assert_eq!(record.expect("pinned").head_oid, FIRST_HEAD);

    source.move_head(MOVED_HEAD);
    let repository = RecordId::parse(&key.provider_repository_id).expect("repository id");
    cache_head(&store, &repository, MOVED_HEAD).await;
    let moved =
        read_pull_request_snapshot(&store, key.clone()).await.expect("read").expect("pinned");
    assert!(!moved.available_offline);

    let resynced = run_pull_request_snapshot_sync(
        &scheduler,
        directory.path(),
        Arc::clone(&store),
        source,
        key,
        SYNCED_AT,
        None,
    )
    .await
    .expect("resync");
    assert_eq!(resynced.manifest.head_oid, MOVED_HEAD);
    assert!(resynced.available_offline);
}

#[tokio::test]
async fn fast_forward_head_fetches_only_new_commits_checks_files() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let key = seed(&store).await;
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let source = Arc::new(FixtureSource::new(None));
    pin_pull_request_snapshot(&store, key.clone(), "account".to_owned(), PINNED_AT)
        .await
        .expect("pin");
    run_pull_request_snapshot_sync(
        &scheduler,
        directory.path(),
        Arc::clone(&store),
        source.clone(),
        key.clone(),
        SYNCED_AT,
        None,
    )
    .await
    .expect("first sync");
    let calls_before = source.calls().len();

    source.move_head(MOVED_HEAD);
    let repository = RecordId::parse(&key.provider_repository_id).expect("repository id");
    cache_head(&store, &repository, MOVED_HEAD).await;
    open_pull_request_snapshot(&store, key.clone(), "account".to_owned(), SYNCED_AT)
        .await
        .expect("open after the head moved");
    let (sink, mut events) = tokio::sync::mpsc::channel(STREAM_CAPACITY);
    run_pull_request_snapshot_sync(
        &scheduler,
        directory.path(),
        Arc::clone(&store),
        source.clone(),
        key.clone(),
        SYNCED_AT + 1,
        Some(sink),
    )
    .await
    .expect("second sync");

    assert_eq!(
        source.calls()[calls_before..],
        [
            "health".to_owned(),
            "metadata".to_owned(),
            format!("files:{MOVED_HEAD}"),
            "threads:true".to_owned(),
            format!("checks:{MOVED_HEAD}"),
            format!("commits:{FIRST_HEAD}:{MOVED_HEAD}"),
        ]
    );
    let commits: Vec<CommitNode> =
        store.read_pull_request_snapshot_bodies(key.clone()).await.expect("commits");
    assert_eq!(commits.len(), MIN_COMMITS + 1);
    assert!(commits.iter().any(|commit| commit.sha == MOVED_HEAD));
    let threads: Vec<ProviderReviewComment> =
        store.read_pull_request_snapshot_bodies(key.clone()).await.expect("threads");
    assert_eq!(threads.len(), 1);
    let mut streamed = 0;
    while let Ok(event) = events.try_recv() {
        assert_eq!(event.wire_version, DELTA_WIRE_VERSION);
        assert_eq!(event.manifest.head_oid, MOVED_HEAD);
        streamed += 1;
    }
    assert!(streamed >= SnapshotResource::ALL.len() - 1);
}

#[tokio::test]
async fn saas_failure_mid_sync_falls_back_to_direct() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let key = seed(&store).await;
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let primary = Arc::new(FixtureSource::new(Some(PRIMARY_CALLS_BEFORE_FAILURE)));
    let direct = Arc::new(FixtureSource::new(None));
    let fallback = Arc::new(FallbackSource::new(
        Some(primary.clone() as Arc<dyn DeltaSource>),
        direct.clone() as Arc<dyn DeltaSource>,
    ));
    pin_pull_request_snapshot(&store, key.clone(), "account".to_owned(), PINNED_AT)
        .await
        .expect("pin");

    let synced = run_pull_request_snapshot_sync(
        &scheduler,
        directory.path(),
        Arc::clone(&store),
        fallback.clone(),
        key,
        SYNCED_AT,
        None,
    )
    .await
    .expect("sync");

    assert!(synced.available_offline);
    assert_eq!(primary.calls().len(), PRIMARY_CALLS_BEFORE_FAILURE);
    let direct_calls = direct.calls();
    assert!(!direct_calls.is_empty());
    assert_eq!(direct_calls[0], "threads:false");
    assert!(fallback.take_fallback_reason().await.is_some());
    assert!(fallback.take_fallback_reason().await.is_none());
}

#[tokio::test]
async fn fallback_drops_upserts_already_seen_at_the_same_provider_version() {
    let fallback = FallbackSource::new(None, Arc::new(FixtureSource::versioned()));

    let first = fallback.files_page(FIRST_HEAD.to_owned(), None, None, None).await.expect("first");
    let second =
        fallback.files_page(FIRST_HEAD.to_owned(), None, None, None).await.expect("second");

    assert_eq!(first.upserts.len(), 2);
    assert!(second.upserts.is_empty());
}

#[tokio::test]
async fn sync_fetches_selected_file_page_before_threads_and_the_rest_after() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let key = seed(&store).await;
    open_pull_request_snapshot(&store, key.clone(), "account".to_owned(), PINNED_AT)
        .await
        .expect("open");
    let source = FixtureSource::paged();
    let priority = SnapshotPriority { selected: Some(PAGED_FILES[1].to_owned()), group: vec![] };

    sync_pull_request_snapshot_reporting(
        &store,
        &source,
        &key,
        SYNCED_AT,
        |_| Ok(()),
        || Ok(priority.clone()),
        None,
    )
    .await
    .expect("sync");

    let calls = source.calls();
    let position = |call: &str| calls.iter().position(|recorded| recorded == call).expect(call);
    assert_eq!(calls.iter().filter(|call| call.starts_with("files:")).count(), PAGED_FILES.len());
    assert!(position("files:1") < position("threads:false"));
    assert!(position("threads:false") < position("files:2"));
    let files: Vec<ProviderChangedFile> =
        store.read_pull_request_snapshot_bodies(key).await.expect("files");
    assert_eq!(files.len(), PAGED_FILES.len());
}

#[tokio::test]
async fn resumed_sync_with_selected_file_stored_fetches_threads_before_remaining_pages() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let key = seed(&store).await;
    open_pull_request_snapshot(&store, key.clone(), "account".to_owned(), PINNED_AT)
        .await
        .expect("open");
    let priority = SnapshotPriority { selected: Some(PAGED_FILES[0].to_owned()), group: vec![] };
    let interrupted = FixtureSource::paged_failing_on("files:1");
    sync_pull_request_snapshot_reporting(
        &store,
        &interrupted,
        &key,
        SYNCED_AT,
        |_| Ok(()),
        || Ok(priority.clone()),
        None,
    )
    .await
    .expect_err("interrupted");
    let source = FixtureSource::paged();

    sync_pull_request_snapshot_reporting(
        &store,
        &source,
        &key,
        SYNCED_AT,
        |_| Ok(()),
        || Ok(priority.clone()),
        None,
    )
    .await
    .expect("resume");

    let calls = source.calls();
    let position = |call: &str| calls.iter().position(|recorded| recorded == call).expect(call);
    assert!(!calls.iter().any(|call| call == "files:0"));
    assert!(!calls.iter().any(|call| call == "threads:false"));
    assert!(position("threads:true") < position("files:2"));
}

async fn sync_at_head(
    store: &SqlStore,
    key: &PullRequestSnapshotKey,
    source: &FixtureSource,
    head: &str,
    now: i64,
) -> Result<(), Error> {
    source.move_head(head);
    let repository = RecordId::parse(&key.provider_repository_id).expect("repository id");
    cache_head(store, &repository, head).await;
    open_pull_request_snapshot(store, key.clone(), "account".to_owned(), now)
        .await
        .expect("open at head");
    sync_pull_request_snapshot_reporting(
        store,
        source,
        key,
        now,
        |_| Ok(()),
        || Ok(SnapshotPriority::default()),
        None,
    )
    .await
    .map(|_| ())
}

async fn stored_files(
    store: &SqlStore,
    key: &PullRequestSnapshotKey,
) -> Vec<(String, Option<String>)> {
    let mut files: Vec<ProviderChangedFile> =
        store.read_pull_request_snapshot_bodies(key.clone()).await.expect("files");
    files.sort_by(|left, right| left.path.cmp(&right.path));
    files.into_iter().map(|file| (file.path, file.patch)).collect()
}

#[tokio::test]
async fn interrupted_walk_at_a_moved_head_keeps_stored_files_until_the_restarted_walk_ends() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(directory.path()).expect("store");
    let key = seed(&store).await;
    open_pull_request_snapshot(&store, key.clone(), "account".to_owned(), PINNED_AT)
        .await
        .expect("open");
    sync_at_head(&store, &key, &FixtureSource::paged(), FIRST_HEAD, SYNCED_AT)
        .await
        .expect("first sync");
    sync_at_head(
        &store,
        &key,
        &FixtureSource::paged_failing_on("files:1"),
        MOVED_HEAD,
        SYNCED_AT + 1,
    )
    .await
    .expect_err("interrupted");
    assert_eq!(
        stored_files(&store, &key).await,
        [
            ("src/a.rs".to_owned(), Some(UNCHANGED_PATCH.to_owned())),
            ("src/b.rs".to_owned(), Some(FIRST_HEAD.to_owned())),
            ("src/c.rs".to_owned(), Some(FIRST_HEAD.to_owned())),
        ]
    );
    sync_at_head(&store, &key, &FixtureSource::paged(), MOVED_HEAD, SYNCED_AT + 2)
        .await
        .expect("resumed sync");

    assert_eq!(
        stored_files(&store, &key).await,
        [
            ("src/a.rs".to_owned(), Some(UNCHANGED_PATCH.to_owned())),
            ("src/b.rs".to_owned(), Some(MOVED_HEAD.to_owned())),
            ("src/d.rs".to_owned(), Some(MOVED_HEAD.to_owned())),
        ]
    );
}

#[tokio::test]
async fn skip_walk_completes_within_one_sync_while_threads_keep_failing() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(directory.path()).expect("store");
    let key = seed(&store).await;
    open_pull_request_snapshot(&store, key.clone(), "account".to_owned(), PINNED_AT)
        .await
        .expect("open");
    sync_at_head(&store, &key, &FixtureSource::paged(), FIRST_HEAD, SYNCED_AT)
        .await
        .expect("first sync");
    sync_at_head(
        &store,
        &key,
        &FixtureSource::paged_failing_on("threads:true"),
        MOVED_HEAD,
        SYNCED_AT + 1,
    )
    .await
    .expect_err("threads down");

    assert_eq!(
        stored_files(&store, &key).await,
        [
            ("src/a.rs".to_owned(), Some(UNCHANGED_PATCH.to_owned())),
            ("src/b.rs".to_owned(), Some(MOVED_HEAD.to_owned())),
            ("src/d.rs".to_owned(), Some(MOVED_HEAD.to_owned())),
        ]
    );
}

#[tokio::test]
async fn thread_sweep_tick_bypasses_the_incremental_mark_so_resolve_state_is_refreshed() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(directory.path()).expect("store");
    let key = seed(&store).await;
    let source = FixtureSource::new(None);
    pin_pull_request_snapshot(&store, key.clone(), "account".to_owned(), PINNED_AT)
        .await
        .expect("pin");

    sync_at_head(&store, &key, &source, FIRST_HEAD, SYNCED_AT).await.expect("first sync");
    sync_at_head(&store, &key, &source, FIRST_HEAD, SYNCED_AT + 1).await.expect("early sync");
    sync_at_head(&store, &key, &source, FIRST_HEAD, SYNCED_AT + THREAD_SWEEP_INTERVAL_SECONDS)
        .await
        .expect("sweep sync");

    let thread_calls: Vec<String> =
        source.calls().into_iter().filter(|call| call.starts_with("threads:")).collect();
    assert_eq!(thread_calls, ["threads:false", "threads:true", "threads:false"]);
}

#[tokio::test]
async fn resumed_thread_mark_keeps_the_overlap_behind_the_stored_server_date() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(directory.path()).expect("store");
    let key = seed(&store).await;
    let source = FixtureSource::new(None);
    pin_pull_request_snapshot(&store, key.clone(), "account".to_owned(), PINNED_AT)
        .await
        .expect("pin");

    sync_at_head(&store, &key, &source, FIRST_HEAD, SYNCED_AT).await.expect("first sync");
    sync_at_head(&store, &key, &source, FIRST_HEAD, SYNCED_AT + 1).await.expect("second sync");

    let marks = source.thread_marks.lock().expect("thread marks lock").clone();
    assert_eq!(marks, [None, Some(SYNCED_AT - CURSOR_OVERLAP_SECONDS)]);
}

#[tokio::test]
async fn push_keeps_older_comments_readable_after_incremental_thread_refresh() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(directory.path()).expect("store");
    let key = seed(&store).await;
    let source = FixtureSource::new(None);
    pin_pull_request_snapshot(&store, key.clone(), "account".to_owned(), PINNED_AT)
        .await
        .expect("pin");
    sync_at_head(&store, &key, &source, FIRST_HEAD, SYNCED_AT).await.expect("first sync");
    let older = comment("older");
    store
        .commit_snapshot_delta(
            key.clone(),
            snapshot_delta(FIRST_HEAD, vec![older.clone()], mark(), false),
            None,
        )
        .await
        .expect("older comment");
    let before = store
        .read_pull_request_snapshot_bodies::<ProviderReviewComment>(key.clone())
        .await
        .expect("comments before push");
    assert_eq!(before.len(), 2);
    assert!(before.iter().any(|comment| comment.id == older.id && comment.body == older.body));
    sync_at_head(&store, &key, &source, MOVED_HEAD, SYNCED_AT + 1)
        .await
        .expect("push and incremental refresh");
    let after = store
        .read_pull_request_snapshot_bodies::<ProviderReviewComment>(key)
        .await
        .expect("comments after push");
    assert_eq!(
        serde_json::to_value(after).expect("after"),
        serde_json::to_value(before).expect("before")
    );
    assert_eq!(
        *source.thread_marks.lock().expect("thread marks"),
        [None, Some(SYNCED_AT - CURSOR_OVERLAP_SECONDS)]
    );
}
