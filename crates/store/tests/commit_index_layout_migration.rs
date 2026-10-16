use redb::{Database, ReadableTable, ReadableTableMetadata, TableDefinition, TableHandle};

const V13: u32 = 13;
const CURRENT_SCHEMA_VERSION: u32 = 25;
const V22: u32 = 22;
const V23: u32 = 23;
const V20: u32 = 20;
const V21: u32 = 21;
const V14: u32 = 14;
const V15: u32 = 15;
const V16: u32 = 16;
const V19: u32 = 19;
const AGENT_STATS_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("agent_run_stats_cache_v2");
const ACTIVITY_META_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("repository_activity_meta_v1");
const ACTIVITY_COMMITS_TABLE: TableDefinition<(&[u8], &[u8]), &[u8]> =
    TableDefinition::new("repository_activity_commits_v1");
const ACTIVITY_DAYS_TABLE: TableDefinition<(&[u8], u64), &[u8]> =
    TableDefinition::new("repository_activity_days_v1");
const ACTIVITY_LINE_META_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("repository_activity_line_meta_v1");
const ACTIVITY_LINE_STATS_TABLE: TableDefinition<(&[u8], &str), &[u8]> =
    TableDefinition::new("repository_activity_line_stats_v1");
const ROW_ORIGIN_TABLE: TableDefinition<&[u8], u64> =
    TableDefinition::new("commit_index_row_origin_v1");
const ROW_ORDER_TABLE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("commit_index_row_order_v1");
const ACTIVITY_RANK_TABLE: TableDefinition<(&[u8], &[u8]), &[u8]> =
    TableDefinition::new("repository_activity_rank_v1");
const BRANCH_HEALTH_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("branch_health_cache_v1");
const COUPLING_CACHE_ENTRY_LIMIT: usize = 32;
const PREVIOUS_COUPLING_CACHE_VERSION: u8 = 1;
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
fn v24_rebuilds_activity_and_migrates_row_order_without_rebuilding_history() {
    use shared_types::repository_insights::ActivityCommit;
    use shared_types::{CommitNode, GraphLayoutRow, Signature};

    const V24: u32 = 24;
    const COMMIT_COUNT: usize = 2;
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = store::open_or_create(&path).expect("store");
    let nodes = (1..=COMMIT_COUNT)
        .map(|index| {
            let signature = Signature {
                name: "Author".into(),
                email: "author@example.test".into(),
                timestamp: index as i64,
                offset_minutes: 0,
            };
            CommitNode {
                sha: format!("{index:040x}"),
                parents: Vec::new(),
                author: signature.clone(),
                committer: signature,
                summary: format!("commit {index}"),
                body: None,
            }
        })
        .collect::<Vec<_>>();
    let layouts = nodes
        .iter()
        .enumerate()
        .map(|(row, node)| GraphLayoutRow {
            sha: node.sha.clone(),
            row,
            lane: 0,
            edges: Vec::new(),
        })
        .collect::<Vec<_>>();
    store::begin_commit_index(&db, "repo", "before").expect("begin history");
    store::append_indexed_commits(&db, "repo", "before", 0, &nodes, &layouts, &[])
        .expect("append history");
    store::finish_commit_index(&db, "repo", "before").expect("finish history");
    let activity = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| ActivityCommit {
            sha: node.sha.clone(),
            summary: node.summary.clone(),
            author: node.author.name.clone(),
            timestamp: node.committer.timestamp,
            additions: (COMMIT_COUNT - index) as u64,
            deletions: 0,
        })
        .collect::<Vec<_>>();
    let membership = nodes.iter().map(|node| node.sha.clone()).collect();
    store::begin_repository_activity(&db, "repo", "before", 0).expect("begin activity");
    store::append_repository_activity(&db, "repo", "before", 0, activity.len(), &activity)
        .expect("append activity");
    store::finish_repository_activity(&db, "repo", "before", activity.len() as u64, &membership)
        .expect("finish activity");
    store::begin_repository_activity_lines(&db, "repo", "before", activity.len() as u64)
        .expect("begin lines");
    store::append_repository_activity_lines(&db, "repo", "before", 0, &activity)
        .expect("append lines");
    store::finish_repository_activity_lines(
        &db,
        "repo",
        "before",
        activity.len() as u64,
        || Ok(()),
    )
    .expect("finish lines");
    drop(db);
    let raw = Database::create(&path).expect("raw store");
    let write = raw.begin_write().expect("write");
    write.delete_table(ROW_ORDER_TABLE).expect("old schema row order");
    write.delete_table(ACTIVITY_RANK_TABLE).expect("old schema activity rank");
    write
        .open_table(store::META_TABLE)
        .expect("schema metadata")
        .insert(store::SCHEMA_VERSION_KEY, V24)
        .expect("old version");
    write.commit().expect("commit old schema");
    drop(raw);
    let upgraded = store::open_or_create(&path).expect("upgrade");
    assert_eq!(schema_version(&upgraded), CURRENT_SCHEMA_VERSION);
    let order = store::get_commit_index_order(&upgraded, "repo", "before").expect("retained order");
    assert!(!order.is_empty());
    assert_eq!(order.len(), COMMIT_COUNT);
    assert_eq!(order, nodes.iter().map(|node| node.sha.clone()).collect::<Vec<_>>());
    assert!(
        store::get_repository_activity_days(&upgraded, "repo", "before", 0, 0)
            .expect("cleared activity")
            .is_none()
    );
    store::begin_repository_activity(&upgraded, "repo", "before", 0).expect("rebuild activity");
    store::append_repository_activity(&upgraded, "repo", "before", 0, activity.len(), &activity)
        .expect("append rebuilt activity");
    store::finish_repository_activity(
        &upgraded,
        "repo",
        "before",
        activity.len() as u64,
        &membership,
    )
    .expect("finish rebuilt activity");
    store::begin_repository_activity_lines(&upgraded, "repo", "before", activity.len() as u64)
        .expect("rebuild lines");
    store::append_repository_activity_lines(&upgraded, "repo", "before", 0, &activity)
        .expect("append rebuilt lines");
    store::finish_repository_activity_lines(
        &upgraded,
        "repo",
        "before",
        activity.len() as u64,
        || Ok(()),
    )
    .expect("finish rebuilt lines");
    let delta = store::replace_repository_activity_prefix(
        &upgraded,
        "repo",
        "before",
        "after",
        activity.len() as u64,
        std::slice::from_ref(&nodes[0]),
        &[],
    )
    .expect("remove ranked commit");
    assert!(delta.commit_reads <= COMMIT_COUNT + 1);
    let (_, days) = store::get_repository_activity_days(&upgraded, "repo", "after", 0, 0)
        .expect("activity days")
        .expect("activity cache");
    assert_eq!(days.len(), 1);
    assert_eq!(days[0].largest.len(), 1);
    assert_eq!(days[0].largest[0].sha, nodes[1].sha);
}

#[test]
fn v24_discards_undecodable_activity_rows_and_recreates_all_activity_tables() {
    const V24: u32 = 24;
    const ACTIVITY_TABLE_COUNT: usize = 6;
    const UNDECODABLE_ACTIVITY_COMMIT: &[u8] = b"\x01";

    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let raw = Database::create(&path).expect("raw store");
    let write = raw.begin_write().expect("write");
    let repository = [1_u8; 32];
    let key = repository.as_slice();
    let stale = b"stale".as_slice();
    write
        .open_table(store::META_TABLE)
        .expect("schema metadata")
        .insert(store::SCHEMA_VERSION_KEY, V24)
        .expect("old version");
    write
        .open_table(ACTIVITY_COMMITS_TABLE)
        .expect("activity commits")
        .insert((key, stale), UNDECODABLE_ACTIVITY_COMMIT)
        .expect("undecodable commit");
    write
        .open_table(ACTIVITY_DAYS_TABLE)
        .expect("activity days")
        .insert((key, 0), stale)
        .expect("stale day");
    write
        .open_table(ACTIVITY_RANK_TABLE)
        .expect("activity rank")
        .insert((key, stale), stale)
        .expect("stale rank");
    write
        .open_table(ACTIVITY_META_TABLE)
        .expect("activity metadata")
        .insert(key, stale)
        .expect("stale metadata");
    write
        .open_table(ACTIVITY_LINE_META_TABLE)
        .expect("activity line metadata")
        .insert(key, stale)
        .expect("stale line metadata");
    write
        .open_table(ACTIVITY_LINE_STATS_TABLE)
        .expect("activity line statistics")
        .insert((key, "path"), stale)
        .expect("stale line statistics");
    write.commit().expect("commit old schema");
    let activity_lengths = |db: &Database| {
        let read = db.begin_read().expect("read");
        [
            read.open_table(ACTIVITY_COMMITS_TABLE).expect("commits").len().expect("commit rows"),
            read.open_table(ACTIVITY_DAYS_TABLE).expect("days").len().expect("day rows"),
            read.open_table(ACTIVITY_RANK_TABLE).expect("rank").len().expect("rank rows"),
            read.open_table(ACTIVITY_META_TABLE).expect("metadata").len().expect("metadata rows"),
            read.open_table(ACTIVITY_LINE_META_TABLE)
                .expect("line metadata")
                .len()
                .expect("line metadata rows"),
            read.open_table(ACTIVITY_LINE_STATS_TABLE)
                .expect("line statistics")
                .len()
                .expect("line statistics rows"),
        ]
    };
    assert_eq!(activity_lengths(&raw), [1; ACTIVITY_TABLE_COUNT]);
    drop(raw);

    let upgraded = store::open_or_create(&path).expect("upgrade");
    assert_eq!(schema_version(&upgraded), CURRENT_SCHEMA_VERSION);
    assert_eq!(activity_lengths(&upgraded), [0; ACTIVITY_TABLE_COUNT]);
}

#[test]
fn v23_adds_row_origin_without_dropping_durable_state() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).expect("database");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("schema metadata")
        .insert(store::SCHEMA_VERSION_KEY, V23)
        .expect("version");
    write
        .open_table(store::APP_SETTINGS_TABLE)
        .expect("settings")
        .insert("retained", b"value".as_slice())
        .expect("setting");
    write.commit().expect("commit");
    drop(db);
    let upgraded = store::open_or_create(&path).expect("upgrade");
    assert_eq!(schema_version(&upgraded), CURRENT_SCHEMA_VERSION);
    let read = upgraded.begin_read().expect("read");
    let settings = read.open_table(store::APP_SETTINGS_TABLE).expect("settings");
    assert!(settings.len().expect("settings population") >= 1);
    assert_eq!(
        settings.get("retained").expect("setting").expect("retained setting").value(),
        b"value"
    );
    assert_eq!(read.open_table(ROW_ORIGIN_TABLE).expect("row origins").len().expect("origins"), 0);
}

#[test]
fn v22_adds_oid_line_statistics_and_rebuilds_activity() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).expect("database");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("schema metadata")
        .insert(store::SCHEMA_VERSION_KEY, V22)
        .expect("version");
    write
        .open_table(ACTIVITY_META_TABLE)
        .expect("activity metadata")
        .insert(b"repo".as_slice(), b"retained".as_slice())
        .expect("activity row");
    write
        .open_table(ACTIVITY_LINE_META_TABLE)
        .expect("line metadata")
        .insert(b"repo".as_slice(), b"stale".as_slice())
        .expect("line row");
    write.commit().expect("commit");
    drop(db);

    let upgraded = store::open_or_create(&path).expect("upgrade");
    assert_eq!(schema_version(&upgraded), CURRENT_SCHEMA_VERSION);
    let read = upgraded.begin_read().expect("read");
    let activity = read.open_table(ACTIVITY_META_TABLE).expect("activity table");
    assert_eq!(activity.len().expect("activity population"), 0);
    assert_eq!(
        read.open_table(ACTIVITY_LINE_STATS_TABLE)
            .expect("statistics table")
            .len()
            .expect("statistics population"),
        0
    );
    assert_eq!(
        read.open_table(ACTIVITY_LINE_META_TABLE)
            .expect("line metadata")
            .len()
            .expect("invalidated line population"),
        0
    );
}

#[test]
fn v21_commit_index_cache_is_rebuilt_without_touching_durable_state() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).expect("database");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("metadata")
        .insert(store::SCHEMA_VERSION_KEY, V21)
        .expect("version");
    write
        .open_table(store::APP_SETTINGS_TABLE)
        .expect("durable settings")
        .insert("retained", b"value".as_slice())
        .expect("durable row");
    write
        .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new(AFFECTED_TABLES[0]))
        .expect("old rows")
        .insert((b"repo".as_slice(), 0), b"old".as_slice())
        .expect("old row");
    let seeded = write
        .list_tables()
        .expect("tables")
        .filter(|table| AFFECTED_TABLES.contains(&table.name()))
        .count();
    assert!(seeded > 0);
    write.commit().expect("commit");
    drop(db);

    let upgraded = store::open_or_create(&path).expect("upgrade");
    assert_eq!(schema_version(&upgraded), CURRENT_SCHEMA_VERSION);
    assert_eq!(affected_tables(&upgraded), 0);
    let read = upgraded.begin_read().expect("read");
    let settings = read.open_table(store::APP_SETTINGS_TABLE).expect("durable settings");
    assert_eq!(settings.get("retained").expect("row").expect("value").value(), b"value");
    drop(settings);
    drop(read);
    store::begin_commit_index(&upgraded, "repo", "fresh").expect("rebuild");
    assert!(
        store::get_repository_indexed_commit_nodes(&upgraded, "repo")
            .expect("indexed nodes")
            .is_empty()
    );
}

#[test]
fn v20_cache_adds_line_metadata_and_rebuilds_activity() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join(GUI_CACHE_FILE);
    let db = Database::create(&path).expect("database");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("schema metadata")
        .insert(store::SCHEMA_VERSION_KEY, V20)
        .expect("version");
    write
        .open_table(ACTIVITY_META_TABLE)
        .expect("activity metadata")
        .insert(b"repo".as_slice(), b"cached".as_slice())
        .expect("count record");
    write.commit().expect("commit");
    drop(db);

    let upgraded = store::open_or_create(&path).expect("upgrade");
    assert_eq!(schema_version(&upgraded), CURRENT_SCHEMA_VERSION);
    let read = upgraded.begin_read().expect("read");
    let counts = read.open_table(ACTIVITY_META_TABLE).expect("count table");
    assert_eq!(counts.len().expect("count rows"), 0);
    assert_eq!(
        read.open_table(ACTIVITY_LINE_META_TABLE).expect("line table").len().expect("line rows"),
        0
    );
}

#[test]
fn v16_cache_migrates_to_ownership_gaps_table() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join(GUI_CACHE_FILE);
    let db = Database::create(&path).expect("database");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, V16)
        .expect("version");
    write.commit().expect("commit");
    drop(db);

    let db = store::open_or_create(&path).expect("migration");
    assert_eq!(schema_version(&db), CURRENT_SCHEMA_VERSION);
    let read = db.begin_read().expect("read");
    let table = read
        .open_table(TableDefinition::<&[u8], &[u8]>::new("ownership_gaps_cache_v1"))
        .expect("ownership gaps table");
    assert_eq!(table.len().expect("table length"), 0);
}

#[test]
fn v16_coupling_cache_migrates_to_v18_without_losing_entries() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).expect("database");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, V16)
        .expect("version");
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("coupling_cache_v1"))
        .expect("coupling table")
        .insert(b"repo".as_slice(), b"preserved".as_slice())
        .expect("coupling entry");
    write.commit().expect("commit");
    drop(db);

    let db = store::open_or_create(&path).expect("migration");
    assert_eq!(schema_version(&db), CURRENT_SCHEMA_VERSION);
    let read = db.begin_read().expect("read");
    let table = read
        .open_table(TableDefinition::<&[u8], &[u8]>::new("coupling_cache_v1"))
        .expect("coupling table");
    assert_eq!(
        table.get(b"repo".as_slice()).expect("coupling entry").expect("preserved").value(),
        b"preserved"
    );
    read.open_table(TableDefinition::<&[u8], &[u8]>::new("ci_insights_cache_v1"))
        .expect("CI insights table");
}

#[test]
fn v15_cache_migrates_to_rebuildable_coupling_table() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).expect("database");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, V15)
        .expect("version");
    write
        .open_table(TableDefinition::<&str, &[u8]>::new("branch_health_cache_v1"))
        .expect("branch health")
        .insert("repo", b"preserved".as_slice())
        .expect("branch health row");
    write.commit().expect("commit");
    drop(db);

    let db = store::open_or_create(&path).expect("migration");
    assert_eq!(schema_version(&db), CURRENT_SCHEMA_VERSION);
    let read = db.begin_read().expect("read");
    let branch_health = read
        .open_table(TableDefinition::<&str, &[u8]>::new("branch_health_cache_v1"))
        .expect("branch health");
    assert_eq!(
        branch_health.get("repo").expect("branch health row").expect("preserved").value(),
        b"preserved"
    );
    drop(branch_health);
    drop(read);
    let snapshot = shared_types::repository_insights::CouplingSnapshot {
        head: "head".to_owned(),
        commits: vec![shared_types::repository_insights::CouplingCommit {
            oid: "head".to_owned(),
            files: vec!["a.txt".to_owned()],
        }],
    };
    assert_eq!(snapshot.commits.len(), 1);
    store::put_coupling_snapshot(&db, "repo", &snapshot).expect("write snapshot");
    assert_eq!(store::get_coupling_snapshot(&db, "repo").expect("read snapshot"), Some(snapshot));
    for index in 0..=COUPLING_CACHE_ENTRY_LIMIT {
        let key = format!("repository-{index}");
        store::put_coupling_snapshot(
            &db,
            &key,
            &shared_types::repository_insights::CouplingSnapshot {
                head: key.clone(),
                commits: Vec::new(),
            },
        )
        .expect("write bounded snapshot");
    }
    let read = db.begin_read().expect("read");
    let table = read
        .open_table(TableDefinition::<&[u8], &[u8]>::new("coupling_cache_v1"))
        .expect("coupling table");
    assert_eq!(table.len().expect("coupling entries"), COUPLING_CACHE_ENTRY_LIMIT as u64);
}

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
    assert_eq!(store::SCHEMA_VERSION, CURRENT_SCHEMA_VERSION);
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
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
        .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_layout_v2"))
        .expect("layout table");
    assert_eq!(rebuilt.len().expect("layout rows"), 0);
    let pinned = read
        .open_table(TableDefinition::<(&[u8], &[u8]), &[u8]>::new("commit_index_pin_layout_v2"))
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
    assert_eq!(schema_version(&db), CURRENT_SCHEMA_VERSION);
    assert_eq!(affected_tables(&db), 0);
}

#[test]
fn v14_cache_migrates_through_coupling_history_size_and_agent_stats() {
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
    assert_eq!(schema_version(&migrated), CURRENT_SCHEMA_VERSION);
    let read = migrated.begin_read().expect("read");
    let _table = read.open_table(AGENT_STATS_TABLE).expect("agent stats cache");
}

#[test]
fn v15_branch_health_cache_is_preserved_when_later_caches_are_added() {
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
        .open_table(BRANCH_HEALTH_TABLE)
        .expect("branch health cache")
        .insert("/repository", b"retained".as_slice())
        .expect("branch health row");
    write.commit().expect("commit");
    drop(db);

    let migrated = store::open_or_create(&path).expect("migrate");
    assert_eq!(schema_version(&migrated), CURRENT_SCHEMA_VERSION);
    let read = migrated.begin_read().expect("read");
    let branch_health = read.open_table(BRANCH_HEALTH_TABLE).expect("branch health cache");
    assert_eq!(
        branch_health.get("/repository").expect("branch health row").expect("preserved").value(),
        b"retained"
    );
    let history = read.open_table(store::HISTORY_SIZE_CACHE_TABLE).expect("history cache");
    assert_eq!(history.len().expect("history rows"), 0);
    let stats = read.open_table(AGENT_STATS_TABLE).expect("agent stats cache");
    assert_eq!(stats.len().expect("stats rows"), 0);
}

#[test]
fn v16_coupling_cache_is_preserved_when_later_caches_are_added() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).expect("db");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, V16)
        .expect("version");
    write
        .open_table(store::APP_SETTINGS_TABLE)
        .expect("durable")
        .insert("durable", b"preserved".as_slice())
        .expect("sentinel");
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("coupling_cache_v1"))
        .expect("coupling cache")
        .insert(b"repo".as_slice(), b"retained".as_slice())
        .expect("coupling row");
    write.commit().expect("commit");
    drop(db);

    let migrated = store::open_or_create(&path).expect("migrate");
    assert_eq!(schema_version(&migrated), CURRENT_SCHEMA_VERSION);
    let read = migrated.begin_read().expect("read");
    let coupling = read
        .open_table(TableDefinition::<&[u8], &[u8]>::new("coupling_cache_v1"))
        .expect("coupling cache");
    assert_eq!(
        coupling.get(b"repo".as_slice()).expect("coupling row").expect("retained").value(),
        b"retained"
    );
    let history = read.open_table(store::HISTORY_SIZE_CACHE_TABLE).expect("history cache");
    assert_eq!(history.len().expect("history rows"), 0);
    let stats = read.open_table(AGENT_STATS_TABLE).expect("agent stats cache");
    assert_eq!(stats.len().expect("stats rows"), 0);
    let durable = read.open_table(store::APP_SETTINGS_TABLE).expect("durable");
    assert_eq!(durable.get("durable").expect("sentinel").expect("value").value(), b"preserved");
}

#[test]
fn v19_history_size_cache_is_preserved_when_agent_stats_cache_is_added() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("state.redb");
    let db = Database::create(&path).expect("db");
    let write = db.begin_write().expect("write");
    write
        .open_table(store::META_TABLE)
        .expect("meta")
        .insert(store::SCHEMA_VERSION_KEY, V19)
        .expect("version");
    write
        .open_table(store::HISTORY_SIZE_CACHE_TABLE)
        .expect("history size cache")
        .insert("/repository", b"old history".as_slice())
        .expect("history row");
    write
        .open_table(store::APP_SETTINGS_TABLE)
        .expect("durable")
        .insert("durable", b"preserved".as_slice())
        .expect("sentinel");
    write.commit().expect("commit");
    drop(db);

    let migrated = store::open_or_create(&path).expect("migrate");
    assert_eq!(schema_version(&migrated), CURRENT_SCHEMA_VERSION);
    let read = migrated.begin_read().expect("read");
    let cache = read.open_table(AGENT_STATS_TABLE).expect("new cache");
    assert_eq!(cache.len().expect("cache rows"), 0);
    let history = read.open_table(store::HISTORY_SIZE_CACHE_TABLE).expect("history size cache");
    assert_eq!(
        history.get("/repository").expect("history row").expect("preserved").value(),
        b"old history"
    );
    let durable = read.open_table(store::APP_SETTINGS_TABLE).expect("durable");
    assert_eq!(durable.get("durable").expect("sentinel").expect("value").value(), b"preserved");
    drop(cache);
    drop(history);
    drop(durable);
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
