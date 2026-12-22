use redb::{ReadableDatabase, TableDefinition};

#[test]
fn missing_current_pin_tables_report_zero_coverage_after_resume() {
    let directory = tempfile::tempdir().expect("directory");
    let db = store::open_or_create(&directory.path().join("state.redb")).expect("db");
    store::begin_commit_index(&db, "repo", "snapshot").expect("begin");
    let write = db.begin_write().expect("write");
    let layout_dropped = write
        .delete_table(TableDefinition::<(&[u8], &[u8]), &[u8]>::new("commit_index_pin_layout_v2"))
        .expect("drop pin layout");
    let coverage_dropped = write
        .delete_table(TableDefinition::<(&[u8], &[u8]), u64>::new("commit_index_pin_coverage_v2"))
        .expect("drop pin coverage");
    // see NGG-1934
    assert!(layout_dropped && coverage_dropped);
    write.commit().expect("commit");
    let pin = "a".repeat(40);
    assert_eq!(
        store::get_pinned_layout_coverage(&db, "repo", "snapshot", &pin).expect("missing coverage"),
        0
    );
    store::begin_commit_index(&db, "repo", "snapshot").expect("resume");
    let read = db.begin_read().expect("read resumed tables");
    let _layout = read
        .open_table(TableDefinition::<(&[u8], &[u8]), &[u8]>::new("commit_index_pin_layout_v2"))
        .expect("resumed pin layout table");
    let _coverage = read
        .open_table(TableDefinition::<(&[u8], &[u8]), u64>::new("commit_index_pin_coverage_v2"))
        .expect("resumed pin coverage table");
    let coverage =
        store::get_pinned_layout_coverage(&db, "repo", "snapshot", &pin).expect("coverage");
    assert_eq!(coverage, 0);
}
