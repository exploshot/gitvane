use engine_shared::{IncrementalGraphLayout, layout_commits};
use shared_types::{CommitNode, Signature};
use std::collections::HashSet;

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

fn persist(db: &store::StoreHandle, nodes: &[CommitNode], pin: Option<&str>) -> Option<Vec<usize>> {
    assert!(nodes.len() > INDEX_CHUNK);
    let shas = nodes.iter().map(|node| node.sha.clone()).collect::<HashSet<_>>();
    assert_eq!(shas.len(), nodes.len());
    let mut layout = IncrementalGraphLayout::default();
    let mut pinned = IncrementalGraphLayout::with_pin(pin);
    let mut early_lanes = None;
    store::begin_commit_index(db, "repo", "snapshot").expect("begin");
    for (chunk, batch) in nodes.chunks(INDEX_CHUNK).enumerate() {
        let start = (chunk * INDEX_CHUNK) as u64;
        let (rows, edges) =
            layout.push_batch(start, batch, &|sha| Ok(shas.contains(sha))).expect("layout");
        store::append_indexed_commits(db, "repo", "snapshot", start, batch, &rows, &edges)
            .expect("append");
        if let Some(pin) = pin {
            let (rows, edges) = pinned
                .push_batch(start, batch, &|sha| Ok(shas.contains(sha)))
                .expect("pinned layout");
            store::append_pinned_layout(db, "repo", "snapshot", pin, start, &rows, &edges)
                .expect("append pinned");
        }
        if chunk == 0 {
            let early = store::get_commit_range(db, "repo", "snapshot", 0, 1).expect("early");
            assert_eq!(early.nodes.len(), 1);
            assert_eq!(early.layout.len(), 1);
            assert!(!early.is_complete);
            if let Some(pin) = pin {
                let pinned_early = store::get_commit_range_with_pin(
                    db,
                    "repo",
                    "snapshot",
                    0,
                    INDEX_CHUNK as u32,
                    pin,
                )
                .expect("pinned before pin row");
                assert_eq!(pinned_early.layout.len(), INDEX_CHUNK);
                assert_eq!(pinned_early.layout[0].lane, 1);
                assert!(pinned_early.layout_pending);
                assert!(pinned_early.layout[INDEX_CHUNK - 1].edges.is_empty());
                early_lanes = Some(pinned_early.layout.iter().map(|row| row.lane).collect());
            }
        }
    }
    store::finish_commit_index(db, "repo", "snapshot").expect("finish");
    early_lanes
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
    let db = store::StoreHandle::from(redb::Database::create(&path).expect("db"));
    assert!(persist(&db, &nodes, None).is_none());
    drop(db);
    let db = store::StoreHandle::from(redb::Database::open(&path).expect("reopen"));
    let expected = layout_commits(&nodes, None);
    assert_eq!(expected.len(), nodes.len());
    let first = store::get_commit_range(&db, "repo", "snapshot", 0, 8).expect("first");
    let second = store::get_commit_range(&db, "repo", "snapshot", 8, 8).expect("second");
    let actual = first.layout.into_iter().chain(second.layout).collect::<Vec<_>>();
    assert_eq!(actual.len(), nodes.len());
    assert_eq!(actual, expected);
}
