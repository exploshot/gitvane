use shared_types::repository_insights::{OwnershipGapDirectory, OwnershipGapFile, OwnershipGaps};

const SINCE: i64 = 1_700_000_000;
const KEY: &[u8] = b"ownership-gaps-fixture";

fn fixture() -> OwnershipGaps {
    OwnershipGaps::Available {
        since: SINCE,
        codeowners_path: Some("CODEOWNERS".to_owned()),
        files: vec![OwnershipGapFile {
            path: "src/uncovered.rs".to_owned(),
            commit_count: 2,
            insertions: 12,
            deletions: 1,
        }],
        directories: vec![OwnershipGapDirectory {
            path: "src/".to_owned(),
            uncovered_hotspot_files: 1,
        }],
    }
}

#[test]
fn ownership_gap_cache_round_trips_a_repository_scoped_result() {
    let database = store::open_in_memory().expect("cache opened");
    assert!(store::get_ownership_gaps(&database, KEY).expect("cache read").is_none());
    let result = fixture();
    store::put_ownership_gaps(&database, "repository-a", KEY, &result).expect("cache write");
    let loaded = store::get_ownership_gaps(&database, KEY).expect("cache read");
    assert_eq!(loaded, Some(result));
}

#[test]
fn schema_fourteen_upgrades_to_rebuildable_ownership_gap_cache() {
    let directory = tempfile::tempdir().expect("temporary cache directory");
    let path = directory.path().join("cache.redb");
    let database = store::open_for_durable_migration(&path).expect("legacy cache opened");
    let transaction = database.begin_write().expect("write transaction");
    transaction
        .open_table(store::META_TABLE)
        .expect("metadata table")
        .insert(store::SCHEMA_VERSION_KEY, 14)
        .expect("legacy version");
    transaction.commit().expect("legacy cache committed");
    drop(database);
    let upgraded = store::open_or_create(&path).expect("cache upgraded");
    let result = fixture();
    store::put_ownership_gaps(&upgraded, "repository-a", KEY, &result).expect("cache write");
    assert_eq!(store::get_ownership_gaps(&upgraded, KEY).expect("cache read"), Some(result));
}
