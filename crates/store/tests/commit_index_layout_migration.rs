use redb::{Database, ReadableTableMetadata, TableDefinition, TableHandle};

const V13: u32 = 13;
const V14: u32 = 14;
const V15: u32 = 15;
const V16: u32 = 16;
const AGENT_STATS_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("agent_run_stats_cache_v2");
const OLD_AGENT_STATS_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("agent_run_stats_cache_v1");
const GUI_CACHE_FILE: &str = "cache-gui.redb";
const AFFECTED_TABLES: [&str; 7] = [
    "commit_index_v2",
    "commit_repo_index_meta_v2",
    "commit_index_bytes_v2",
    "commit_index_positions_v2",
    "commit_index_layout_v1",
    "commit_index_pin_layout_v1",
    "commit_index_pin_coverage_v1",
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
    write
        .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new(AFFECTED_TABLES[4]))
        .expect("old layout")
        .insert((b"repo".as_slice(), 0), b"old".as_slice())
        .expect("old layout row");
    write
        .open_table(TableDefinition::<(&[u8], &[u8]), &[u8]>::new(AFFECTED_TABLES[5]))
        .expect("pinned layout")
        .insert((b"repo".as_slice(), b"pin".as_slice()), b"old".as_slice())
        .expect("pinned layout row");
    write
        .open_table(TableDefinition::<(&[u8], &[u8]), u64>::new(AFFECTED_TABLES[6]))
        .expect("pinned coverage")
        .insert((b"repo".as_slice(), b"pin".as_slice()), 1)
        .expect("pinned coverage row");
    let seeded = write
        .list_tables()
        .expect("tables")
        .filter(|table| AFFECTED_TABLES.contains(&table.name()))
        .count();
    assert!(seeded >= 4);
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
    assert_eq!(store::SCHEMA_VERSION, V16);
    assert_eq!(version, V16);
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
    let pinned = read
        .open_table(TableDefinition::<(&[u8], &[u8]), &[u8]>::new("commit_index_pin_layout_v1"))
        .expect("pinned layout table");
    assert_eq!(pinned.len().expect("pinned layout rows"), 0);
}

fn affected_tables(db: &Database) -> usize {
    let write = db.begin_write().expect("write");
    let count = write
        .list_tables()
        .expect("tables")
        .filter(|table| AFFECTED_TABLES.contains(&table.name()))
        .count();
    write.commit().expect("commit");
    count
}

fn schema_version(db: &Database) -> u32 {
    db.begin_read()
        .expect("read")
        .open_table(store::META_TABLE)
        .expect("meta")
        .get(store::SCHEMA_VERSION_KEY)
        .expect("version")
        .expect("version row")
        .value()
}

#[test]
fn v13_gui_cache_reopened_after_adoption_is_migrated() {
    let root = tempfile::tempdir().expect("root");
    let sql = store::open_app_sql_store(root.path()).expect("sql");
    drop(store::open_gui_cache_store(root.path(), &sql).expect("first launch"));
    let path = root.path().join(GUI_CACHE_FILE);
    let db = Database::open(&path).expect("cache");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, V13)
        .expect("version");
    write
        .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new(AFFECTED_TABLES[0]))
        .expect("rows")
        .insert((b"repo".as_slice(), 0), b"old".as_slice())
        .expect("row");
    write.commit().expect("commit");
    assert_eq!(affected_tables(&db), 1);
    assert_eq!(schema_version(&db), V13);
    drop(db);

    let db = store::open_gui_cache_store(root.path(), &sql).expect("reopen");
    assert_eq!(schema_version(&db), V16);
    assert_eq!(affected_tables(&db), 0);
}

#[test]
fn v14_cache_migrates_to_rebuildable_agent_stats_table() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).expect("db");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, V14)
        .expect("version");
    write.commit().expect("commit");
    drop(db);

    let migrated = store::open_or_create(&path).expect("migrate");
    assert_eq!(schema_version(&migrated), V16);
    let read = migrated.begin_read().expect("read");
    let _table = read.open_table(AGENT_STATS_TABLE).expect("agent stats cache");
}

#[test]
fn v15_agent_stats_cache_is_dropped_without_losing_durable_data() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).expect("db");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, V15)
        .expect("version");
    write
        .open_table(OLD_AGENT_STATS_TABLE)
        .expect("old cache")
        .insert("/repository", b"old statistics".as_slice())
        .expect("old row");
    write
        .open_table(store::APP_SETTINGS_TABLE)
        .expect("durable")
        .insert("durable", b"preserved".as_slice())
        .expect("sentinel");
    write.commit().expect("commit");
    drop(db);

    let migrated = store::open_or_create(&path).expect("migrate");
    assert_eq!(schema_version(&migrated), V16);
    let read = migrated.begin_read().expect("read");
    let cache = read.open_table(AGENT_STATS_TABLE).expect("new cache");
    assert_eq!(cache.len().expect("cache rows"), 0);
    let durable = read.open_table(store::APP_SETTINGS_TABLE).expect("durable");
    assert_eq!(durable.get("durable").expect("sentinel").expect("value").value(), b"preserved");
    drop(cache);
    drop(durable);
    drop(read);
    let write = migrated.begin_write().expect("write");
    let tables = write.list_tables().expect("tables").collect::<Vec<_>>();
    let table_population = tables.len();
    assert!(table_population > 0);
    let old_count =
        tables.iter().filter(|table| table.name() == OLD_AGENT_STATS_TABLE.name()).count();
    assert_eq!(old_count, 0);
}

#[test]
fn pre_pin_v14_index_reports_zero_pinned_coverage() {
    let directory = tempfile::tempdir().expect("directory");
    let db = store::open_or_create(&directory.path().join("state.redb")).expect("db");
    store::begin_commit_index(&db, "repo", "snapshot").expect("begin");
    let write = db.begin_write().expect("write");
    let dropped = AFFECTED_TABLES[5..]
        .iter()
        .map(|name| {
            write
                .delete_table(TableDefinition::<(&[u8], &[u8]), &[u8]>::new(name))
                .expect("drop pin table")
        })
        .filter(|existed| *existed)
        .count();
    assert_eq!(dropped, AFFECTED_TABLES[5..].len());
    write.commit().expect("commit");
    assert_eq!(affected_tables(&db), AFFECTED_TABLES.len() - dropped);
    store::begin_commit_index(&db, "repo", "snapshot").expect("resume");
    let pin = "a".repeat(40);
    let coverage =
        store::get_pinned_layout_coverage(&db, "repo", "snapshot", &pin).expect("coverage");
    assert_eq!(coverage, 0);
}
