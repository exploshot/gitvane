const BLOB_OID: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_BLOB_OID: &str = "89abcdef0123456789abcdef0123456789abcdef";
const CHUNKER_VERSION: u32 = 1;
const REPOSITORY: &str = "repository-a";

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
