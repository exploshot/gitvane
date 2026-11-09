use redb::{Database, TableHandle};

const CURRENT_SCHEMA_VERSION: u32 = 25;
const REMOVED_FILE_CACHE_TABLE: &str = "file_inspection_cache_v1";
const MIN_CACHE_TABLES: usize = 2;

fn assert_no_file_cache_table(database: &Database) {
    let write = database.begin_write().unwrap();
    let tables =
        write.list_tables().unwrap().map(|table| table.name().to_owned()).collect::<Vec<_>>();
    assert!(tables.len() >= MIN_CACHE_TABLES);
    assert!(!tables.iter().any(|name| name == REMOVED_FILE_CACHE_TABLE));
}

#[test]
fn file_inspection_uses_v14_without_a_new_redb_table() {
    let database = store::open_in_memory().unwrap();
    assert_eq!(store::SCHEMA_VERSION, CURRENT_SCHEMA_VERSION);
    assert_no_file_cache_table(&database);
}
