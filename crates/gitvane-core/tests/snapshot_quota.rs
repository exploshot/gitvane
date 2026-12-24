#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use std::collections::{BTreeMap, HashSet};

use gitvane_core::snapshot_quota::{
    SnapshotFootprint, apply_eviction, enforce_with_budget, evict_snapshot, plan_eviction,
};
use shared_errors::Error;
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotManifest};
use std::sync::Arc;
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord, RecordId,
    StoredDeployment, StoredProviderKind,
};
use workspace_runtime::open_reviews::{OpenReviewEnforcer, OpenReviews};
use workspace_runtime::pull_request_snapshot::SnapshotFuture;
use workspace_runtime::pull_request_sync_coordinator::SnapshotBudgetEnforcer;

const ORIGIN: &str = "https://github.com";
const CREDENTIAL: &str = "keychain:github.com/reviewer";
const LOGIN: &str = "reviewer";
const REPOSITORY_PATH: &str = "reviewer/repository";

const REPOSITORY: &str = "repository";
const HOST: &str = "github.com";
const REMOTE_ID: &str = "42";
const SNAPSHOT_BYTES: u64 = 100;
const FIRST_NUMBER: u64 = 1;
const OPEN_NUMBER: u64 = 2;
const OLDEST_NUMBER: u64 = 3;
const NEWER_NUMBER: u64 = 4;
const SANDBOX_ROOT: &str = "review-sandboxes-v1";
const SANDBOX_MODE: u32 = 0o700;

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
        footprint(FIRST_NUMBER, true, 1),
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
    sql.seed_provider_repository(ProviderRepositoryRecord {
        id: repository_id.clone(),
        provider_account_id: account_id.clone(),
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: REPOSITORY.to_owned(),
        full_path: REPOSITORY_PATH.to_owned(),
    })
    .await
    .expect("repository stored");
    for (number, pinned, opened_at) in entries {
        let key = PullRequestSnapshotKey {
            provider_repository_id: repository_id.as_str().to_owned(),
            number,
        };
        sql.cache_pull_request_snapshot(PullRequestSnapshotManifest {
            key: key.clone(),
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
        if pinned {
            sql.set_pull_request_snapshot_pinned(key, true).await.expect("snapshot pinned");
        }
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
async fn pinned_review_keys_use_the_saved_web_origin_port() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    seed_snapshots(
        &sql,
        [
            (FIRST_NUMBER, true, 1),
            (OPEN_NUMBER, false, 2),
            (OLDEST_NUMBER, false, 3),
            (NEWER_NUMBER, false, 4),
        ],
    )
    .await;
    let manifests = sql.list_all_pull_request_snapshots().await.expect("manifests");
    assert_eq!(manifests.len(), 4);
    let mut account = sql
        .find_provider_account(
            RecordId::parse(&manifests[0].provider_account_id).expect("account id"),
        )
        .await
        .expect("account read")
        .expect("account");
    for (origin, host) in [
        ("https://github.com", "github.com"),
        ("https://github.com:443", "github.com"),
        ("https://github.com:8443", "github.com_8443"),
        ("https://github.com:9443", "github.com_9443"),
    ] {
        account.origin = providers::transport::origin::InstanceOrigin::parse(origin)
            .expect("web origin")
            .canonical();
        sql.upsert_provider_account(account.clone()).await.expect("account updated");
        let keys =
            gitvane_core::snapshot_quota::pinned_review_keys(&sql).await.expect("pinned keys");
        assert_eq!(keys.len(), 1);
        assert_eq!(keys.first().expect("pinned key").host(), host);
        assert_eq!(keys.first().expect("pinned key").remote_id(), REMOTE_ID);
    }
}

fn snapshot_key(repository: &str, number: u64) -> PullRequestSnapshotKey {
    PullRequestSnapshotKey { provider_repository_id: repository.to_owned(), number }
}

fn create_sandbox(app_data_dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    let sandbox = app_data_dir.join(SANDBOX_ROOT).join(HOST).join(REMOTE_ID);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(SANDBOX_MODE)
        .create(&sandbox)
        .expect("sandbox directory");
    sandbox
}

async fn footprints_of(sql: &store::SqlStore) -> Vec<SnapshotFootprint> {
    sql.list_all_pull_request_snapshots()
        .await
        .expect("manifests")
        .into_iter()
        .map(|manifest| SnapshotFootprint {
            body_bytes: SNAPSHOT_BYTES,
            repository: git_engine::ManagedReviewKey::parse(HOST, REMOTE_ID).expect("key"),
            pinned: manifest.pinned,
            opened_at: manifest.opened_at,
            key: manifest.key,
        })
        .collect()
}

#[tokio::test]
async fn sandbox_survives_a_snapshot_pinned_after_planning_and_goes_with_an_evicted_one() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let repository = seed_snapshots(
        &sql,
        [
            (FIRST_NUMBER, false, 1),
            (OPEN_NUMBER, false, 2),
            (OLDEST_NUMBER, false, 3),
            (NEWER_NUMBER, false, 4),
        ],
    )
    .await;
    let sandbox = create_sandbox(directory.path());
    let footprints = footprints_of(&sql).await;
    assert_eq!(footprints.len(), 4);
    let sandboxes = BTreeMap::from([(footprints[0].repository.clone(), SNAPSHOT_BYTES)]);
    let planned = plan_eviction(&footprints, &sandboxes, &HashSet::new(), 0).expect("plan");
    assert_eq!(planned.snapshots.len(), 4);
    assert_eq!(planned.repositories.len(), 1);

    sql.set_pull_request_snapshot_pinned(snapshot_key(&repository, NEWER_NUMBER), true)
        .await
        .expect("pin after planning");
    let applied =
        apply_eviction(&sql, directory.path(), &footprints, &sandboxes, planned, SNAPSHOT_BYTES)
            .await
            .expect("apply");

    assert!(sandbox.is_dir());
    assert!(applied.repositories.is_empty());
    assert_eq!(applied.snapshots.len(), 3);
    assert!(cached(&sql, &repository, NEWER_NUMBER).await);

    sql.set_pull_request_snapshot_pinned(snapshot_key(&repository, NEWER_NUMBER), false)
        .await
        .expect("unpin");
    let remaining = footprints_of(&sql).await;
    assert_eq!(remaining.len(), 1);
    let planned = plan_eviction(&remaining, &sandboxes, &HashSet::new(), 0).expect("plan");
    let applied =
        apply_eviction(&sql, directory.path(), &remaining, &sandboxes, planned, SNAPSHOT_BYTES)
            .await
            .expect("apply");

    assert!(!sandbox.exists());
    assert_eq!(applied.repositories.len(), 1);
    assert!(!cached(&sql, &repository, NEWER_NUMBER).await);
}

struct BudgetedEnforcer {
    store: Arc<store::SqlStore>,
    app_data_dir: std::path::PathBuf,
    budget_bytes: u64,
}

impl SnapshotBudgetEnforcer for BudgetedEnforcer {
    fn enforce(&self, open: HashSet<PullRequestSnapshotKey>) -> SnapshotFuture<'_, ()> {
        Box::pin(async move {
            enforce_with_budget(&self.store, &self.app_data_dir, &open, self.budget_bytes)
                .await
                .map(|_| ())
        })
    }
}

async fn seeded_budget(sql: &store::SqlStore, entries: [(u64, bool, i64); 4]) -> (String, u64) {
    let repository = seed_snapshots(sql, entries).await;
    let mut bytes = 0;
    for (number, _, _) in entries {
        bytes += sql
            .pull_request_snapshot_body_bytes(snapshot_key(&repository, number))
            .await
            .expect("bytes");
    }
    assert!(bytes > 0);
    (repository, bytes)
}

#[tokio::test]
async fn a_key_being_synced_survives_concurrent_enforcement_until_its_guard_drops() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("fixture store"));
    let (repository, bytes) = seeded_budget(
        &sql,
        [
            (FIRST_NUMBER, true, 3),
            (OPEN_NUMBER, false, 1),
            (OLDEST_NUMBER, false, 2),
            (NEWER_NUMBER, false, 4),
        ],
    )
    .await;
    let open_reviews = Arc::new(OpenReviews::default());
    let enforcer = OpenReviewEnforcer {
        inner: BudgetedEnforcer {
            store: Arc::clone(&sql),
            app_data_dir: directory.path().to_path_buf(),
            budget_bytes: bytes - 1,
        },
        open_reviews: Arc::clone(&open_reviews),
    };
    let syncing = open_reviews.hold([snapshot_key(&repository, OPEN_NUMBER)]).expect("hold");
    assert_eq!(open_reviews.keys().expect("keys").len(), 1);

    enforcer.enforce(HashSet::new()).await.expect("enforce while syncing");
    assert!(cached(&sql, &repository, OPEN_NUMBER).await);
    assert!(!cached(&sql, &repository, OLDEST_NUMBER).await);

    drop(syncing);
    assert!(open_reviews.keys().expect("keys").is_empty());
    let enforcer = OpenReviewEnforcer {
        inner: BudgetedEnforcer {
            store: Arc::clone(&sql),
            app_data_dir: directory.path().to_path_buf(),
            budget_bytes: bytes - bytes / 2,
        },
        open_reviews,
    };
    enforcer.enforce(HashSet::new()).await.expect("enforce after release");
    assert!(!cached(&sql, &repository, OPEN_NUMBER).await);
    assert!(cached(&sql, &repository, FIRST_NUMBER).await);
}

#[tokio::test]
async fn explicit_eviction_refuses_an_open_or_syncing_snapshot_and_allows_it_after_release() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("fixture store"));
    let (repository, _) = seeded_budget(
        &sql,
        [
            (FIRST_NUMBER, true, 3),
            (OPEN_NUMBER, false, 1),
            (OLDEST_NUMBER, false, 2),
            (NEWER_NUMBER, false, 4),
        ],
    )
    .await;
    let open_reviews = Arc::new(OpenReviews::default());
    let key = snapshot_key(&repository, OPEN_NUMBER);
    let syncing = open_reviews.hold([key.clone()]).expect("hold");
    let open = open_reviews.keys().expect("keys");
    assert_eq!(open.len(), 1);

    let refused = evict_snapshot(&sql, directory.path(), key.clone(), &open).await;
    assert!(matches!(refused, Err(Error::SnapshotOpen { number: OPEN_NUMBER })));
    assert!(cached(&sql, &repository, OPEN_NUMBER).await);

    drop(syncing);
    let open = open_reviews.keys().expect("keys");
    assert!(open.is_empty());
    evict_snapshot(&sql, directory.path(), key, &open).await.expect("evict");
    assert!(!cached(&sql, &repository, OPEN_NUMBER).await);
}
