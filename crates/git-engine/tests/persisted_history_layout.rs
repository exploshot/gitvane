use std::collections::HashSet;

use git_engine::{layout_commits, IncrementalGraphLayout};
use shared_types::{CommitNode, Signature};

const INDEX_CHUNK: usize = 8;

fn node(sha: usize, parents: &[usize]) -> CommitNode {
    let signature = Signature {
        name: "Fixture".into(),
        email: "fixture@example.test".into(),
        timestamp: sha as i64,
        offset_minutes: 0,
    };
    CommitNode {
        sha: format!("{sha:040x}"),
        parents: parents.iter().map(|parent| format!("{parent:040x}")).collect(),
        author: signature.clone(),
        committer: signature,
        summary: format!("commit {sha}"),
        body: None,
    }
}

fn persist(db: &store::StoreHandle, nodes: &[CommitNode]) {
    assert!(nodes.len() > INDEX_CHUNK);
    let shas = nodes.iter().map(|node| node.sha.clone()).collect::<HashSet<_>>();
    assert_eq!(shas.len(), nodes.len());
    let mut layout = IncrementalGraphLayout::default();
    store::begin_commit_index(db, "repo", "snapshot").expect("begin");
    for (chunk, batch) in nodes.chunks(INDEX_CHUNK).enumerate() {
        let start = (chunk * INDEX_CHUNK) as u64;
        let (rows, edges) =
            layout.push_batch(start, batch, &|sha| Ok(shas.contains(sha))).expect("layout");
        store::append_indexed_commits(db, "repo", "snapshot", start, batch, &rows, &edges)
            .expect("append");
        if chunk == 0 {
            let early = store::get_commit_range(db, "repo", "snapshot", 0, 1).expect("early");
            assert_eq!(early.nodes.len(), 1);
            assert_eq!(early.layout.len(), 1);
            assert!(!early.is_complete);
        }
    }
    store::finish_commit_index(db, "repo", "snapshot").expect("finish");
}

#[test]
fn persisted_lanes_and_edges_equal_snapshot_layout_across_batches() {
    let nodes = vec![
        node(11, &[10, 9]),
        node(10, &[8]),
        node(9, &[8]),
        node(8, &[7]),
        node(7, &[6, 5]),
        node(6, &[4]),
        node(5, &[4]),
        node(4, &[3]),
        node(3, &[2]),
        node(2, &[1]),
        node(1, &[]),
    ];
    assert!(nodes.len() > INDEX_CHUNK);
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("history.redb");
    let db = redb::Database::create(&path).expect("db");
    persist(&db, &nodes);
    drop(db);
    let db = redb::Database::open(&path).expect("reopen");
    let expected = layout_commits(&nodes, None);
    assert_eq!(expected.len(), nodes.len());
    let first = store::get_commit_range(&db, "repo", "snapshot", 0, 8).expect("first");
    let second = store::get_commit_range(&db, "repo", "snapshot", 8, 8).expect("second");
    let actual = first.layout.into_iter().chain(second.layout).collect::<Vec<_>>();
    assert_eq!(actual.len(), nodes.len());
    assert_eq!(actual, expected);
}
