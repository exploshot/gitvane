use std::collections::{BTreeMap, HashSet};

use gitvane_core::snapshot_quota::{SnapshotFootprint, enforce_with_budget, plan_eviction};
use shared_errors::Error;
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotManifest};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord, RecordId,
    StoredDeployment, StoredProviderKind,
};

const ORIGIN: &str = "https://github.com";
const CREDENTIAL: &str = "keychain:github.com/reviewer";
const LOGIN: &str = "reviewer";
const REPOSITORY_PATH: &str = "reviewer/repository";

const REPOSITORY: &str = "repository";
const HOST: &str = "github.com";
const REMOTE_ID: &str = "42";
const SNAPSHOT_BYTES: u64 = 100;
const PINNED_NUMBER: u64 = 1;
const OPEN_NUMBER: u64 = 2;
const OLDEST_NUMBER: u64 = 3;
const NEWER_NUMBER: u64 = 4;

fn key(number: u64) -> PullRequestSnapshotKey {
    PullRequestSnapshotKey { provider_repository_id: REPOSITORY.to_owned(), number }
}

fn footprint(number: u64, pinned: bool, opened_at: i64) -> SnapshotFootprint {
    SnapshotFootprint {
        key: key(number),
        repository: git_engine::ManagedReviewKey::parse(HOST, REMOTE_ID).expect("key"),
        pinned,
        opened_at,
        body_bytes: SNAPSHOT_BYTES,
    }
}

#[test]
fn eviction_skips_pinned_and_open_drops_oldest() {
    let footprints = [
        footprint(PINNED_NUMBER, true, 1),
        footprint(OPEN_NUMBER, false, 1),
        footprint(OLDEST_NUMBER, false, 2),
        footprint(NEWER_NUMBER, false, 3),
    ];
    let open = HashSet::from([key(OPEN_NUMBER)]);
    let none = BTreeMap::new();
    let total = SNAPSHOT_BYTES * footprints.len() as u64;

    let one = plan_eviction(&footprints, &none, &open, total - 1).expect("plan");
    assert_eq!(one.snapshots, vec![key(OLDEST_NUMBER)]);
    assert_eq!(one.remaining_bytes, total - SNAPSHOT_BYTES);

    let two = plan_eviction(&footprints, &none, &open, total - SNAPSHOT_BYTES * 2).expect("plan");
    assert_eq!(two.snapshots, vec![key(OLDEST_NUMBER), key(NEWER_NUMBER)]);

    let unreachable = plan_eviction(&footprints, &none, &open, SNAPSHOT_BYTES).expect("plan");
    assert!(unreachable.remaining_bytes > SNAPSHOT_BYTES);

    assert!(matches!(
        plan_eviction(&footprints, &none, &open, SNAPSHOT_BYTES - 1),
        Err(Error::SnapshotBudgetExceeded { used_bytes: SNAPSHOT_BYTES, .. })
    ));
}

async fn seed_snapshots(sql: &store::SqlStore, entries: [(u64, bool, i64); 4]) -> String {
    let account_id = RecordId::generate().expect("account id");
    sql.upsert_provider_account(ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse(HOST).expect("provider host"),
        origin: providers::transport::origin::InstanceOrigin::parse(ORIGIN)
            .expect("provider origin")
            .canonical(),
        remote_account_id: LOGIN.to_owned(),
        credential_reference: CredentialReference::parse(CREDENTIAL).expect("credential"),
        login: Some(LOGIN.to_owned()),
    })
    .await
    .expect("account stored");
    let repository_id = RecordId::generate().expect("repository id");
    sql.upsert_provider_repository(ProviderRepositoryRecord {
        id: repository_id.clone(),
        provider_account_id: account_id.clone(),
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: REPOSITORY.to_owned(),
        full_path: REPOSITORY_PATH.to_owned(),
    })
    .await
    .expect("repository stored");
    for (number, pinned, opened_at) in entries {
        sql.cache_pull_request_snapshot(PullRequestSnapshotManifest {
            key: PullRequestSnapshotKey {
                provider_repository_id: repository_id.as_str().to_owned(),
                number,
            },
            provider_account_id: account_id.as_str().to_owned(),
            head_oid: "a".repeat(40),
            base_oid: None,
            pinned_at: opened_at,
            resources: Vec::new(),
            pinned,
            opened_at,
        })
        .await
        .expect("snapshot stored");
    }
    repository_id.as_str().to_owned()
}

async fn cached(sql: &store::SqlStore, repository: &str, number: u64) -> bool {
    sql.read_pull_request_snapshot(PullRequestSnapshotKey {
        provider_repository_id: repository.to_owned(),
        number,
    })
    .await
    .expect("read")
    .is_some()
}

#[tokio::test]
async fn enforcement_deletes_the_oldest_unprotected_snapshot_from_the_store() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let repository = seed_snapshots(
        &sql,
        [
            (PINNED_NUMBER, true, 1),
            (OPEN_NUMBER, false, 1),
            (OLDEST_NUMBER, false, 2),
            (NEWER_NUMBER, false, 3),
        ],
    )
    .await;
    let mut bytes = 0;
    for number in [PINNED_NUMBER, OPEN_NUMBER, OLDEST_NUMBER, NEWER_NUMBER] {
        bytes += sql
            .pull_request_snapshot_body_bytes(PullRequestSnapshotKey {
                provider_repository_id: repository.clone(),
                number,
            })
            .await
            .expect("bytes");
    }
    let population = bytes / 4;
    assert!(population > 0);
    let open = HashSet::from([PullRequestSnapshotKey {
        provider_repository_id: repository.clone(),
        number: OPEN_NUMBER,
    }]);

    let evicted =
        enforce_with_budget(&sql, directory.path(), &open, bytes - 1).await.expect("enforce");

    assert_eq!(evicted.snapshots.len(), 1);
    assert!(!cached(&sql, &repository, OLDEST_NUMBER).await);
    for survivor in [PINNED_NUMBER, OPEN_NUMBER, NEWER_NUMBER] {
        assert!(cached(&sql, &repository, survivor).await);
    }
    assert!(matches!(
        enforce_with_budget(&sql, directory.path(), &open, population - 1).await,
        Err(Error::SnapshotBudgetExceeded { .. })
    ));
    assert!(cached(&sql, &repository, OPEN_NUMBER).await);
}

fn snapshot_key(repository: &str, number: u64) -> PullRequestSnapshotKey {
    PullRequestSnapshotKey { provider_repository_id: repository.to_owned(), number }
}

#[tokio::test]
async fn eviction_skips_a_snapshot_pinned_after_planning_and_tolerates_a_removed_one() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let repository = seed_snapshots(
        &sql,
        [
            (PINNED_NUMBER, false, 1),
            (OPEN_NUMBER, false, 1),
            (OLDEST_NUMBER, false, 2),
            (NEWER_NUMBER, false, 3),
        ],
    )
    .await;
    let planned_opened_at = 1;
    sql.set_pull_request_snapshot_pinned(snapshot_key(&repository, PINNED_NUMBER), true)
        .await
        .expect("pin after planning");

    let protected = sql
        .evict_pull_request_snapshot(snapshot_key(&repository, PINNED_NUMBER), planned_opened_at)
        .await
        .expect("evict pinned");
    let evicted = sql
        .evict_pull_request_snapshot(snapshot_key(&repository, OPEN_NUMBER), planned_opened_at)
        .await
        .expect("evict");
    let repeated = sql
        .evict_pull_request_snapshot(snapshot_key(&repository, OPEN_NUMBER), planned_opened_at)
        .await
        .expect("evict twice");

    assert_eq!(protected, store::SnapshotEvictionOutcome::Protected);
    assert_eq!(evicted, store::SnapshotEvictionOutcome::Evicted);
    assert_eq!(repeated, store::SnapshotEvictionOutcome::AlreadyEvicted);
    assert!(cached(&sql, &repository, PINNED_NUMBER).await);
    assert!(!cached(&sql, &repository, OPEN_NUMBER).await);
}
