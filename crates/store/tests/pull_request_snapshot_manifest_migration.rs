use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde::Serialize;
use shared_types::provider::ProviderReviewComment;
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotDelta, SnapshotMark,
    SnapshotResource, SnapshotResourceState, SnapshotUpsert,
};
use store::DURABLE_ENGINE_FILE_NAME;
use store::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, MigrationBackup, PULL_REQUEST_SNAPSHOT_BODY_BYTES,
    PULL_REQUEST_SNAPSHOT_COMMENTS, PULL_REQUEST_SNAPSHOT_MANIFESTS,
};

use crate::sql_support::{open_store, scratch};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const BEFORE_MANIFEST_FLAGS_FORMAT: u32 = 16;
const BEFORE_BODY_TOTALS_FORMAT: u32 = 17;
const LEGACY_VALUE_FORMAT: u8 = 1;
const RECORD_VERSION_BYTES: usize = 8;
const HEAD: &str = "aaaa";
const PINNED_AT: i64 = 5;
const FETCHED_AT: i64 = 6;
const VALIDATOR: &str = "etag-1";
const NUMBERS: [u64; 2] = [7, 8];

type RawRecord = (Vec<u8>, Vec<u8>);

#[derive(Serialize)]
struct LegacyResourceState {
    resource: SnapshotResource,
    cursor: Option<String>,
    validator: Option<String>,
    fetched_at: Option<i64>,
    complete: bool,
}

#[derive(Serialize)]
struct LegacyManifest {
    key: PullRequestSnapshotKey,
    provider_account_id: String,
    head_oid: String,
    base_oid: Option<String>,
    pinned_at: i64,
    resources: Vec<LegacyResourceState>,
}

fn key(number: u64) -> PullRequestSnapshotKey {
    PullRequestSnapshotKey { provider_repository_id: "repository".to_owned(), number }
}

fn manifest(number: u64) -> PullRequestSnapshotManifest {
    PullRequestSnapshotManifest {
        key: key(number),
        provider_account_id: "account".to_owned(),
        head_oid: HEAD.to_owned(),
        base_oid: None,
        pinned_at: PINNED_AT,
        resources: vec![
            SnapshotResourceState {
                validator: Some(VALIDATOR.to_owned()),
                fetched_at: Some(FETCHED_AT),
                complete: true,
                synced_head: Some(HEAD.to_owned()),
                ..SnapshotResourceState::pending(SnapshotResource::Metadata)
            },
            SnapshotResourceState {
                cursor: Some("page-2".to_owned()),
                ..SnapshotResourceState::pending(SnapshotResource::FilesAndDiff)
            },
        ],
        pinned: true,
        opened_at: PINNED_AT,
    }
}

fn legacy_value(manifest: &PullRequestSnapshotManifest, version: &[u8]) -> Vec<u8> {
    let legacy = LegacyManifest {
        key: manifest.key.clone(),
        provider_account_id: manifest.provider_account_id.clone(),
        head_oid: manifest.head_oid.clone(),
        base_oid: manifest.base_oid.clone(),
        pinned_at: manifest.pinned_at,
        resources: manifest
            .resources
            .iter()
            .map(|state| LegacyResourceState {
                resource: state.resource,
                cursor: state.cursor.clone(),
                validator: state.validator.clone(),
                fetched_at: state.fetched_at,
                complete: state.complete,
            })
            .collect(),
    };
    let payload = postcard::to_allocvec(&legacy).expect("encode legacy manifest");
    [version, &[LEGACY_VALUE_FORMAT], payload.as_slice()].concat()
}

fn records_with_prefix(path: &std::path::Path, prefix: &[u8]) -> Vec<RawRecord> {
    let database = Database::create(path).expect("raw open");
    let transaction = database.begin_read().expect("raw read");
    let table = transaction.open_table(RAW_RECORDS).expect("raw table");
    table
        .iter()
        .expect("iterate")
        .map(|entry| entry.expect("entry"))
        .map(|(key, value)| (key.value().to_vec(), value.value().to_vec()))
        .filter(|(key, _)| key.starts_with(prefix))
        .collect()
}

fn manifest_records(path: &std::path::Path) -> Vec<RawRecord> {
    records_with_prefix(path, PULL_REQUEST_SNAPSHOT_MANIFESTS.prefix().bytes)
}

async fn current_manifest_records() -> Vec<RawRecord> {
    let directory = scratch();
    let current = {
        let store = open_store(directory.path());
        for number in NUMBERS {
            let cached = store.cache_pull_request_snapshot(manifest(number)).await.expect("cache");
            store.set_pull_request_snapshot_pinned(cached.key, true).await.expect("pin");
        }
        directory.path().join(DURABLE_ENGINE_FILE_NAME)
    };
    manifest_records(&current)
}

fn legacy_engine(path: &std::path::Path, format: u32, records: &[RawRecord]) {
    Engine::open_at(path, DEFAULT_COMMIT_LIMITS, format, &[], MigrationBackup::Retain)
        .expect("create legacy engine")
        .close()
        .expect("close");
    let database = Database::create(path).expect("raw open");
    let transaction = database.begin_write().expect("raw write");
    {
        let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
        for (key, value) in records {
            table.insert(key.as_slice(), value.as_slice()).expect("raw insert");
        }
    }
    transaction.commit().expect("raw commit");
}

#[tokio::test]
async fn format_sixteen_manifests_keep_resources_and_become_pinned() {
    let current = current_manifest_records().await;
    assert_eq!(current.len(), NUMBERS.len());
    let legacy: Vec<RawRecord> = current
        .iter()
        .zip(NUMBERS)
        .map(|((key, value), number)| {
            (key.clone(), legacy_value(&manifest(number), &value[..RECORD_VERSION_BYTES]))
        })
        .collect();
    assert_eq!(legacy.len(), current.len());
    let directory = scratch();
    legacy_engine(
        &directory.path().join(DURABLE_ENGINE_FILE_NAME),
        BEFORE_MANIFEST_FLAGS_FORMAT,
        &legacy,
    );

    let store = open_store(directory.path());

    for number in NUMBERS {
        let migrated = store
            .read_pull_request_snapshot(key(number))
            .await
            .expect("read")
            .expect("manifest survives");
        assert_eq!(migrated, manifest(number));
    }
    drop(store);
    assert_eq!(manifest_records(&directory.path().join(DURABLE_ENGINE_FILE_NAME)), current);
}

fn comment(id: &str) -> ProviderReviewComment {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "author": { "login": "reviewer", "kind": null },
        "body": "body",
        "createdAt": "2026-12-10T00:00:00Z",
        "minimized": { "kind": "unspecified" },
        "reactions": []
    }))
    .expect("comment")
}

fn comment_delta(ids: &[&str]) -> SnapshotDelta<ProviderReviewComment> {
    SnapshotDelta {
        resource: SnapshotResource::Threads,
        synced_head: HEAD.to_owned(),
        mark: SnapshotMark { validator: None, cursor: None, server_at: FETCHED_AT },
        upserts: ids
            .iter()
            .map(|id| SnapshotUpsert {
                id: (*id).to_owned(),
                provider_version: None,
                body: comment(id),
            })
            .collect(),
        deletes: Vec::new(),
        replace: false,
    }
}

#[tokio::test]
async fn format_seventeen_snapshots_gain_a_body_total_matching_their_bodies() {
    let source = scratch();
    let (expected, retained) = {
        let store = open_store(source.path());
        let cached = store.cache_pull_request_snapshot(manifest(NUMBERS[0])).await.expect("cache");
        store
            .commit_snapshot_delta(cached.key.clone(), comment_delta(&["c1", "c2"]), None)
            .await
            .expect("delta");
        let expected =
            store.pull_request_snapshot_body_bytes(key(NUMBERS[0])).await.expect("bytes");
        drop(store);
        let path = source.path().join(DURABLE_ENGINE_FILE_NAME);
        let retained: Vec<RawRecord> = [
            PULL_REQUEST_SNAPSHOT_MANIFESTS.prefix().bytes,
            PULL_REQUEST_SNAPSHOT_COMMENTS.prefix().bytes,
        ]
        .into_iter()
        .flat_map(|prefix| records_with_prefix(&path, prefix))
        .collect();
        assert!(
            records_with_prefix(&path, PULL_REQUEST_SNAPSHOT_BODY_BYTES.prefix().bytes).len() == 1
        );
        (expected, retained)
    };
    assert_eq!(retained.len(), 3);
    let directory = scratch();
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    legacy_engine(&path, BEFORE_BODY_TOTALS_FORMAT, &retained);
    assert!(records_with_prefix(&path, PULL_REQUEST_SNAPSHOT_BODY_BYTES.prefix().bytes).is_empty());

    let store = open_store(directory.path());

    assert_eq!(
        store.pull_request_snapshot_body_bytes(key(NUMBERS[0])).await.expect("bytes"),
        expected
    );
    drop(store);
    assert_eq!(
        records_with_prefix(&path, PULL_REQUEST_SNAPSHOT_BODY_BYTES.prefix().bytes).len(),
        1
    );
}
