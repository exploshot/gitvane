use shared_errors::Error;

const BLOB_OID: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_BLOB_OID: &str = "89abcdef0123456789abcdef0123456789abcdef";
const CHUNKER_VERSION: u32 = 1;
const REPOSITORY: &str = "repository-a";
const SHARD_BYTES: usize = store::CODE_INDEX_SHARD_MAX_BYTES;
const OVERFILL_SHARDS: usize = 300;

fn shard(fill: u8, bytes: usize) -> Vec<u8> {
    vec![fill; bytes]
}

#[test]
fn a_missing_shard_is_a_miss_and_a_stored_shard_round_trips() {
    let database = store::open_in_memory().unwrap();
    assert_eq!(store::get_code_symbols(&database, BLOB_OID, CHUNKER_VERSION).unwrap(), None);
    store::put_code_symbols(&database, BLOB_OID, CHUNKER_VERSION, b"symbols").unwrap();
    assert_eq!(
        store::get_code_symbols(&database, BLOB_OID, CHUNKER_VERSION).unwrap(),
        Some(b"symbols".to_vec())
    );
    assert_eq!(store::get_code_symbols(&database, BLOB_OID, CHUNKER_VERSION + 1).unwrap(), None);
    assert_eq!(store::get_code_symbols(&database, OTHER_BLOB_OID, CHUNKER_VERSION).unwrap(), None);
    store::put_code_postings(&database, REPOSITORY, "token", b"postings").unwrap();
    assert_eq!(
        store::get_code_postings(&database, REPOSITORY, "token").unwrap(),
        Some(b"postings".to_vec())
    );
    assert_eq!(store::get_code_postings(&database, "repository-b", "token").unwrap(), None);
    assert!(store::get_code_symbols(&database, "not-hex", CHUNKER_VERSION).is_err());
}

#[test]
fn an_oversized_shard_is_rejected_with_a_typed_store_error() {
    let database = store::open_in_memory().unwrap();
    let oversized = shard(7, SHARD_BYTES + 1);
    let error =
        store::put_code_symbols(&database, BLOB_OID, CHUNKER_VERSION, &oversized).unwrap_err();
    assert!(matches!(error, Error::Store { operation: "shard_oversized", .. }));
    assert_eq!(store::get_code_symbols(&database, BLOB_OID, CHUNKER_VERSION).unwrap(), None);
}

#[test]
fn postings_past_the_namespace_budget_evict_the_least_recently_queried_shards() {
    let database = store::open_in_memory().unwrap();
    let tokens: Vec<String> = (0..OVERFILL_SHARDS).map(|index| format!("token-{index}")).collect();
    let full = shard(1, SHARD_BYTES);
    for (index, token) in tokens.iter().enumerate() {
        store::put_code_postings(&database, REPOSITORY, token, &full).unwrap();
        if index == 0 {
            continue;
        }
        store::get_code_postings(&database, REPOSITORY, &tokens[0]).unwrap();
    }
    let survivors: Vec<&String> = tokens
        .iter()
        .filter(|token| store::get_code_postings(&database, REPOSITORY, token).unwrap().is_some())
        .collect();
    let retained_bytes = survivors.len() as u64 * SHARD_BYTES as u64;
    assert!(!survivors.is_empty());
    assert!(survivors.len() < OVERFILL_SHARDS);
    assert!(retained_bytes <= store::CODE_INDEX_NAMESPACE_BUDGET_BYTES);
    assert!(survivors.contains(&&tokens[0]));
    assert!(!survivors.contains(&&tokens[1]));
    assert!(survivors.contains(&&tokens[OVERFILL_SHARDS - 1]));
}

#[test]
fn a_cache_stored_at_the_previous_schema_version_is_rebuilt_without_its_shards() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache-gui.redb");
    let database = store::open_gui_cache_store(root.path()).unwrap();
    store::put_code_symbols(&database, BLOB_OID, CHUNKER_VERSION, b"symbols").unwrap();
    drop(database);
    {
        let database = redb::Database::open(&cache).unwrap();
        let write = database.begin_write().unwrap();
        write
            .open_table(store::META_TABLE)
            .unwrap()
            .insert(store::SCHEMA_VERSION_KEY, store::SCHEMA_VERSION - 1)
            .unwrap();
        write.commit().unwrap();
    }
    let rebuilt = store::open_gui_cache_store(root.path()).unwrap();
    assert_eq!(store::get_code_symbols(&rebuilt, BLOB_OID, CHUNKER_VERSION).unwrap(), None);
}
