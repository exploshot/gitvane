use redb::ReadableDatabase;
use redb::{ReadableTable, ReadableTableMetadata, TableDefinition};

const PREVIOUS_COUPLING_CACHE_VERSION: u8 = 1;

#[test]
fn previous_coupling_cache_version_is_rebuilt() {
    let db = store::open_in_memory().expect("database");
    let snapshot = shared_types::repository_insights::CouplingSnapshot {
        head: "head".to_owned(),
        commits: vec![shared_types::repository_insights::CouplingCommit {
            oid: "head".to_owned(),
            files: vec!["a.txt".to_owned()],
        }],
    };
    store::put_coupling_snapshot(&db, "repo", &snapshot).expect("current snapshot");
    let (key, mut bytes) = {
        let read = db.begin_read().expect("read");
        let table = read
            .open_table(TableDefinition::<&[u8], &[u8]>::new("coupling_cache_v1"))
            .expect("coupling table");
        assert_eq!(table.len().expect("cache population"), 1);
        let (key, value) = table.iter().expect("entries").next().expect("entry").expect("row");
        (key.value().to_vec(), value.value().to_vec())
    };
    bytes[0] = PREVIOUS_COUPLING_CACHE_VERSION;
    let write = db.begin_write().expect("write");
    {
        let mut table = write
            .open_table(TableDefinition::<&[u8], &[u8]>::new("coupling_cache_v1"))
            .expect("coupling table");
        table.insert(key.as_slice(), bytes.as_slice()).expect("old snapshot");
    }
    write.commit().expect("commit");
    assert_eq!(store::get_coupling_snapshot(&db, "repo").expect("read old snapshot"), None);
    store::put_coupling_snapshot(&db, "repo", &snapshot).expect("rebuild snapshot");
    assert_eq!(store::get_coupling_snapshot(&db, "repo").expect("read rebuilt"), Some(snapshot));
}

#[test]
fn large_coupling_snapshot_is_cached() {
    const COMMITS: usize = 500;
    const FILES_PER_COMMIT: usize = 64;
    const PATH_BYTES: usize = 200;

    let db = store::open_in_memory().expect("database");
    let snapshot = shared_types::repository_insights::CouplingSnapshot {
        head: "head".to_owned(),
        commits: (0..COMMITS)
            .map(|commit| shared_types::repository_insights::CouplingCommit {
                oid: format!("commit-{commit}"),
                files: (0..FILES_PER_COMMIT)
                    .map(|file| {
                        let prefix = format!("src/{commit}/{file}/");
                        format!("{prefix}{}", "a".repeat(PATH_BYTES - prefix.len()))
                    })
                    .collect(),
            })
            .collect(),
    };
    let commit_population = snapshot.commits.len();
    assert!(commit_population > 0);
    assert_eq!(commit_population, COMMITS);
    let path_population: usize = snapshot.commits.iter().map(|commit| commit.files.len()).sum();
    assert!(path_population > 0);
    assert_eq!(path_population, COMMITS * FILES_PER_COMMIT);
    let serialized_size = serde_json::to_vec(&snapshot).expect("serialize snapshot").len();
    assert!(serialized_size > store::COUPLING_CACHE_MAX_BYTES);

    let outcome = store::put_coupling_snapshot(&db, "large-repo", &snapshot)
        .expect("skip oversized snapshot");
    assert_eq!(outcome, store::CouplingSnapshotCacheWrite::SkippedOversize);
    assert_eq!(store::get_coupling_snapshot(&db, "large-repo").expect("read large snapshot"), None);
}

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
