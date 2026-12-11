use std::sync::Arc;
use std::sync::Mutex;

use serde_json::json;
use shared_types::CommitNode;
use shared_types::provider::{ProviderChangedFile, ProviderCheck, ProviderReviewComment};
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
    SnapshotFetch, SnapshotFuture, SnapshotMetadata, SnapshotSource, pin_pull_request_snapshot,
    read_pull_request_snapshot, run_pull_request_snapshot_sync,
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
const FILES_VALIDATOR: &str = "\"files-etag\"";

struct FixtureSource {
    head: Mutex<String>,
}

impl FixtureSource {
    fn move_head(&self, head: &str) {
        *self.head.lock().expect("head lock") = head.to_owned();
    }

    fn head(&self) -> String {
        self.head.lock().expect("head lock").clone()
    }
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

impl SnapshotSource for FixtureSource {
    fn metadata(
        &self,
        _validator: Option<&str>,
    ) -> SnapshotFuture<'_, SnapshotFetch<SnapshotMetadata>> {
        Box::pin(async move {
            Ok(SnapshotFetch::Fresh {
                value: SnapshotMetadata { head_oid: self.head(), base_oid: Some(BASE.to_owned()) },
                validator: None,
            })
        })
    }

    fn files(
        &self,
        _head_oid: &str,
        _validator: Option<&str>,
    ) -> SnapshotFuture<'_, SnapshotFetch<Vec<ProviderChangedFile>>> {
        Box::pin(async move {
            Ok(SnapshotFetch::Fresh {
                value: vec![file("src/a.rs"), file("src/b.rs")],
                validator: Some(FILES_VALIDATOR.to_owned()),
            })
        })
    }

    fn threads(
        &self,
        _validator: Option<&str>,
    ) -> SnapshotFuture<'_, SnapshotFetch<Vec<ProviderReviewComment>>> {
        Box::pin(
            async move { Ok(SnapshotFetch::Fresh { value: vec![comment("c1")], validator: None }) },
        )
    }

    fn checks(&self, head_oid: &str) -> SnapshotFuture<'_, Vec<ProviderCheck>> {
        let head_oid = head_oid.to_owned();
        Box::pin(async move { Ok(vec![check("k1", &head_oid)]) })
    }

    fn commits(&self, head_oid: &str, _base_oid: &str) -> SnapshotFuture<'_, Vec<CommitNode>> {
        let head_oid = head_oid.to_owned();
        Box::pin(
            async move { Ok(vec![commit(&head_oid), commit(FIRST_COMMIT), commit(SECOND_COMMIT)]) },
        )
    }
}

fn record_id() -> RecordId {
    RecordId::generate().expect("record id")
}

async fn seed(store: &SqlStore) -> PullRequestSnapshotKey {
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
    let source = Arc::new(FixtureSource { head: Mutex::new(FIRST_HEAD.to_owned()) });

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
    let files_state = synced
        .manifest
        .resources
        .iter()
        .find(|state| state.resource == SnapshotResource::FilesAndDiff)
        .expect("files state");
    assert_eq!(files_state.validator.as_deref(), Some(FILES_VALIDATOR));
    assert_eq!(files_state.fetched_at, Some(SYNCED_AT));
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
    )
    .await
    .expect("resync");
    assert_eq!(resynced.manifest.head_oid, MOVED_HEAD);
    assert!(resynced.available_offline);
}
