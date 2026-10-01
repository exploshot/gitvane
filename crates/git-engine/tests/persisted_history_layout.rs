use std::collections::HashSet;
use std::time::{Duration, Instant};

use git_engine::{IncrementalGraphLayout, layout_commits};
use shared_types::{CommitNode, Signature};

const INDEX_CHUNK: usize = 8;
const SMALL_FANOUT: usize = 512;
const LARGE_FANOUT: usize = 8192;
const MAX_FANOUT_TIME_SCALE: u32 = 48;
const FANOUT_MEASUREMENT_REPETITIONS: usize = 7;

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

fn measure_fanout_layout(parent_count: usize) -> Duration {
    assert!(parent_count > 0);
    let parents = (0..parent_count).map(|index| format!("{index:040x}")).collect::<Vec<_>>();
    let mut nodes = Vec::with_capacity(parent_count + 1);
    nodes.push((format!("{:040x}", parent_count), parents.clone()));
    nodes.extend(parents.into_iter().map(|sha| (sha, Vec::new())));
    let mut layout = IncrementalGraphLayout::default();
    let start = Instant::now();
    let (rows, edges) =
        layout.push_compact_batch(0, &nodes, &|_| Ok(true)).expect("wide history layout");
    let elapsed = start.elapsed();
    assert_eq!(rows.len(), parent_count + 1);
    assert_eq!(edges.len(), parent_count);
    assert!(rows.iter().skip(1).enumerate().all(|(index, row)| row.lane == index));
    elapsed
}

fn min_fanout_layout_duration(parent_count: usize) -> Duration {
    (0..FANOUT_MEASUREMENT_REPETITIONS)
        .map(|_| measure_fanout_layout(parent_count))
        .min()
        .expect("at least one fanout measurement")
}

#[test]
fn wide_history_layout_scales_without_lane_scans() {
    let small = min_fanout_layout_duration(SMALL_FANOUT);
    let large = min_fanout_layout_duration(LARGE_FANOUT);
    assert!(large < small * MAX_FANOUT_TIME_SCALE, "small: {small:?}, large: {large:?}");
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
    let db = redb::Database::create(&path).expect("db");
    assert!(persist(&db, &nodes, None).is_none());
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

#[test]
fn pinned_three_row_merge_keeps_shared_parent_on_lane_zero() {
    let nodes = vec![node(3, &[1]), node(2, &[1]), node(1, &[])];
    assert_eq!(nodes.len(), 3);
    let pin = nodes[1].sha.as_str();
    let mut incremental = IncrementalGraphLayout::with_pin(Some(pin));
    let shas = nodes.iter().map(|node| node.sha.clone()).collect::<HashSet<_>>();
    let (mut actual, edges) = incremental
        .push_batch(0, &nodes, &|sha| Ok(shas.contains(sha)))
        .expect("incremental layout");
    for (child, edge) in edges {
        actual[child as usize].edges.push(edge);
    }
    let expected = layout_commits(&nodes, Some(pin));
    assert_eq!(actual, expected);
    let compact =
        nodes.iter().map(|node| (node.sha.clone(), node.parents.clone())).collect::<Vec<_>>();
    assert_eq!(compact.len(), nodes.len());
    let mut compact_layout = IncrementalGraphLayout::with_pin(Some(pin));
    let (mut compact_rows, compact_edges) = compact_layout
        .push_compact_batch(0, &compact, &|sha| Ok(shas.contains(sha)))
        .expect("compact layout");
    for (child, edge) in compact_edges {
        compact_rows[child as usize].edges.push(edge);
    }
    assert_eq!(compact_rows, expected);
    assert_eq!(actual.iter().map(|row| row.lane).collect::<Vec<_>>(), vec![1, 0, 0]);
}

#[test]
fn persisted_pinned_chunks_equal_full_branchy_reference_before_pin_row_is_indexed() {
    let nodes = vec![
        node(13, &[12, 11]),
        node(12, &[10]),
        node(11, &[10]),
        node(10, &[9]),
        node(9, &[8, 7]),
        node(8, &[6]),
        node(7, &[6]),
        node(6, &[5]),
        node(5, &[4]),
        node(4, &[3]),
        node(3, &[2]),
        node(2, &[1]),
        node(1, &[]),
    ];
    assert!(nodes.len() > INDEX_CHUNK);
    let pin = nodes[8].sha.clone();
    let expected = layout_commits(&nodes, Some(&pin));
    assert_eq!(expected.len(), nodes.len());
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("pinned.redb");
    let db = redb::Database::create(&path).expect("db");
    let early_lanes = persist(&db, &nodes, Some(&pin)).expect("early pinned lanes");
    drop(db);
    let db = redb::Database::open(&path).expect("reopen");
    let first = store::get_commit_range_with_pin(&db, "repo", "snapshot", 0, 8, &pin)
        .expect("first pinned chunk");
    let second = store::get_commit_range_with_pin(&db, "repo", "snapshot", 8, 8, &pin)
        .expect("second pinned chunk");
    assert!(!first.layout_pending);
    assert!(!second.layout_pending);
    let actual = first.layout.into_iter().chain(second.layout).collect::<Vec<_>>();
    assert_eq!(actual.len(), nodes.len());
    assert_eq!(early_lanes.len(), INDEX_CHUNK);
    assert_eq!(early_lanes, actual[..INDEX_CHUNK].iter().map(|row| row.lane).collect::<Vec<_>>());
    assert_eq!(actual, expected);
    assert_eq!(actual[INDEX_CHUNK - 1].edges.len(), 1);
}
