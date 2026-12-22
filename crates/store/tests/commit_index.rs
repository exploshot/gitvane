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

fn lookup(
    db: &store::StoreHandle,
    repo_id: &str,
    snapshot: &str,
    sha: &str,
) -> store::CommitPosition {
    store::get_commit_position(db, repo_id, snapshot, sha).expect("position lookup")
}

fn position(db: &store::StoreHandle, repo_id: &str, snapshot: &str, sha: &str) -> Option<u64> {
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
fn pending_pinned_ranges_and_pin_eviction_preserve_the_current_layout() {
    use redb::{ReadableTableMetadata, TableDefinition};
    use sha2::Digest;
    let directory = tempfile::tempdir().expect("directory");
    let db = store::StoreHandle::from(
        redb::Database::create(directory.path().join("index.redb")).expect("db"),
    );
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
fn new_snapshot_hides_old_rows_and_rejects_old_writers_and_readers() {
    let directory = tempfile::tempdir().expect("directory");
    let db = store::StoreHandle::from(
        redb::Database::create(directory.path().join("index.redb")).expect("db"),
    );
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
        let db = store::StoreHandle::from(redb::Database::create(&path).expect("db"));
        begin_commit_index(&db, "a", "one").expect("begin");
        append_indexed_commits(&db, "a", "one", 0, &[node(1)]).expect("append");
        assert_eq!(begin_commit_index(&db, "a", "one").expect("resume begin").indexed_count, 1);
        assert!(append_indexed_commits(&db, "a", "one", 0, &[node(2)]).is_err());
        assert!(append_indexed_commits(&db, "a", "one", 1, &[]).is_err());
        assert!(append_indexed_commits(&db, "a", "one", 1, &vec![node(2); 10_001]).is_err());
        assert!(get_commit_range(&db, "a", "one", 0, 5_001).is_err());
        assert!(get_commit_range(&db, "a", "one", 0, 0).is_err());
    }
    let db = store::StoreHandle::from(redb::Database::open(&path).expect("reopen"));
    let status = get_commit_index_status(&db, "a").expect("status").expect("present");
    assert_eq!(status.indexed_count, 1);
    assert!(!status.is_complete);
    assert_eq!(get_commit_range(&db, "a", "one", 0, 2).expect("range").nodes.len(), 1);
    append_indexed_commits(&db, "a", "one", 1, &[node(2)]).expect("resume");
    assert!(finish_commit_index(&db, "a", "one").expect("finish").is_complete);
    assert!(append_indexed_commits(&db, "a", "one", 2, &[node(3)]).is_err());
}

#[test]
fn byte_budget_refusal_is_atomic_and_oversized_nodes_are_rejected() {
    use redb::TableDefinition;
    let directory = tempfile::tempdir().expect("directory");
    let db = store::StoreHandle::from(
        redb::Database::create(directory.path().join("index.redb")).expect("db"),
    );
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
fn positions_are_snapshot_scoped_and_a_cold_or_legacy_index_is_not_ready_rather_than_an_error() {
    use redb::TableDefinition;
    use sha2::{Digest, Sha256};
    const POPULATION: usize = 5_002;
    let directory = tempfile::tempdir().expect("directory");
    let db = store::StoreHandle::from(
        redb::Database::create(directory.path().join("index.redb")).expect("db"),
    );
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

const SCAN_WINDOW_ROWS: usize = 12;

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
