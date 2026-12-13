use std::collections::{BTreeMap, HashSet};

use gitvane_core::snapshot_quota::{SnapshotFootprint, plan_eviction};
use shared_errors::Error;
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;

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
    assert!(two.snapshots.len() >= 2);

    let unreachable = plan_eviction(&footprints, &none, &open, SNAPSHOT_BYTES).expect("plan");
    assert!(unreachable.remaining_bytes > SNAPSHOT_BYTES);

    assert!(matches!(
        plan_eviction(&footprints, &none, &open, SNAPSHOT_BYTES - 1),
        Err(Error::SnapshotBudgetExceeded { used_bytes: SNAPSHOT_BYTES, .. })
    ));
}
