use crate::engine_format;
use crate::legacy_records::{RawRecord, legacy_engine, records_with_prefix};
use serde::Serialize;
use shared_types::provider::{ProviderCheck, ProviderReviewComment};
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotDelta, SnapshotMark,
    SnapshotResource, SnapshotResourceState, SnapshotUpsert,
};
use store::engine::{
    PULL_REQUEST_SNAPSHOT_BODY_BYTES, PULL_REQUEST_SNAPSHOT_COMMENTS,
    PULL_REQUEST_SNAPSHOT_MANIFESTS,
};
use store::{
    DURABLE_ENGINE_FILE_NAME, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord,
    PullRequestRecord, StoredProviderKind,
};

use crate::record_seed::SeedStore;
use crate::sql_support::{
    open_store, provider_account, provider_repository, pull_request, scratch, seeded_id, seeded_oid,
};

const BEFORE_MANIFEST_FLAGS_FORMAT: u32 = 16;
const BEFORE_BODY_TOTALS_FORMAT: u32 = 17;
const BEFORE_CHECKS_RESET_FORMAT: u32 = 23;
const LEGACY_VALUE_FORMAT: u8 = 1;
const RECORD_VERSION_BYTES: usize = 8;
const HEAD: &str = "aaaa";
const PINNED_AT: i64 = 5;
const FETCHED_AT: i64 = 6;
const VALIDATOR: &str = "etag-1";
const GREEN: &str = "success";
const GITLAB_SEEDS: [&str; 3] = ["31", "32", "33"];
const NUMBERS: [u64; 2] = [7, 8];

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

#[tokio::test]
async fn format_twenty_three_checks_are_dropped_and_read_again() {
    let directory = scratch();
    let [account_id, repository_id, gitlab_id] = GITLAB_SEEDS.map(seeded_id);
    let mut github = pull_request(&seeded_oid("ab"));
    github.facts.ci_status = Some(GREEN.to_owned());
    github.display.ci_rollup = Some(GREEN.to_owned());
    let gitlab = PullRequestRecord {
        id: gitlab_id,
        provider_repository_id: repository_id.clone(),
        ..github.clone()
    };
    let without_checks = {
        let store = open_store(directory.path());
        store.upsert_provider_account(provider_account()).await.expect("GitHub account");
        let gitlab_account = ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: StoredProviderKind::GitLab,
            host: ProviderHost::parse("gitlab.com").expect("host"),
            origin: "https://gitlab.com:443".to_owned(),
            ..provider_account()
        };
        store.upsert_provider_account(gitlab_account).await.expect("GitLab account");
        store.seed_provider_repository(provider_repository()).await.expect("GitHub repository");
        let gitlab_repository = ProviderRepositoryRecord {
            id: repository_id,
            provider_account_id: account_id,
            ..provider_repository()
        };
        store.seed_provider_repository(gitlab_repository).await.expect("GitLab repository");
        for record in [&github, &gitlab] {
            store.upsert_pull_request(record.clone()).await.expect("listed row");
            let stored = store.find_pull_request(record.id.clone()).await.expect("read");
            assert_eq!(stored.expect("row").facts.ci_status.as_deref(), Some(GREEN));
        }
        let mut stored = manifest(NUMBERS[0]);
        stored.resources.push(SnapshotResourceState::pending(SnapshotResource::CiChecks));
        let key = store.cache_pull_request_snapshot(stored).await.expect("cache").key;
        store
            .commit_snapshot_delta(key.clone(), comment_delta(&["c1"]), None)
            .await
            .expect("comments");
        let without_checks =
            store.pull_request_snapshot_body_bytes(key.clone()).await.expect("bytes");
        let check: ProviderCheck = serde_json::from_value(serde_json::json!({
            "id": "1", "name": "build", "status": "completed", "conclusion": "success",
            "headOid": HEAD, "webUrl": null
        }))
        .expect("check");
        let delta = SnapshotDelta {
            resource: SnapshotResource::CiChecks,
            synced_head: HEAD.to_owned(),
            mark: SnapshotMark {
                validator: Some(VALIDATOR.to_owned()),
                cursor: None,
                server_at: FETCHED_AT,
            },
            upserts: vec![SnapshotUpsert {
                id: "1".to_owned(),
                provider_version: None,
                body: check,
            }],
            deletes: Vec::new(),
            replace: true,
        };
        store.commit_snapshot_delta(key.clone(), delta, None).await.expect("checks");
        let checks: Vec<ProviderCheck> =
            store.read_pull_request_snapshot_bodies(key).await.expect("checks");
        assert_eq!(checks.len(), 1);
        without_checks
    };
    engine_format::set_format(
        &directory.path().join(DURABLE_ENGINE_FILE_NAME),
        BEFORE_CHECKS_RESET_FORMAT,
    );

    let store = open_store(directory.path());

    for (record, kept) in [(github, Some(GREEN)), (gitlab, None)] {
        let row = store.find_pull_request(record.id).await.expect("read").expect("row survives");
        assert_eq!(row.facts.ci_status.as_deref(), kept);
        assert_eq!(row.display.ci_rollup.as_deref(), kept);
        assert_eq!(row.title, record.title);
    }
    let key = key(NUMBERS[0]);
    let checks: Vec<ProviderCheck> =
        store.read_pull_request_snapshot_bodies(key.clone()).await.expect("checks");
    assert!(checks.is_empty());
    assert_eq!(
        store.pull_request_snapshot_body_bytes(key.clone()).await.expect("bytes"),
        without_checks
    );
    let resources = store
        .read_pull_request_snapshot(key)
        .await
        .expect("read")
        .expect("manifest survives")
        .resources;
    assert!(resources.contains(&SnapshotResourceState::pending(SnapshotResource::CiChecks)));
}
