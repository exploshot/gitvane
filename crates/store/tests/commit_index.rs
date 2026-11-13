use redb::ReadableDatabase;
use shared_types::{CommitNode, Signature};
use store::{begin_commit_index, finish_commit_index, get_commit_index_status, get_commit_range};

const MAX_NODE_JSON_BYTES: usize = 1024 * 1024;

fn append_indexed_commits(
    db: &store::StoreHandle,
    repo_id: &str,
    snapshot: &str,
    start: u64,
    nodes: &[CommitNode],
) -> shared_errors::Result<shared_types::CommitIndexStatus> {
    let layouts = nodes
        .iter()
        .enumerate()
        .map(|(offset, node)| shared_types::GraphLayoutRow {
            sha: node.sha.clone(),
            row: start as usize + offset,
            lane: 0,
            edges: Vec::new(),
        })
        .collect::<Vec<_>>();
    store::append_indexed_commits(db, repo_id, snapshot, start, nodes, &layouts, &[])
}

fn lookup(db: &redb::Database, repo_id: &str, snapshot: &str, sha: &str) -> store::CommitPosition {
    store::get_commit_position(db, repo_id, snapshot, sha).expect("position lookup")
}

fn position(db: &redb::Database, repo_id: &str, snapshot: &str, sha: &str) -> Option<u64> {
    match lookup(db, repo_id, snapshot, sha) {
        store::CommitPosition::Found(position) => Some(position),
        store::CommitPosition::Absent => None,
        store::CommitPosition::NotReady => panic!("position lookup is not ready"),
    }
}

fn node(index: usize) -> CommitNode {
    let author = Signature {
        name: "Author".into(),
        email: "author@example.test".into(),
        timestamp: index as i64,
        offset_minutes: 0,
    };
    CommitNode {
        sha: format!("{index:040x}"),
        parents: Vec::new(),
        author: author.clone(),
        committer: author,
        summary: format!("commit {index}"),
        body: None,
    }
}

fn layouts(nodes: &[CommitNode]) -> Vec<shared_types::GraphLayoutRow> {
    nodes
        .iter()
        .enumerate()
        .map(|(row, node)| shared_types::GraphLayoutRow {
            sha: node.sha.clone(),
            row,
            lane: 0,
            edges: Vec::new(),
        })
        .collect()
}

#[test]
fn incremental_tip_update_supports_pinned_append_and_range_reads() {
    let db = store::open_in_memory().expect("store");
    let original = (1..=3).map(node).collect::<Vec<_>>();
    assert!(!original.is_empty());
    begin_commit_index(&db, "repo", "before").expect("begin history");
    append_indexed_commits(&db, "repo", "before", 0, &original).expect("append history");
    finish_commit_index(&db, "repo", "before").expect("finish history");
    let mut updated = std::iter::once(node(4)).chain(original).collect::<Vec<_>>();
    assert!(updated.len() > 1);
    let parent_row = updated.len() - 1;
    let parent_sha = updated[parent_row].sha.clone();
    updated[0].parents.push(parent_sha.clone());
    store::replace_commit_index_order(&db, "repo", "before", "after", &updated, &layouts(&updated))
        .expect("incremental update");
    assert!(store::commit_index_layout_is_complete(&db, "repo", "after").expect("layout extent"));
    store::append_pinned_layout(
        &db,
        "repo",
        "after",
        &updated[0].sha,
        0,
        &layouts(&updated),
        &[(0, shared_types::GraphLayoutEdge { parent_sha, parent_lane: 0, parent_row })],
    )
    .expect("pinned append");
    let range = store::get_commit_range_with_pin(
        &db,
        "repo",
        "after",
        0,
        updated.len() as u32,
        &updated[0].sha,
    )
    .expect("pinned range");
    assert_eq!(range.nodes.len(), updated.len());
    assert_eq!(range.layout.len(), range.nodes.len());
    assert!(!range.layout_pending);
    assert_eq!(range.layout[0].edges.len(), 1);
    for (ordinal, (node, row)) in range.nodes.iter().zip(&range.layout).enumerate() {
        assert_eq!(node.sha, updated[ordinal].sha);
        assert_eq!(row.sha, node.sha);
        assert_eq!(row.row, ordinal);
    }
    store::rebind_commit_index_snapshot(&db, "repo", "after", "rebound").expect("rebind snapshot");
    store::append_pinned_layout(
        &db,
        "repo",
        "rebound",
        &updated[0].sha,
        0,
        &layouts(&updated),
        &[],
    )
    .expect("rebound pinned append");
    let rebound = store::get_commit_range_with_pin(
        &db,
        "repo",
        "rebound",
        0,
        updated.len() as u32,
        &updated[0].sha,
    )
    .expect("rebound pinned range");
    assert_eq!(rebound.nodes.len(), updated.len());
}

#[test]
fn missing_indexed_layout_invalidates_and_rebuilds_cache_namespace() {
    use redb::TableDefinition;
    use sha2::{Digest, Sha256};

    let db = store::open_in_memory().expect("store");
    let nodes = (1..=3).map(node).collect::<Vec<_>>();
    assert!(!nodes.is_empty());
    begin_commit_index(&db, "repo", "before").expect("begin history");
    append_indexed_commits(&db, "repo", "before", 0, &nodes).expect("append history");
    finish_commit_index(&db, "repo", "before").expect("finish history");
    let origin = store::get_commit_index_row_origin(&db, "repo")
        .expect("row origin")
        .expect("stored origin");
    let repository = Sha256::digest(b"repo");
    let write = db.begin_write().expect("write");
    {
        let mut table = write
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_layout_v2"))
            .expect("layouts");
        assert!(table.remove((&repository[..], origin + 1)).expect("remove").is_some());
    }
    write.commit().expect("commit corruption");
    assert!(
        !store::commit_index_layout_is_complete(&db, "repo", "before")
            .expect("detect missing layout")
    );
    store::invalidate_commit_index(&db, "repo", "before").expect("invalidate cache");
    assert!(get_commit_index_status(&db, "repo").expect("status").is_none());
    begin_commit_index(&db, "repo", "after").expect("begin rebuilt history");
    append_indexed_commits(&db, "repo", "after", 0, &nodes).expect("append rebuilt history");
    finish_commit_index(&db, "repo", "after").expect("finish rebuilt history");
    assert!(store::commit_index_layout_is_complete(&db, "repo", "after").expect("rebuilt layout"));
    let range =
        get_commit_range(&db, "repo", "after", 0, nodes.len() as u32).expect("rebuilt range");
    assert_eq!(range.nodes.len(), nodes.len());
}

#[test]
fn missing_indexed_row_with_layout_invalidates_and_rebuilds_same_snapshot() {
    use redb::{ReadableTableMetadata, TableDefinition};
    use sha2::{Digest, Sha256};

    let db = store::open_in_memory().expect("store");
    let nodes = (1..=3).map(node).collect::<Vec<_>>();
    begin_commit_index(&db, "repo", "snapshot").expect("begin");
    append_indexed_commits(&db, "repo", "snapshot", 0, &nodes).expect("append");
    finish_commit_index(&db, "repo", "snapshot").expect("finish");
    let origin = store::get_commit_index_row_origin(&db, "repo")
        .expect("row origin")
        .expect("stored origin");
    let repository = Sha256::digest(b"repo");
    let write = db.begin_write().expect("write");
    {
        let mut rows = write
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_v3"))
            .expect("rows");
        assert!(rows.len().expect("row population") > 1);
        assert!(rows.remove((&repository[..], origin)).expect("remove first row").is_some());
    }
    write.commit().expect("commit corruption");
    let read = db.begin_read().expect("read");
    {
        let layouts = read
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_layout_v2"))
            .expect("layouts");
        assert!(layouts.get((&repository[..], origin)).expect("orphan layout").is_some());
    }
    drop(read);
    assert!(
        !store::commit_index_layout_is_complete(&db, "repo", "snapshot")
            .expect("detect missing row")
    );
    store::invalidate_commit_index(&db, "repo", "snapshot").expect("invalidate cache");
    assert!(get_commit_index_status(&db, "repo").expect("status").is_none());
    let read = db.begin_read().expect("read invalidated cache");
    {
        let layouts = read
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_layout_v2"))
            .expect("layouts");
        assert!(layouts.get((&repository[..], origin)).expect("removed orphan layout").is_none());
    }
    drop(read);
    begin_commit_index(&db, "repo", "snapshot").expect("rebuild same snapshot");
    append_indexed_commits(&db, "repo", "snapshot", 0, &nodes).expect("rebuild rows");
    finish_commit_index(&db, "repo", "snapshot").expect("finish rebuild");
    assert!(store::commit_index_layout_is_complete(&db, "repo", "snapshot").expect("rebuilt"));
    let range =
        get_commit_range(&db, "repo", "snapshot", 0, nodes.len() as u32).expect("rebuilt range");
    assert_eq!(range.nodes.len(), nodes.len());
}

#[test]
fn missing_stale_tail_layout_invalidates_before_cleanup() {
    use redb::{ReadableTableMetadata, TableDefinition};
    use sha2::{Digest, Sha256};

    let db = store::open_in_memory().expect("store");
    let original = (1..=3).map(node).collect::<Vec<_>>();
    assert!(original.len() > 1);
    begin_commit_index(&db, "repo", "original").expect("begin original");
    append_indexed_commits(&db, "repo", "original", 0, &original).expect("append original");
    finish_commit_index(&db, "repo", "original").expect("finish original");
    begin_commit_index(&db, "repo", "shorter").expect("begin shorter");
    append_indexed_commits(&db, "repo", "shorter", 0, &original[..1]).expect("append shorter");
    finish_commit_index(&db, "repo", "shorter").expect("finish shorter");
    let origin = store::get_commit_index_row_origin(&db, "repo")
        .expect("row origin")
        .expect("stored origin");
    let repository = Sha256::digest(b"repo");
    let physical_rows = {
        let read = db.begin_read().expect("read");
        let table = read
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_v3"))
            .expect("rows");
        table.len().expect("row population")
    };
    assert!(physical_rows > 1);
    let write = db.begin_write().expect("write");
    {
        let mut table = write
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_layout_v2"))
            .expect("layouts");
        assert!(table.remove((&repository[..], origin + 2)).expect("remove tail").is_some());
    }
    write.commit().expect("commit corruption");
    assert!(store::cleanup_commit_index_batch(&db, "repo", "shorter").is_err());
    assert!(
        !store::commit_index_layout_is_complete(&db, "repo", "shorter")
            .expect("detect stale tail layout")
    );
    store::invalidate_commit_index(&db, "repo", "shorter").expect("invalidate cache");
    assert!(get_commit_index_status(&db, "repo").expect("status").is_none());
    begin_commit_index(&db, "repo", "shorter").expect("retry same snapshot");
    append_indexed_commits(&db, "repo", "shorter", 0, &original[..1]).expect("rebuild rows");
    finish_commit_index(&db, "repo", "shorter").expect("finish rebuild");
    assert!(store::commit_index_layout_is_complete(&db, "repo", "shorter").expect("rebuilt"));
    assert_eq!(get_commit_range(&db, "repo", "shorter", 0, 1).expect("range").nodes.len(), 1);
}

fn persisted_pin_key(snapshot: &str, pin: &str) -> Vec<u8> {
    use sha2::{Digest, Sha256};

    let mut key = Sha256::digest(snapshot.as_bytes()).to_vec();
    key.extend_from_slice(&Sha256::digest(pin.as_bytes()));
    key
}

#[test]
fn missing_covered_pinned_row_invalidates_and_rebuilds_same_snapshot() {
    use redb::TableDefinition;
    use sha2::{Digest, Sha256};

    let db = store::open_in_memory().expect("store");
    let nodes = (1..=3).map(node).collect::<Vec<_>>();
    assert!(nodes.len() > 1);
    let pin = &nodes[0].sha;
    begin_commit_index(&db, "repo", "snapshot").expect("begin");
    append_indexed_commits(&db, "repo", "snapshot", 0, &nodes).expect("append");
    finish_commit_index(&db, "repo", "snapshot").expect("finish");
    store::append_pinned_layout(&db, "repo", "snapshot", pin, 0, &layouts(&nodes), &[])
        .expect("pin");
    let coverage =
        store::get_pinned_layout_coverage(&db, "repo", "snapshot", pin).expect("coverage");
    assert_eq!(coverage, nodes.len() as u64);
    let mut pin_row = persisted_pin_key("snapshot", pin);
    pin_row.extend_from_slice(&1_u64.to_be_bytes());
    let repository = Sha256::digest(b"repo");
    let write = db.begin_write().expect("write");
    {
        let mut table = write
            .open_table(TableDefinition::<(&[u8], &[u8]), &[u8]>::new("commit_index_pin_layout_v2"))
            .expect("pinned rows");
        assert!(table.remove((&repository[..], pin_row.as_slice())).expect("remove pin").is_some());
    }
    write.commit().expect("commit corruption");
    assert!(store::get_commit_range_with_pin(&db, "repo", "snapshot", 0, 3, pin).is_err());
    assert!(
        !store::commit_index_layout_is_complete(&db, "repo", "snapshot")
            .expect("detect covered gap")
    );
    store::invalidate_commit_index(&db, "repo", "snapshot").expect("invalidate cache");
    assert!(get_commit_index_status(&db, "repo").expect("status").is_none());
    begin_commit_index(&db, "repo", "snapshot").expect("retry same snapshot");
    append_indexed_commits(&db, "repo", "snapshot", 0, &nodes).expect("rebuild rows");
    finish_commit_index(&db, "repo", "snapshot").expect("finish rebuild");
    store::append_pinned_layout(&db, "repo", "snapshot", pin, 0, &layouts(&nodes), &[])
        .expect("rebuild pin");
    let range = store::get_commit_range_with_pin(&db, "repo", "snapshot", 0, 3, pin)
        .expect("rebuilt pinned range");
    assert_eq!(range.nodes.len(), nodes.len());
    assert_eq!(range.layout.len(), nodes.len());
    assert!(!range.layout_pending);
}

#[test]
fn pinned_rows_without_coverage_invalidate_cache_namespace() {
    use redb::{ReadableTableMetadata, TableDefinition};
    use sha2::{Digest, Sha256};

    let db = store::open_in_memory().expect("store");
    let nodes = (1..=2).map(node).collect::<Vec<_>>();
    assert!(nodes.len() > 1);
    let pin = &nodes[0].sha;
    begin_commit_index(&db, "repo", "snapshot").expect("begin");
    append_indexed_commits(&db, "repo", "snapshot", 0, &nodes).expect("append");
    finish_commit_index(&db, "repo", "snapshot").expect("finish");
    store::append_pinned_layout(&db, "repo", "snapshot", pin, 0, &layouts(&nodes), &[])
        .expect("pin");
    let repository = Sha256::digest(b"repo");
    let pin_key = persisted_pin_key("snapshot", pin);
    let write = db.begin_write().expect("write");
    {
        let mut table = write
            .open_table(TableDefinition::<(&[u8], &[u8]), u64>::new("commit_index_pin_coverage_v2"))
            .expect("coverage");
        assert!(table.remove((&repository[..], pin_key.as_slice())).expect("remove").is_some());
    }
    write.commit().expect("commit corruption");
    let pinned_rows = {
        let read = db.begin_read().expect("read");
        let table = read
            .open_table(TableDefinition::<(&[u8], &[u8]), &[u8]>::new("commit_index_pin_layout_v2"))
            .expect("pin rows");
        table.len().expect("pin population")
    };
    assert!(pinned_rows > 0);
    assert!(
        !store::commit_index_layout_is_complete(&db, "repo", "snapshot")
            .expect("detect missing coverage")
    );
    store::invalidate_commit_index(&db, "repo", "snapshot").expect("invalidate cache");
    assert!(get_commit_index_status(&db, "repo").expect("status").is_none());
    begin_commit_index(&db, "repo", "snapshot").expect("retry same snapshot");
    append_indexed_commits(&db, "repo", "snapshot", 0, &nodes).expect("rebuild rows");
    finish_commit_index(&db, "repo", "snapshot").expect("finish rebuild");
    assert!(store::commit_index_layout_is_complete(&db, "repo", "snapshot").expect("rebuilt"));
}

fn seed_complete_history(db: &store::StoreHandle, snapshot: &str, nodes: &[CommitNode]) {
    use shared_types::repository_insights::ActivityCommit;

    begin_commit_index(db, "repo", snapshot).expect("begin history");
    let history_layout = layouts(nodes);
    for (batch, chunk) in nodes.chunks(store::COMMIT_INDEX_MAX_CHUNK).enumerate() {
        let start = batch * store::COMMIT_INDEX_MAX_CHUNK;
        store::append_indexed_commits(
            db,
            "repo",
            snapshot,
            start as u64,
            chunk,
            &history_layout[start..start + chunk.len()],
            &[],
        )
        .expect("append history");
    }
    finish_commit_index(db, "repo", snapshot).expect("finish history");
    let activity = nodes
        .iter()
        .map(|node| ActivityCommit {
            sha: node.sha.clone(),
            summary: node.summary.clone(),
            author: node.author.name.clone(),
            timestamp: node.committer.timestamp,
            additions: 1,
            deletions: 1,
        })
        .collect::<Vec<_>>();
    let membership = nodes.iter().map(|node| node.sha.clone()).collect();
    store::begin_repository_activity(db, "repo", snapshot, 0).expect("begin activity");
    for (batch, chunk) in activity.chunks(store::COMMIT_INDEX_MAX_CHUNK).enumerate() {
        let start = batch * store::COMMIT_INDEX_MAX_CHUNK;
        store::append_repository_activity(db, "repo", snapshot, start as u64, chunk.len(), chunk)
            .expect("append activity");
    }
    store::finish_repository_activity(db, "repo", snapshot, activity.len() as u64, &membership)
        .expect("finish activity");
    store::begin_repository_activity_lines(db, "repo", snapshot, activity.len() as u64)
        .expect("begin lines");
    for (batch, chunk) in activity.chunks(store::COMMIT_INDEX_MAX_CHUNK).enumerate() {
        store::append_repository_activity_lines(
            db,
            "repo",
            snapshot,
            (batch * store::COMMIT_INDEX_MAX_CHUNK) as u64,
            chunk,
        )
        .expect("append lines");
    }
    store::finish_repository_activity_lines(db, "repo", snapshot, activity.len() as u64, || Ok(()))
        .expect("finish lines");
}

#[test]
fn tip_update_keeps_rows_and_activity_records_outside_the_delta() {
    use shared_types::repository_insights::ActivityCommit;

    const HISTORY_COUNT: usize = 1_024;
    const MIN_POPULATION: usize = 1_000;
    const MAX_DELTA_IO: usize = 2;
    let db = store::open_in_memory().expect("store");
    let original = (1..=HISTORY_COUNT).rev().map(node).collect::<Vec<_>>();
    seed_complete_history(&db, "before", &original);
    let stored = store::get_commit_index_order(&db, "repo", "before").expect("stored history");
    assert_eq!(stored.len(), original.len());
    assert!(stored.len() >= MIN_POPULATION);
    let added = node(HISTORY_COUNT + 1);
    let updated =
        std::iter::once(added.clone()).chain(original.iter().cloned()).collect::<Vec<_>>();
    let index = store::replace_commit_index_order(
        &db,
        "repo",
        "before",
        "after",
        &updated,
        &layouts(&updated),
    )
    .expect("replace tip");
    let activity = ActivityCommit {
        sha: added.sha.clone(),
        summary: added.summary.clone(),
        author: added.author.name.clone(),
        timestamp: added.committer.timestamp,
        additions: 2,
        deletions: 3,
    };
    let lines = store::replace_repository_activity_prefix(
        &db,
        "repo",
        "before",
        "after",
        original.len() as u64,
        &[],
        &[activity],
    )
    .expect("replace activity tip");
    assert!(index.row_writes <= MAX_DELTA_IO);
    assert!(index.layout_writes <= MAX_DELTA_IO);
    assert!(lines.commit_reads <= MAX_DELTA_IO);
    assert!(lines.commit_writes <= MAX_DELTA_IO);
    assert_eq!(index.status.indexed_count, updated.len() as u64);
    let surviving = get_commit_range(&db, "repo", "after", 1, 1).expect("surviving row");
    assert_eq!(surviving.nodes.len(), 1);
    assert_eq!(surviving.layout.len(), surviving.nodes.len());
    assert_eq!(surviving.layout[0].row, 1);
    assert_eq!(position(&db, "repo", "after", &original[0].sha), Some(1));
    assert!(
        store::repository_activity_ready(&db, "repo", "after", updated.len() as u64)
            .expect("activity ready")
    );
    let (_, days) = store::get_repository_activity_days(&db, "repo", "after", 0, 0)
        .expect("activity days")
        .expect("activity cache");
    assert_eq!(days.len(), 1);
    assert_eq!(days[0].commits, updated.len() as u64);
    assert_eq!(days[0].additions, original.len() as u64 + 2);
    assert_eq!(days[0].deletions, original.len() as u64 + 3);
}

#[test]
fn rebasing_three_tip_commits_rewrites_only_three_rows() {
    use shared_types::repository_insights::ActivityCommit;

    const HISTORY_COUNT: usize = 1_024;
    const REWRITTEN: usize = 3;
    const MIN_POPULATION: usize = 1_000;
    let db = store::open_in_memory().expect("store");
    let original = (1..=HISTORY_COUNT).rev().map(node).collect::<Vec<_>>();
    seed_complete_history(&db, "before", &original);
    let stored = store::get_commit_index_order(&db, "repo", "before").expect("stored history");
    assert_eq!(stored.len(), original.len());
    assert!(stored.len() >= MIN_POPULATION);
    let rewritten = (1..=REWRITTEN).map(|index| node(HISTORY_COUNT + index)).collect::<Vec<_>>();
    let updated =
        rewritten.iter().cloned().chain(original[REWRITTEN..].iter().cloned()).collect::<Vec<_>>();
    let index = store::replace_commit_index_order(
        &db,
        "repo",
        "before",
        "after",
        &updated,
        &layouts(&updated),
    )
    .expect("replace rewritten tip");
    let activity = rewritten
        .iter()
        .map(|node| ActivityCommit {
            sha: node.sha.clone(),
            summary: node.summary.clone(),
            author: node.author.name.clone(),
            timestamp: node.committer.timestamp,
            additions: 2,
            deletions: 3,
        })
        .collect::<Vec<_>>();
    store::replace_repository_activity_prefix(
        &db,
        "repo",
        "before",
        "after",
        original.len() as u64,
        &original[..REWRITTEN],
        &activity,
    )
    .expect("replace rebase activity");
    assert!(index.row_writes <= REWRITTEN * 2);
    assert!(index.layout_writes <= REWRITTEN * 2);
    assert!(
        store::repository_activity_ready(&db, "repo", "after", updated.len() as u64)
            .expect("rebased activity ready")
    );
    let (_, days) = store::get_repository_activity_days(&db, "repo", "after", 0, 0)
        .expect("rebased activity days")
        .expect("rebased activity cache");
    assert_eq!(days.len(), 1);
    assert_eq!(days[0].commits, updated.len() as u64);
    assert_eq!(days[0].additions, original.len() as u64 + REWRITTEN as u64);
    assert_eq!(days[0].deletions, original.len() as u64 + 2 * REWRITTEN as u64);
    assert_eq!(position(&db, "repo", "after", &original[REWRITTEN].sha), Some(REWRITTEN as u64));
    let actual = store::get_commit_index_order(&db, "repo", "after").expect("rewritten order");
    assert_eq!(actual.len(), stored.len());
    let rewritten_order = rewritten.iter().map(|node| node.sha.clone()).collect::<Vec<_>>();
    assert_eq!(&actual[..REWRITTEN], rewritten_order.as_slice());
    assert_eq!(actual[REWRITTEN..], stored[REWRITTEN..]);
}

#[test]
fn middle_inserts_in_large_history_write_only_new_rows_and_activity() {
    use shared_types::repository_insights::ActivityCommit;

    const HISTORY_COUNT: usize = 20_000;
    const FIRST_INSERT: usize = 5_000;
    const SECOND_INSERT: usize = 15_000;
    const MIN_POPULATION: usize = 19_000;
    const MAX_ROW_WRITES: usize = 4;
    const MAX_ACTIVITY_READS: usize = 25;
    let db = store::open_in_memory().expect("store");
    let original = (1..=HISTORY_COUNT).rev().map(node).collect::<Vec<_>>();
    seed_complete_history(&db, "before", &original);
    let stored = store::get_commit_index_order(&db, "repo", "before").expect("stored history");
    assert_eq!(stored.len(), original.len());
    assert!(stored.len() >= MIN_POPULATION);
    let mut current = original;
    let mut snapshot = "before";
    for (ordinal, index, next_snapshot) in
        [(FIRST_INSERT, HISTORY_COUNT + 1, "middle"), (SECOND_INSERT, HISTORY_COUNT + 2, "after")]
    {
        let inserted = node(index);
        current.insert(ordinal, inserted.clone());
        let update = store::replace_commit_index_order(
            &db,
            "repo",
            snapshot,
            next_snapshot,
            &current,
            &layouts(&current),
        )
        .expect("replace middle order");
        let activity = ActivityCommit {
            sha: inserted.sha.clone(),
            summary: inserted.summary.clone(),
            author: inserted.author.name.clone(),
            timestamp: inserted.committer.timestamp,
            additions: 2,
            deletions: 3,
        };
        let delta = store::replace_repository_activity_prefix(
            &db,
            "repo",
            snapshot,
            next_snapshot,
            (current.len() - 1) as u64,
            &[],
            &[activity],
        )
        .expect("replace middle activity");
        assert!(update.row_writes <= MAX_ROW_WRITES);
        assert!(update.layout_writes <= MAX_ROW_WRITES);
        assert!(delta.commit_writes <= MAX_ROW_WRITES);
        assert!(delta.commit_reads <= MAX_ACTIVITY_READS);
        assert_eq!(update.status.indexed_count, current.len() as u64);
        assert!(update.status.is_complete);
        let range =
            get_commit_range(&db, "repo", next_snapshot, ordinal as u64, 1).expect("inserted row");
        assert_eq!(range.nodes.len(), 1);
        assert_eq!(range.nodes[0].sha, inserted.sha);
        assert_eq!(position(&db, "repo", next_snapshot, &inserted.sha), Some(ordinal as u64));
        assert!(
            store::repository_activity_ready(&db, "repo", next_snapshot, current.len() as u64)
                .expect("activity ready")
        );
        snapshot = next_snapshot;
    }
    let actual = store::get_commit_index_order(&db, "repo", snapshot).expect("updated order");
    assert_eq!(actual.len(), current.len());
    assert_eq!(actual, current.iter().map(|node| node.sha.clone()).collect::<Vec<_>>());
}

#[test]
fn rebasing_daily_largest_reads_only_changed_commits_and_ranked_candidates() {
    use shared_types::repository_insights::ActivityCommit;

    const HISTORY_COUNT: usize = 1_024;
    const MIN_POPULATION: usize = 1_000;
    const MAX_READS: usize = 25;
    let db = store::open_in_memory().expect("store");
    let original = (1..=HISTORY_COUNT).rev().map(node).collect::<Vec<_>>();
    seed_complete_history(&db, "before", &original);
    let stored = store::get_commit_index_order(&db, "repo", "before").expect("stored history");
    assert_eq!(stored.len(), original.len());
    assert!(stored.len() >= MIN_POPULATION);
    let removed = original.last().expect("largest commit");
    let replacement = node(HISTORY_COUNT + 1);
    let added = ActivityCommit {
        sha: replacement.sha.clone(),
        summary: replacement.summary.clone(),
        author: replacement.author.name.clone(),
        timestamp: replacement.committer.timestamp,
        additions: 3,
        deletions: 0,
    };
    let delta = store::replace_repository_activity_prefix(
        &db,
        "repo",
        "before",
        "after",
        stored.len() as u64,
        std::slice::from_ref(removed),
        &[added],
    )
    .expect("replace rebase activity");
    assert!(delta.commit_reads <= MAX_READS);
    assert_eq!(delta.commit_writes, 2);
    let (_, days) = store::get_repository_activity_days(&db, "repo", "after", 0, 0)
        .expect("activity days")
        .expect("activity cache");
    assert_eq!(days.len(), 1);
    assert_eq!(days[0].commits, HISTORY_COUNT as u64);
    assert_eq!(days[0].largest.len(), 20);
    assert_eq!(days[0].largest[0].sha, replacement.sha);
}

#[test]
fn snapshot_overlay_reuses_immutable_oid_records() {
    let db = store::open_in_memory().expect("store");
    let original = [node(1), node(2), node(3)];
    assert!(!original.is_empty());
    begin_commit_index(&db, "repo", "before").expect("begin");
    append_indexed_commits(&db, "repo", "before", 0, &original).expect("first index");
    finish_commit_index(&db, "repo", "before").expect("finish");
    let first_tips = store::CommitIndexTips {
        snapshot: "before".to_owned(),
        tips: vec![original[0].sha.clone()],
        shallow: Vec::new(),
    };
    store::put_commit_index_tips(&db, "repo", &first_tips).expect("tip overlay");
    let stored_tips = store::get_commit_index_tips(&db, "repo")
        .expect("stored tips")
        .expect("tip overlay exists");
    assert_eq!(stored_tips.tips.len(), 1);
    assert_eq!(stored_tips.tips, first_tips.tips);
    let indexed = store::get_repository_indexed_commit_nodes(&db, "repo").expect("content");
    assert_eq!(indexed.len(), original.len());

    let rebound = store::rebind_commit_index_snapshot(&db, "repo", "before", "same-membership")
        .expect("rebind");
    assert_eq!(rebound.indexed_count, original.len() as u64);
    assert!(rebound.is_complete);
    assert_eq!(
        get_commit_range(&db, "repo", "same-membership", 0, original.len() as u32)
            .expect("rebound range")
            .nodes
            .len(),
        original.len()
    );
    assert_eq!(
        store::get_repository_indexed_commit_nodes(&db, "repo").expect("reused content").len(),
        original.len()
    );

    begin_commit_index(&db, "repo", "with-new-commit").expect("new snapshot");
    let changed = [node(4), original[0].clone(), original[1].clone(), original[2].clone()];
    append_indexed_commits(&db, "repo", "with-new-commit", 0, &changed).expect("new order");
    finish_commit_index(&db, "repo", "with-new-commit").expect("finish new order");
    assert_eq!(
        store::get_repository_indexed_commit_nodes(&db, "repo")
            .expect("content after append")
            .len()
            - indexed.len(),
        1
    );
}

#[test]
fn interrupted_tail_cleanup_allows_the_next_snapshot_delta() {
    const OLD_ROWS: usize = 600;
    let db = store::open_in_memory().expect("store");
    let old = (1..=OLD_ROWS).map(node).collect::<Vec<_>>();
    assert!(old.len() > 1);
    begin_commit_index(&db, "repo", "original").expect("original begin");
    append_indexed_commits(&db, "repo", "original", 0, &old).expect("original rows");
    finish_commit_index(&db, "repo", "original").expect("original finish");
    let original_nodes =
        store::get_repository_indexed_commit_nodes(&db, "repo").expect("original content").len();
    assert_eq!(original_nodes, old.len());

    begin_commit_index(&db, "repo", "shorter").expect("shorter begin");
    append_indexed_commits(&db, "repo", "shorter", 0, &old[..1]).expect("shorter row");
    finish_commit_index(&db, "repo", "shorter").expect("shorter finish");
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let mut cleanup_batches = 0;
    while !cancelled.load(std::sync::atomic::Ordering::Acquire) {
        let more =
            store::cleanup_commit_index_batch(&db, "repo", "shorter").expect("cleanup batch");
        cleanup_batches += 1;
        if !more {
            break;
        }
        cancelled.store(true, std::sync::atomic::Ordering::Release);
    }
    assert_eq!(cleanup_batches, 1);
    assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
    let members = store::get_commit_index_membership(&db, "repo", "shorter")
        .expect("membership after interrupted cleanup");
    assert_eq!(members.len(), 1);
    assert!(members.contains(&old[0].sha));

    let added = node(OLD_ROWS + 1);
    begin_commit_index(&db, "repo", "next").expect("next begin");
    append_indexed_commits(&db, "repo", "next", 0, &[added.clone(), old[0].clone()])
        .expect("next rows");
    finish_commit_index(&db, "repo", "next").expect("next finish");
    let next = store::get_commit_index_membership(&db, "repo", "next").expect("next membership");
    assert_eq!(next.len(), 2);
    assert!(next.contains(&added.sha));
    assert!(next.contains(&old[0].sha));
    let next_nodes =
        store::get_repository_indexed_commit_nodes(&db, "repo").expect("retained content").len();
    assert_eq!(next_nodes - original_nodes, 1);
}

#[test]
fn unchanged_membership_rebinds_completed_activity_without_recounting() {
    use shared_types::repository_insights::ActivityCommit;

    let db = store::open_in_memory().expect("store");
    let commits = [node(1), node(2)];
    assert!(!commits.is_empty());
    let activity = commits
        .iter()
        .map(|node| ActivityCommit {
            sha: node.sha.clone(),
            summary: node.summary.clone(),
            author: node.author.name.clone(),
            timestamp: node.committer.timestamp,
            additions: 0,
            deletions: 0,
        })
        .collect::<Vec<_>>();
    let members =
        commits.iter().map(|node| node.sha.clone()).collect::<std::collections::HashSet<_>>();
    assert_eq!(members.len(), commits.len());
    store::begin_repository_activity(&db, "repo", "before", 0).expect("begin counts");
    store::append_repository_activity(&db, "repo", "before", 0, activity.len(), &activity)
        .expect("counts");
    store::finish_repository_activity(&db, "repo", "before", activity.len() as u64, &members)
        .expect("finish counts");
    store::begin_repository_activity_lines(&db, "repo", "before", activity.len() as u64)
        .expect("begin lines");
    store::append_repository_activity_lines(&db, "repo", "before", 0, &activity).expect("lines");
    store::finish_repository_activity_lines(
        &db,
        "repo",
        "before",
        activity.len() as u64,
        || Ok(()),
    )
    .expect("finish lines");

    assert!(
        store::rebind_repository_activity_snapshot(
            &db,
            "repo",
            "before",
            "after",
            activity.len() as u64
        )
        .expect("rebind")
    );
    assert_eq!(
        store::begin_repository_activity(&db, "repo", "after", activity.len() as u64)
            .expect("reused counts"),
        (activity.len() as u64, true)
    );
    assert_eq!(
        store::begin_repository_activity_lines(&db, "repo", "after", activity.len() as u64)
            .expect("reused lines"),
        (activity.len() as u64, true)
    );
}

#[test]
fn fresh_store_activity_reads_return_typed_empty_state() {
    use shared_types::repository_insights::ActivitySelection;

    let directory = tempfile::tempdir().expect("store directory");
    let db = store::open_or_create(&directory.path().join("state.redb")).expect("fresh store");
    assert!(
        !store::commit_index_layout_is_complete(&db, "repo", "snapshot")
            .expect("absent commit index")
    );
    assert!(
        !store::repository_activity_ready(&db, "repo", "snapshot", 0).expect("absent activity")
    );
    assert!(
        store::get_repository_activity_days(&db, "repo", "snapshot", 0, 0)
            .expect("absent days")
            .is_none()
    );
    let selection = ActivitySelection {
        from_day: 0,
        through_day: 0,
        weekday: None,
        hour: None,
        offset: 0,
        limit: 1,
    };
    assert!(
        store::get_repository_activity_commits(&db, "repo", "snapshot", &selection)
            .expect("absent commits")
            .is_none()
    );
    begin_commit_index(&db, "repo", "snapshot").expect("begin history");
    finish_commit_index(&db, "repo", "snapshot").expect("finish history");
    assert!(
        !store::repository_activity_ready(&db, "repo", "snapshot", 0)
            .expect("history without activity")
    );
}

#[test]
fn repository_activity_cache_appends_once_and_replaces_stale_snapshots() {
    use shared_types::repository_insights::{ActivityCommit, ActivitySelection};

    const DAY: i64 = 86_400;
    let db = store::open_in_memory().expect("cache store");
    let commits = [
        ActivityCommit {
            sha: format!("{:040x}", 1),
            summary: "one".into(),
            author: "Author".into(),
            timestamp: DAY + 3_600,
            additions: 4,
            deletions: 2,
        },
        ActivityCommit {
            sha: format!("{:040x}", 2),
            summary: "two".into(),
            author: "Author".into(),
            timestamp: DAY + 7_200,
            additions: 9,
            deletions: 1,
        },
    ];
    assert_eq!(commits.len(), 2);
    assert_eq!(
        store::begin_repository_activity(&db, "repo", "first", 0).expect("begin"),
        (0, false)
    );
    assert_eq!(
        store::append_repository_activity(&db, "repo", "first", 0, 1, &commits[..1])
            .expect("first append"),
        1
    );
    let (partial_coverage, partial_days) =
        store::get_repository_activity_days(&db, "repo", "first", 1, 1)
            .expect("partial read")
            .expect("partial cache");
    assert_eq!(partial_coverage.indexed_count, 1);
    assert!(!partial_coverage.counts_complete);
    assert!(!partial_coverage.lines_complete);
    assert_eq!(partial_days.len(), 1);
    assert_eq!(partial_days[0].additions, 0);
    assert_eq!(
        store::append_repository_activity(&db, "repo", "first", 1, 1, &commits[1..])
            .expect("second append"),
        2
    );
    assert!(store::append_repository_activity(&db, "repo", "first", 1, 1, &commits[1..]).is_err());
    let members =
        commits.iter().map(|commit| commit.sha.clone()).collect::<std::collections::HashSet<_>>();
    assert_eq!(members.len(), commits.len());
    store::finish_repository_activity(&db, "repo", "first", 2, &members).expect("complete");
    assert_eq!(
        store::begin_repository_activity_lines(&db, "repo", "first", 2).expect("begin lines"),
        (0, false)
    );
    store::append_repository_activity_lines(&db, "repo", "first", 0, &commits)
        .expect("append lines");
    store::finish_repository_activity_lines(&db, "repo", "first", 2, || Ok(()))
        .expect("finish lines");
    assert_eq!(
        store::begin_repository_activity(&db, "repo", "first", 2).expect("resume"),
        (2, true)
    );
    let (coverage, days) = store::get_repository_activity_days(&db, "repo", "first", 1, 1)
        .expect("read")
        .expect("cache");
    assert_eq!(coverage.indexed_count, 2);
    assert!(coverage.counts_complete);
    assert!(coverage.lines_complete);
    assert_eq!(days.len(), 1);
    assert_eq!(days[0].commits, 2);
    assert_eq!(days[0].hours[1], 1);
    assert_eq!(days[0].hours[2], 1);
    assert_eq!(days[0].additions, 13);
    assert_eq!(days[0].deletions, 3);
    assert_eq!(days[0].largest.len(), 2);
    assert_eq!(days[0].largest[0].sha, commits[1].sha);
    let selection = ActivitySelection {
        from_day: 1,
        through_day: 1,
        weekday: None,
        hour: Some(2),
        offset: 0,
        limit: 1,
    };
    let matches = store::get_repository_activity_commits(&db, "repo", "first", &selection)
        .expect("selection")
        .expect("cache");
    assert_eq!(matches.commits.len(), 1);
    assert_eq!(matches.commits[0].sha, commits[1].sha);
    assert!(!matches.has_more);
    assert_eq!(
        store::begin_repository_activity(&db, "repo", "second", 0).expect("replace"),
        (0, false)
    );
    assert!(
        store::get_repository_activity_days(&db, "repo", "first", 1, 1)
            .expect("old read")
            .is_none()
    );
    assert!(
        store::get_repository_activity_days(&db, "repo", "second", 1, 1)
            .expect("building read")
            .is_none()
    );
    assert_eq!(
        store::append_repository_activity(&db, "repo", "second", 0, 1, &[])
            .expect("reuse old commit"),
        1
    );
    let retained = std::collections::HashSet::from([commits[1].sha.clone()]);
    assert_eq!(retained.len(), 1);
    store::finish_repository_activity(&db, "repo", "second", 1, &retained)
        .expect("reconcile rewrite");
    store::begin_repository_activity_lines(&db, "repo", "second", 1).expect("begin second lines");
    store::append_repository_activity_lines(&db, "repo", "second", 0, &commits[1..])
        .expect("append second lines");
    store::finish_repository_activity_lines(&db, "repo", "second", 1, || Ok(()))
        .expect("finish second lines");
    let (_, rebuilt) = store::get_repository_activity_days(&db, "repo", "second", 1, 1)
        .expect("new read")
        .expect("new cache");
    assert_eq!(rebuilt.len(), 1);
    assert_eq!(rebuilt[0].commits, 1);
    assert_eq!(rebuilt[0].largest[0].sha, commits[1].sha);
    let cleared = store::get_repository_activity_commits(&db, "repo", "second", &selection)
        .expect("cleared selection")
        .expect("new cache");
    assert_eq!(cleared.commits.len(), 1);
    let third = ActivityCommit {
        sha: format!("{:040x}", 3),
        summary: "third".into(),
        author: "Author".into(),
        timestamp: 2 * DAY + 10_800,
        additions: 5,
        deletions: 0,
    };
    assert_eq!(
        store::begin_repository_activity(&db, "repo", "third", 0).expect("advance"),
        (0, false)
    );
    let mut old_node = node(2);
    old_node.committer.timestamp = commits[1].timestamp;
    let mut new_node = node(3);
    new_node.committer.timestamp = third.timestamp;
    let nodes = [old_node, new_node];
    assert_eq!(nodes.len(), 2);
    let missing =
        store::missing_repository_activity(&db, "repo", "third", &nodes).expect("missing");
    assert_eq!(missing.len(), nodes.len());
    assert_eq!(missing, [false, true]);
    assert_eq!(
        store::append_repository_activity(
            &db,
            "repo",
            "third",
            0,
            nodes.len(),
            std::slice::from_ref(&third)
        )
        .expect("incremental append"),
        2
    );
    let members = std::collections::HashSet::from([commits[1].sha.clone(), third.sha.clone()]);
    assert_eq!(members.len(), 2);
    store::finish_repository_activity(&db, "repo", "third", 2, &members)
        .expect("incremental completion");
    store::begin_repository_activity_lines(&db, "repo", "third", 2).expect("begin third lines");
    store::append_repository_activity_lines(&db, "repo", "third", 0, &commits[1..])
        .expect("append retained lines");
    store::append_repository_activity_lines(&db, "repo", "third", 1, std::slice::from_ref(&third))
        .expect("append new lines");
    store::finish_repository_activity_lines(&db, "repo", "third", 2, || Ok(()))
        .expect("finish third lines");
    let (coverage, advanced) = store::get_repository_activity_days(&db, "repo", "third", 1, 2)
        .expect("advanced read")
        .expect("advanced cache");
    assert_eq!(coverage.indexed_count, 2);
    assert_eq!(advanced.len(), 2);
    assert_eq!(advanced[0].commits + advanced[1].commits, 2);
}

#[test]
fn line_cache_upgrade_preserves_complete_commit_counts_without_diff_work() {
    use bincode::Options;
    use redb::TableDefinition;
    use serde::Serialize;
    use sha2::{Digest, Sha256};
    use shared_types::repository_insights::ActivityCommit;

    #[derive(Serialize)]
    struct LegacyMeta {
        snapshot: String,
        indexed_count: u64,
        cached_count: u64,
        ready: bool,
    }

    const REPOSITORY: &str = "legacy-repo";
    const SNAPSHOT: &str = "snapshot";
    const META: TableDefinition<&[u8], &[u8]> = TableDefinition::new("repository_activity_meta_v1");
    let db = store::open_in_memory().expect("store");
    let commit = ActivityCommit {
        sha: format!("{:040x}", 1),
        summary: "one".into(),
        author: "Author".into(),
        timestamp: 86_400,
        additions: 7,
        deletions: 3,
    };
    store::begin_repository_activity(&db, REPOSITORY, SNAPSHOT, 0).expect("begin counts");
    store::append_repository_activity(
        &db,
        REPOSITORY,
        SNAPSHOT,
        0,
        1,
        std::slice::from_ref(&commit),
    )
    .expect("append counts");
    let members = std::collections::HashSet::from([commit.sha.clone()]);
    assert_eq!(members.len(), 1);
    store::finish_repository_activity(&db, REPOSITORY, SNAPSHOT, 1, &members)
        .expect("finish counts");
    let repository_key: [u8; 32] = Sha256::digest(REPOSITORY.as_bytes()).into();
    let legacy = LegacyMeta {
        snapshot: format!("non_merge_lines_v2:{SNAPSHOT}"),
        indexed_count: 1,
        cached_count: 1,
        ready: true,
    };
    let bytes = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .serialize(&legacy)
        .expect("encode legacy metadata");
    let write = db.begin_write().expect("write");
    write
        .open_table(META)
        .expect("metadata")
        .insert(repository_key.as_slice(), bytes.as_slice())
        .expect("legacy record");
    write.commit().expect("commit legacy metadata");
    assert_eq!(
        store::begin_repository_activity(&db, REPOSITORY, SNAPSHOT, 1).expect("resume counts"),
        (1, true)
    );
    let (coverage, days) = store::get_repository_activity_days(&db, REPOSITORY, SNAPSHOT, 1, 1)
        .expect("read counts")
        .expect("count cache");
    assert_eq!(days.len(), 1);
    assert_eq!(coverage.indexed_count, 1);
    assert!(coverage.counts_complete);
    assert_eq!(coverage.line_indexed_count, 0);
    assert!(!coverage.lines_complete);
    assert_eq!(days[0].commits, 1);
    assert_eq!(days[0].hours[0], 1);
    assert_eq!(days[0].additions, 0);
    assert_eq!(days[0].deletions, 0);
}

#[test]
fn pending_pinned_ranges_and_pin_eviction_preserve_the_current_layout() {
    use redb::{ReadableTableMetadata, TableDefinition};
    use sha2::Digest;
    let directory = tempfile::tempdir().expect("directory");
    let db = redb::Database::create(directory.path().join("index.redb")).expect("db");
    let nodes: Vec<_> = (0..4).map(node).collect();
    assert_eq!(nodes.len(), 4);
    begin_commit_index(&db, "repo", "snapshot").expect("begin");
    append_indexed_commits(&db, "repo", "snapshot", 0, &nodes).expect("append");
    finish_commit_index(&db, "repo", "snapshot").expect("finish");
    let pins = [&nodes[0].sha, &nodes[1].sha, &nodes[2].sha];
    assert_eq!(pins.len(), 3);
    let pending = store::get_commit_range_with_pin(&db, "repo", "snapshot", 0, 2, pins[0])
        .expect("pending range");
    assert!(pending.indexed_count > 0);
    assert!(pending.layout_pending);
    assert!(pending.nodes.is_empty());
    for pin in pins {
        let layouts = nodes
            .iter()
            .enumerate()
            .map(|(row, node)| shared_types::GraphLayoutRow {
                sha: node.sha.clone(),
                row,
                lane: 0,
                edges: Vec::new(),
            })
            .collect::<Vec<_>>();
        if pin == pins[0] {
            store::append_pinned_layout(&db, "repo", "snapshot", pin, 0, &layouts[..2], &[])
                .expect("first pinned batch");
            let partial = store::get_commit_range_with_pin(&db, "repo", "snapshot", 0, 4, pin)
                .expect("partial pinned range");
            assert_eq!(partial.nodes.len(), 2);
            assert!(partial.layout_pending);
            store::append_pinned_layout(&db, "repo", "snapshot", pin, 2, &layouts[2..], &[])
                .expect("second pinned batch");
        } else {
            store::append_pinned_layout(&db, "repo", "snapshot", pin, 0, &layouts, &[])
                .expect("pinned layout");
        }
    }
    let digest = sha2::Sha256::digest(b"repo");
    let bytes_before = {
        let read = db.begin_read().expect("read before eviction");
        let budgets = read
            .open_table(TableDefinition::<&[u8], u64>::new("commit_index_bytes_v3"))
            .expect("budgets");
        budgets.get(&digest[..]).expect("used").expect("entry").value()
    };
    let protected =
        [("snapshot".to_owned(), pins[2].to_owned()), ("snapshot".to_owned(), pins[0].to_owned())];
    store::evict_pinned_layouts_except_many(&db, "repo", &protected).expect("evict old pin");
    assert_eq!(
        store::get_pinned_layout_coverage(&db, "repo", "snapshot", pins[1]).expect("old coverage"),
        0
    );
    assert_eq!(
        store::get_pinned_layout_coverage(&db, "repo", "snapshot", pins[2])
            .expect("current coverage"),
        nodes.len() as u64
    );
    let current = store::get_commit_range_with_pin(&db, "repo", "snapshot", 0, 2, pins[2])
        .expect("current range");
    assert_eq!(current.nodes.len(), 2);
    assert!(!current.layout_pending);
    let read = db.begin_read().expect("read");
    let layouts = read
        .open_table(TableDefinition::<(&[u8], &[u8]), &[u8]>::new("commit_index_pin_layout_v2"))
        .expect("layouts");
    assert_eq!(layouts.len().expect("layout count"), (nodes.len() * 2) as u64);
    let budgets = read
        .open_table(TableDefinition::<&[u8], u64>::new("commit_index_bytes_v3"))
        .expect("budgets");
    let bytes_after = budgets.get(&digest[..]).expect("used").expect("entry").value();
    assert!(bytes_after < bytes_before);
}

#[test]
fn covered_pinned_rows_remain_pending_until_later_parent_edges_are_resolved() {
    let db = store::open_in_memory().expect("store");
    let mut nodes: Vec<_> = (0..3).map(node).collect();
    assert_eq!(nodes.len(), 3);
    assert!(!nodes.is_empty());
    let parent_sha = nodes[2].sha.clone();
    nodes[0].parents.push(parent_sha);
    begin_commit_index(&db, "repo", "snapshot").expect("begin");
    append_indexed_commits(&db, "repo", "snapshot", 0, &nodes).expect("append");
    finish_commit_index(&db, "repo", "snapshot").expect("finish");
    let pin = nodes[1].sha.as_str();
    let layouts: Vec<_> = nodes
        .iter()
        .enumerate()
        .map(|(row, node)| shared_types::GraphLayoutRow {
            sha: node.sha.clone(),
            row,
            lane: 0,
            edges: Vec::new(),
        })
        .collect();
    assert_eq!(layouts.len(), nodes.len());
    store::append_pinned_layout(&db, "repo", "snapshot", pin, 0, &layouts[..2], &[])
        .expect("first batch");
    let early =
        store::get_commit_range_with_pin(&db, "repo", "snapshot", 0, 2, pin).expect("early range");
    assert_eq!(early.nodes.len(), 2);
    assert!(early.layout[0].edges.is_empty());
    assert!(early.layout_pending);
    let edge = shared_types::GraphLayoutEdge {
        parent_sha: nodes[2].sha.clone(),
        parent_lane: 0,
        parent_row: 2,
    };
    store::append_pinned_layout(
        &db,
        "repo",
        "snapshot",
        pin,
        2,
        &layouts[2..],
        &[(0, edge.clone())],
    )
    .expect("parent batch");
    let final_range =
        store::get_commit_range_with_pin(&db, "repo", "snapshot", 0, 2, pin).expect("final range");
    assert_eq!(final_range.nodes.len(), 2);
    assert!(!final_range.layout_pending);
    assert_eq!(final_range.layout[0].edges.len(), 1);
    assert_eq!(final_range.layout[0].edges[0].parent_sha, edge.parent_sha);
}

#[test]
fn covered_pinned_rows_settle_while_indexing_continues() {
    let db = store::open_in_memory().expect("store");
    let nodes: Vec<_> = (0..2).map(node).collect();
    assert_eq!(nodes.len(), 2);
    begin_commit_index(&db, "repo", "snapshot").expect("begin");
    append_indexed_commits(&db, "repo", "snapshot", 0, &nodes).expect("append");
    let layouts: Vec<_> = nodes
        .iter()
        .enumerate()
        .map(|(row, node)| shared_types::GraphLayoutRow {
            sha: node.sha.clone(),
            row,
            lane: 0,
            edges: Vec::new(),
        })
        .collect();
    assert_eq!(layouts.len(), nodes.len());
    store::append_pinned_layout(&db, "repo", "snapshot", &nodes[0].sha, 0, &layouts, &[])
        .expect("pinned layout");
    let range = store::get_commit_range_with_pin(&db, "repo", "snapshot", 0, 2, &nodes[0].sha)
        .expect("covered range");
    assert!(!range.is_complete);
    assert_eq!(range.nodes.len(), nodes.len());
    assert!(!range.layout_pending);
}

#[test]
fn completed_membership_and_compact_layout_inputs_match_commits() {
    let db = store::open_in_memory().expect("store");
    let mut nodes: Vec<_> = (0..3).map(node).collect();
    assert_eq!(nodes.len(), 3);
    assert!(!nodes.is_empty());
    let parent_sha = nodes[2].sha.clone();
    nodes[0].parents.push(parent_sha);
    for node in &mut nodes {
        node.body = Some("x".repeat(1024));
    }
    begin_commit_index(&db, "repo", "snapshot").expect("begin");
    append_indexed_commits(&db, "repo", "snapshot", 0, &nodes).expect("append");
    assert!(store::get_commit_index_membership(&db, "repo", "snapshot").is_err());
    finish_commit_index(&db, "repo", "snapshot").expect("finish");
    let membership =
        store::get_commit_index_membership(&db, "repo", "snapshot").expect("membership");
    assert_eq!(membership.len(), nodes.len());
    assert!(!membership.is_empty());
    assert!(nodes.iter().all(|node| membership.contains(&node.sha)));
    let inputs = store::get_commit_layout_inputs(&db, "repo", "snapshot", 0, nodes.len() as u32)
        .expect("compact layout inputs");
    assert_eq!(inputs.len(), nodes.len());
    assert!(!inputs.is_empty());
    assert!(
        inputs
            .iter()
            .zip(nodes.iter())
            .all(|((sha, parents), node)| sha == &node.sha && parents == &node.parents)
    );
}

#[test]
fn ranges_are_nonempty_ordered_and_repository_isolated() {
    let directory = tempfile::tempdir().expect("directory");
    let db = redb::Database::create(directory.path().join("index.redb")).expect("db");
    assert!(get_commit_index_status(&db, "a").expect("status").is_none());
    begin_commit_index(&db, "a", "one").expect("begin a");
    begin_commit_index(&db, "b", "one").expect("begin b");
    let nodes: Vec<_> = (0..8).map(node).collect();
    append_indexed_commits(&db, "a", "one", 0, &nodes).expect("append a");
    append_indexed_commits(&db, "b", "one", 0, &[node(99)]).expect("append b");
    let range = get_commit_range(&db, "a", "one", 3, 3).expect("range");
    assert_eq!(range.nodes.len(), 3);
    assert_eq!(range.nodes[0].sha, nodes[3].sha);
    assert_eq!(range.nodes[2].sha, nodes[5].sha);
    assert_eq!(range.indexed_count, 8);
    assert!(!range.is_complete);
    assert_eq!(get_commit_range(&db, "b", "one", 0, 3).expect("b").nodes[0].sha, node(99).sha);
    assert!(get_commit_range(&db, "a", "one", 100, 1).expect("unindexed").nodes.is_empty());
}

#[test]
fn new_snapshot_hides_old_rows_and_rejects_old_writers_and_readers() {
    let directory = tempfile::tempdir().expect("directory");
    let db = redb::Database::create(directory.path().join("index.redb")).expect("db");
    begin_commit_index(&db, "a", "old").expect("begin");
    append_indexed_commits(&db, "a", "old", 0, &[node(1), node(2)]).expect("append");
    finish_commit_index(&db, "a", "old").expect("finish");
    begin_commit_index(&db, "a", "new").expect("reset");
    assert!(get_commit_range(&db, "a", "old", 0, 2).is_err());
    assert!(append_indexed_commits(&db, "a", "old", 0, &[node(3)]).is_err());
    assert!(finish_commit_index(&db, "a", "old").is_err());
    append_indexed_commits(&db, "a", "new", 0, &[node(3)]).expect("new row");
    let range = get_commit_range(&db, "a", "new", 0, 2).expect("range");
    assert_eq!(range.nodes.len(), 1);
    assert_eq!(range.nodes[0].sha, node(3).sha);
    assert_eq!(range.indexed_count, 1);
}

#[test]
fn partial_index_reopens_and_rejects_nonsequential_or_oversized_requests() {
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("index.redb");
    {
        let db = redb::Database::create(&path).expect("db");
        begin_commit_index(&db, "a", "one").expect("begin");
        append_indexed_commits(&db, "a", "one", 0, &[node(1)]).expect("append");
        assert_eq!(begin_commit_index(&db, "a", "one").expect("resume begin").indexed_count, 1);
        assert!(append_indexed_commits(&db, "a", "one", 0, &[node(2)]).is_err());
        assert!(append_indexed_commits(&db, "a", "one", 1, &[]).is_err());
        assert!(append_indexed_commits(&db, "a", "one", 1, &vec![node(2); 10_001]).is_err());
        assert!(get_commit_range(&db, "a", "one", 0, 5_001).is_err());
        assert!(get_commit_range(&db, "a", "one", 0, 0).is_err());
    }
    let db = redb::Database::open(&path).expect("reopen");
    let status = get_commit_index_status(&db, "a").expect("status").expect("present");
    assert_eq!(status.indexed_count, 1);
    assert!(!status.is_complete);
    assert_eq!(get_commit_range(&db, "a", "one", 0, 2).expect("range").nodes.len(), 1);
    append_indexed_commits(&db, "a", "one", 1, &[node(2)]).expect("resume");
    assert!(finish_commit_index(&db, "a", "one").expect("finish").is_complete);
    assert!(append_indexed_commits(&db, "a", "one", 2, &[node(3)]).is_err());
}

#[test]
fn digest_and_cache_capacity_are_bounded_without_changing_durable_schema() {
    assert_eq!(
        store::commit_index_identity(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(store::commit_index_identity(&vec![b'x'; 100_000]).len(), 64);
    let directory = tempfile::tempdir().expect("directory");
    let db = redb::Database::create(directory.path().join("index.redb")).expect("db");
    for index in 0..store::COMMIT_INDEX_MAX_NAMESPACES {
        let repo = format!("repo-{index}");
        let commit = node(index as usize);
        begin_commit_index(&db, &repo, "s").expect("bounded namespace");
        append_indexed_commits(&db, &repo, "s", 0, std::slice::from_ref(&commit))
            .expect("incomplete population");
        let activity = shared_types::repository_insights::ActivityCommit {
            sha: commit.sha.clone(),
            summary: commit.summary.clone(),
            author: "Author".into(),
            timestamp: commit.committer.timestamp,
            additions: 1,
            deletions: 0,
        };
        store::begin_repository_activity(&db, &repo, "s", 0).expect("activity begin");
        store::append_repository_activity(&db, &repo, "s", 0, 1, &[activity])
            .expect("activity append");
        let membership = std::collections::HashSet::from([commit.sha]);
        assert_eq!(membership.len(), 1);
        store::finish_repository_activity(&db, &repo, "s", 1, &membership)
            .expect("activity complete");
    }
    begin_commit_index(&db, "overflow", "s").expect("incomplete namespace evicted");
    let mut evicted = Vec::new();
    for index in 0..store::COMMIT_INDEX_MAX_NAMESPACES {
        let repo = format!("repo-{index}");
        if get_commit_index_status(&db, &repo).expect("status").is_none() {
            evicted.push(repo);
        }
    }
    assert_eq!(evicted.len(), 1);
    assert!(
        store::get_repository_activity_days(&db, &evicted[0], "s", 0, 0)
            .expect("evicted activity")
            .is_none()
    );
    let survivors = (0..store::COMMIT_INDEX_MAX_NAMESPACES)
        .map(|index| format!("repo-{index}"))
        .filter(|repo| !evicted.contains(repo))
        .collect::<Vec<_>>();
    assert_eq!(survivors.len() as u64, store::COMMIT_INDEX_MAX_NAMESPACES - 1);
    for repo in survivors {
        assert!(
            store::get_repository_activity_days(&db, &repo, "s", 0, 0)
                .expect("retained activity")
                .is_some()
        );
    }
    assert!(append_indexed_commits(&db, &evicted[0], "s", 1, &[node(1)]).is_err());
    assert!(finish_commit_index(&db, &evicted[0], "s").is_err());
    append_indexed_commits(&db, "overflow", "s", 0, &[node(2)]).expect("new namespace usable");
}

#[test]
fn byte_budget_refusal_is_atomic_and_oversized_nodes_are_rejected() {
    use redb::TableDefinition;
    let directory = tempfile::tempdir().expect("directory");
    let db = redb::Database::create(directory.path().join("index.redb")).expect("db");
    begin_commit_index(&db, "repo", "s").expect("begin");
    let mut oversized = node(1);
    oversized.body = Some("x".repeat(MAX_NODE_JSON_BYTES));
    assert!(append_indexed_commits(&db, "repo", "s", 0, &[oversized]).is_err());
    let mut exactly_at_limit = node(2);
    exactly_at_limit.body = Some(String::new());
    let empty_body_size = serde_json::to_vec(&exactly_at_limit).expect("JSON").len();
    exactly_at_limit.body = Some("x".repeat(MAX_NODE_JSON_BYTES - empty_body_size));
    assert_eq!(serde_json::to_vec(&exactly_at_limit).expect("JSON").len(), MAX_NODE_JSON_BYTES);
    begin_commit_index(&db, "boundary", "s").expect("begin boundary");
    append_indexed_commits(&db, "boundary", "s", 0, &[exactly_at_limit])
        .expect("accept node at JSON byte limit");
    let write = db.begin_write().expect("write");
    {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(b"repo");
        let mut bytes = write
            .open_table(TableDefinition::<&[u8], u64>::new("commit_index_bytes_v3"))
            .expect("budget");
        bytes.insert(&digest[..], store::COMMIT_INDEX_MAX_BYTES).expect("near capacity fixture");
    }
    write.commit().expect("commit fixture");
    assert!(append_indexed_commits(&db, "repo", "s", 0, &[node(1)]).is_err());
    assert_eq!(
        get_commit_index_status(&db, "repo").expect("status").expect("exists").indexed_count,
        0
    );
    begin_commit_index(&db, "repo", "replacement").expect("reset budget");
    assert!(append_indexed_commits(&db, "repo", "replacement", 0, &[node(2)]).is_err());
}

#[test]
fn replaced_snapshot_physically_removes_stale_tail() {
    use redb::{ReadableTableMetadata, TableDefinition};
    let directory = tempfile::tempdir().expect("directory");
    let db = redb::Database::create(directory.path().join("index.redb")).expect("db");
    begin_commit_index(&db, "neighbor", "stable").expect("neighbor");
    append_indexed_commits(&db, "neighbor", "stable", 0, &[node(8), node(9)])
        .expect("neighbor rows");
    begin_commit_index(&db, "repo", "old").expect("begin");
    append_indexed_commits(&db, "repo", "old", 0, &[node(1), node(2), node(3)])
        .expect("three rows");
    begin_commit_index(&db, "repo", "new").expect("replace");
    append_indexed_commits(&db, "repo", "new", 0, &[node(4)]).expect("one row");
    finish_commit_index(&db, "repo", "new").expect("finish");
    while store::cleanup_commit_index_batch(&db, "repo", "new").expect("bounded cleanup") {}
    let read = db.begin_read().expect("read");
    let rows = read
        .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_v3"))
        .expect("rows");
    assert_eq!(rows.len().expect("physical row count"), 3);
    assert_eq!(
        get_commit_range(&db, "neighbor", "stable", 0, 2)
            .expect("unrelated namespace retained")
            .nodes
            .len(),
        2
    );
}

#[test]
fn sequential_range_refuses_missing_middle_and_tail_rows() {
    use redb::{ReadableTableMetadata, TableDefinition};
    use sha2::{Digest, Sha256};
    let directory = tempfile::tempdir().expect("directory");
    let db = redb::Database::create(directory.path().join("index.redb")).expect("db");
    begin_commit_index(&db, "repo", "s").expect("begin");
    append_indexed_commits(&db, "repo", "s", 0, &[node(1), node(2), node(3)]).expect("population");
    let origin = store::get_commit_index_row_origin(&db, "repo")
        .expect("row origin")
        .expect("stored origin");
    let digest = Sha256::digest(b"repo");
    let write = db.begin_write().expect("write");
    {
        let mut rows = write
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_v3"))
            .expect("rows");
        assert!(rows.len().expect("row population") > 2);
        assert!(rows.remove((&digest[..], origin + 1)).expect("remove middle").is_some());
    }
    write.commit().expect("corrupt fixture");
    assert!(get_commit_range(&db, "repo", "s", 0, 3).is_err());
    assert!(get_commit_range(&db, "repo", "s", 0, 2).is_err());
    assert_eq!(get_commit_range(&db, "repo", "s", 2, 1).expect("surviving row").nodes.len(), 1);
    let write = db.begin_write().expect("write tail");
    {
        let mut rows = write
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_v3"))
            .expect("rows");
        assert!(rows.len().expect("tail population") > 1);
        assert!(rows.remove((&digest[..], origin + 2)).expect("remove tail").is_some());
    }
    write.commit().expect("corrupt tail fixture");
    assert!(get_commit_range(&db, "repo", "s", 2, 1).is_err());
    assert!(get_commit_range(&db, "repo", "s", 100, 1).expect("beyond end").nodes.is_empty());
}

#[test]
fn json_bounded_ranges_return_ordered_prefixes_and_preserve_metadata() {
    let directory = tempfile::tempdir().expect("directory");
    let db = redb::Database::create(directory.path().join("index.redb")).expect("db");
    begin_commit_index(&db, "large", "snapshot").expect("begin");
    let nodes: Vec<_> = (0..32)
        .map(|index| {
            let mut commit = node(index);
            commit.body = Some("\"\\\n".repeat(100_000));
            commit
        })
        .collect();
    append_indexed_commits(&db, "large", "snapshot", 0, &nodes).expect("append");
    finish_commit_index(&db, "large", "snapshot").expect("finish");
    let first = get_commit_range(&db, "large", "snapshot", 0, 32).expect("prefix");
    assert!(!first.nodes.is_empty());
    assert!(first.nodes.len() < nodes.len());
    assert!(serde_json::to_vec(&first).expect("JSON").len() <= 16 * 1024 * 1024);
    assert_eq!(first.indexed_count, 32);
    assert!(first.is_complete);
    let next = first.nodes.len() as u64;
    let second = get_commit_range(&db, "large", "snapshot", next, 32).expect("remaining");
    assert_eq!(second.start, next);
    assert_eq!(second.indexed_count, 32);
    assert!(second.is_complete);
    assert!(serde_json::to_vec(&second).expect("JSON").len() <= 16 * 1024 * 1024);
    let actual: Vec<_> = first.nodes.into_iter().chain(second.nodes).collect();
    assert_eq!(
        serde_json::to_value(actual).expect("actual"),
        serde_json::to_value(nodes).expect("expected")
    );
}

#[test]
fn positions_are_snapshot_scoped_and_a_cold_or_legacy_index_is_not_ready_rather_than_an_error() {
    use redb::TableDefinition;
    use sha2::{Digest, Sha256};
    const POPULATION: usize = 5_002;
    let directory = tempfile::tempdir().expect("directory");
    let db = redb::Database::create(directory.path().join("index.redb")).expect("db");
    let never_begun = lookup(&db, "repo", "one", &node(1).sha);
    assert_eq!(never_begun, store::CommitPosition::NotReady);
    begin_commit_index(&db, "repo", "one").expect("begin");
    assert_eq!(lookup(&db, "repo", "one", &node(1).sha), store::CommitPosition::Absent);
    let nodes: Vec<_> = (0..POPULATION).map(node).collect();
    assert_eq!(nodes.len(), POPULATION);
    append_indexed_commits(&db, "repo", "one", 0, &nodes).expect("append");
    assert_eq!(
        lookup(&db, "repo", "one", &node(POPULATION - 1).sha),
        store::CommitPosition::Found(POPULATION as u64 - 1)
    );
    assert_eq!(lookup(&db, "repo", "one", &node(9_999).sha), store::CommitPosition::Absent);
    assert_eq!(lookup(&db, "repo", "stale", &node(1).sha), store::CommitPosition::NotReady);
    let digest = Sha256::digest(b"repo");
    let positions = TableDefinition::<(&[u8], &str), u64>::new("commit_index_positions_v3");
    let write = db.begin_write().expect("uncovered write");
    {
        let mut table = write.open_table(positions).expect("positions");
        table.insert((&digest[..], ""), 0).expect("uncovered sentinel");
    }
    write.commit().expect("uncovered fixture");
    assert_eq!(lookup(&db, "repo", "one", &node(9_999).sha), store::CommitPosition::NotReady);
    let write = db.begin_write().expect("legacy write");
    write.delete_table(positions).expect("remove additive table");
    write.commit().expect("legacy fixture");
    assert_eq!(lookup(&db, "repo", "one", &node(5_001).sha), store::CommitPosition::NotReady);
    begin_commit_index(&db, "repo", "two").expect("reset");
    append_indexed_commits(&db, "repo", "two", 0, &[node(7)]).expect("new generation");
    assert_eq!(position(&db, "repo", "two", &node(5_001).sha), None);
    assert_eq!(position(&db, "repo", "two", &node(7).sha), Some(0));
    assert_eq!(lookup(&db, "repo", "one", &node(7).sha), store::CommitPosition::NotReady);
}

#[test]
fn finishing_a_shorter_index_removes_reverse_tail_and_its_byte_charge() {
    use bincode::Options;
    use redb::TableDefinition;
    use sha2::{Digest, Sha256};
    let directory = tempfile::tempdir().expect("directory");
    let db = redb::Database::create(directory.path().join("index.redb")).expect("db");
    begin_commit_index(&db, "repo", "s").expect("begin");
    let nodes: Vec<_> = (0..3).map(node).collect();
    append_indexed_commits(&db, "repo", "s", 0, &nodes).expect("append");
    let digest = Sha256::digest(b"repo");
    let write = db.begin_write().expect("truncate metadata");
    {
        let mut metadata = write
            .open_table(TableDefinition::<&[u8], &[u8]>::new("commit_repo_index_meta_v3"))
            .expect("metadata");
        let status = shared_types::CommitIndexStatus {
            snapshot: "s".into(),
            indexed_count: 1,
            is_complete: false,
        };
        let bytes = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(&status)
            .expect("encode");
        metadata.insert(&digest[..], bytes.as_slice()).expect("short population");
    }
    write.commit().expect("fixture");
    finish_commit_index(&db, "repo", "s").expect("finish");
    while store::cleanup_commit_index_batch(&db, "repo", "s").expect("bounded cleanup") {}
    assert_eq!(position(&db, "repo", "s", &node(2).sha), None);
    assert_eq!(position(&db, "repo", "s", &node(0).sha), Some(0));
    let read = db.begin_read().expect("read");
    let positions = read
        .open_table(TableDefinition::<(&[u8], &str), u64>::new("commit_index_positions_v3"))
        .expect("positions");
    assert_eq!(positions.get((&digest[..], "")).expect("coverage").expect("marker").value(), 1);
    let budget = read
        .open_table(TableDefinition::<&[u8], u64>::new("commit_index_bytes_v3"))
        .expect("budget");
    let range = get_commit_range(&db, "repo", "s", 0, 1).expect("remaining range");
    assert_eq!(range.layout.len(), 1);
    let retained_content = nodes
        .iter()
        .map(|node| {
            bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .serialized_size(node)
                .expect("content size")
                + node.sha.len() as u64
                + 40
        })
        .sum::<u64>();
    assert!(retained_content > 0);
    let expected = retained_content
        + nodes[0].sha.len() as u64
        + bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialized_size(&range.layout[0])
            .expect("layout size")
        + nodes[0].sha.len() as u64
        + 40;
    assert_eq!(budget.get(&digest[..]).expect("used").expect("entry").value(), expected);
}

#[test]
fn reset_reuses_physical_rows_and_cleanup_is_bounded_and_restartable() {
    use redb::{ReadableTableMetadata, TableDefinition};
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("index.redb");
    let db = redb::Database::create(&path).expect("db");
    begin_commit_index(&db, "repo", "old").expect("begin");
    append_indexed_commits(&db, "repo", "old", 0, &(0..700).map(node).collect::<Vec<_>>())
        .expect("old rows");
    let mut checkpoints = 0;
    store::begin_commit_index_with_checkpoint(&db, "repo", "new", || {
        checkpoints += 1;
        Ok(())
    })
    .expect("logical reset");
    assert_eq!(checkpoints, 2);
    {
        let read = db.begin_read().expect("read");
        let rows = read
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_v3"))
            .expect("rows");
        assert_eq!(rows.len().expect("physical rows"), 700);
    }
    assert!(get_commit_range(&db, "repo", "old", 0, 1).is_err());
    assert!(get_commit_range(&db, "repo", "new", 0, 1).expect("empty generation").nodes.is_empty());
    append_indexed_commits(&db, "repo", "new", 0, &[node(999)]).expect("replace first");
    assert_eq!(position(&db, "repo", "new", &node(0).sha), None);
    assert_eq!(position(&db, "repo", "new", &node(699).sha), None);
    finish_commit_index(&db, "repo", "new").expect("publish completion");
    assert!(store::cleanup_commit_index_batch(&db, "repo", "new").expect("first batch"));
    {
        let read = db.begin_read().expect("read");
        let rows = read
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_v3"))
            .expect("rows");
        assert_eq!(rows.len().expect("bounded deletion"), 444);
    }
    drop(db);
    let db = redb::Database::open(path).expect("reopen");
    assert!(begin_commit_index(&db, "repo", "new").expect("resume complete").is_complete);
    while store::cleanup_commit_index_batch(&db, "repo", "new").expect("resume cleanup") {}
    let read = db.begin_read().expect("read");
    let rows = read
        .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_v3"))
        .expect("rows");
    assert_eq!(rows.len().expect("reclaimed"), 1);
    assert_eq!(
        get_commit_range(&db, "repo", "new", 0, 1).expect("new row").nodes[0].sha,
        node(999).sha
    );
}

const SCAN_WINDOW_ROWS: usize = 12;
const SCAN_GAP_ROW: usize = 5;

fn seeded_scan_store() -> (store::StoreHandle, Vec<CommitNode>, u64) {
    let db = store::open_in_memory().expect("store");
    let nodes = (1..=SCAN_WINDOW_ROWS).map(node).collect::<Vec<_>>();
    begin_commit_index(&db, "repo", "snapshot").expect("begin");
    append_indexed_commits(&db, "repo", "snapshot", 0, &nodes).expect("append");
    finish_commit_index(&db, "repo", "snapshot").expect("finish");
    let origin = store::get_commit_index_row_origin(&db, "repo")
        .expect("row origin")
        .expect("stored origin");
    (db, nodes, origin)
}

#[test]
fn a_scanned_window_equals_the_single_row_reads_at_every_offset() {
    let (db, nodes, _) = seeded_scan_store();
    let mut compared = 0;
    for start in 0..nodes.len() {
        let window =
            get_commit_range(&db, "repo", "snapshot", start as u64, 4).expect("window range");
        assert_eq!(window.nodes.len(), (nodes.len() - start).min(4));
        for (offset, node) in window.nodes.iter().enumerate() {
            let single = get_commit_range(&db, "repo", "snapshot", (start + offset) as u64, 1)
                .expect("single range");
            assert_eq!(single.nodes.len(), 1);
            assert_eq!(single.nodes[0].sha, node.sha);
            assert_eq!(single.layout[0].row, window.layout[offset].row);
            assert_eq!(node.sha, nodes[start + offset].sha);
            compared += 1;
        }
    }
    assert!(compared >= nodes.len());
}

#[test]
fn a_window_over_a_missing_row_fails_with_the_missing_row_error() {
    use redb::TableDefinition;
    use sha2::{Digest, Sha256};

    let (db, nodes, origin) = seeded_scan_store();
    let repository = Sha256::digest(b"repo");
    let write = db.begin_write().expect("write");
    {
        let mut rows = write
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_v3"))
            .expect("rows");
        let gap = origin + SCAN_GAP_ROW as u64;
        assert!(rows.remove((&repository[..], gap)).expect("remove row").is_some());
    }
    write.commit().expect("commit corruption");
    let error = get_commit_range(&db, "repo", "snapshot", 0, nodes.len() as u32)
        .expect_err("window across the gap");
    assert!(
        matches!(&error, shared_errors::Error::Store { detail, .. } if detail == "commit index row is missing"),
        "{error}"
    );
    let before = get_commit_range(&db, "repo", "snapshot", 0, SCAN_GAP_ROW as u32)
        .expect("window before the gap");
    assert_eq!(before.nodes.len(), SCAN_GAP_ROW);
}

#[test]
fn a_window_over_a_missing_layout_fails_with_the_missing_layout_error() {
    use redb::TableDefinition;
    use sha2::{Digest, Sha256};

    let (db, nodes, origin) = seeded_scan_store();
    let repository = Sha256::digest(b"repo");
    let write = db.begin_write().expect("write");
    {
        let mut layouts = write
            .open_table(TableDefinition::<(&[u8], u64), &[u8]>::new("commit_index_layout_v2"))
            .expect("layouts");
        let gap = origin + SCAN_GAP_ROW as u64;
        assert!(layouts.remove((&repository[..], gap)).expect("remove layout").is_some());
    }
    write.commit().expect("commit corruption");
    let error = get_commit_range(&db, "repo", "snapshot", 0, nodes.len() as u32)
        .expect_err("window across the gap");
    assert!(
        matches!(&error, shared_errors::Error::Store { detail, .. } if detail == "commit index layout is missing"),
        "{error}"
    );
}
