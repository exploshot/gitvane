use redb::{Database, ReadableTable, ReadableTableMetadata, TableDefinition, TableHandle};

const V13: u32 = 13;
const V14: u32 = 14;
const AFFECTED_TABLES: [&str; 4] = [
    "commit_index_v2",
    "commit_repo_index_meta_v2",
    "commit_index_bytes_v2",
    "commit_index_positions_v2",
];

#[test]
fn v13_commit_index_cache_is_explicitly_dropped_and_rebuilt() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).expect("db");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, V13)
        .expect("version");
    write
        .open_table(store::APP_SETTINGS_TABLE)
        .expect("durable")
        .insert("durable", b"preserved".as_slice())
        .expect("sentinel");
    write
        .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new(AFFECTED_TABLES[0]))
        .expect("rows")
        .insert((b"repo".as_slice(), 0), b"old".as_slice())
        .expect("row");
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(AFFECTED_TABLES[1]))
        .expect("index meta")
        .insert(b"repo".as_slice(), b"old".as_slice())
        .expect("meta row");
    write
        .open_table(TableDefinition::<&[u8], u64>::new(AFFECTED_TABLES[2]))
        .expect("bytes")
        .insert(b"repo".as_slice(), 3)
        .expect("byte row");
    write
        .open_table(TableDefinition::<(&[u8], &str), u64>::new(AFFECTED_TABLES[3]))
        .expect("positions")
        .insert((b"repo".as_slice(), "sha"), 0)
        .expect("position");
    let seeded = write
        .list_tables()
        .expect("tables")
        .filter(|table| AFFECTED_TABLES.contains(&table.name()))
        .count();
    assert!(seeded >= 3);
    assert_eq!(seeded, AFFECTED_TABLES.len());
    write.commit().expect("commit");
    drop(db);

    let db = store::open_or_create(&path).expect("migrate");
    let read = db.begin_read().expect("read");
    let version = read
        .open_table(store::META_TABLE)
        .expect("meta")
        .get(store::SCHEMA_VERSION_KEY)
        .expect("version")
        .expect("version row")
        .value();
    assert_eq!(store::SCHEMA_VERSION, V14);
    assert_eq!(version, V14);
    let durable = read.open_table(store::APP_SETTINGS_TABLE).expect("durable");
    assert_eq!(durable.get("durable").expect("sentinel").expect("retained").value(), b"preserved");
    drop(durable);
    drop(read);
    let write = db.begin_write().expect("write");
    let remaining = write
        .list_tables()
        .expect("tables")
        .filter(|table| AFFECTED_TABLES.contains(&table.name()))
        .count();
    assert_eq!(remaining, 0);
    write.commit().expect("commit");
    store::begin_commit_index(&db, "repo", "new").expect("rebuild");
    let read = db.begin_read().expect("read");
    let rebuilt = read
        .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_layout_v1"))
        .expect("layout table");
    assert_eq!(rebuilt.len().expect("layout rows"), 0);
}
