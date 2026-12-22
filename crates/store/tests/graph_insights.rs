use shared_types::{CommitNode, GraphLayoutRow, Signature};

fn node(position: usize, timestamp: i64) -> CommitNode {
    let signature = Signature {
        name: "Fixture".to_string(),
        email: "fixture@example.test".to_string(),
        timestamp,
        offset_minutes: 0,
    };
    CommitNode {
        sha: format!("{position:040x}"),
        parents: Vec::new(),
        author: signature.clone(),
        committer: signature,
        summary: format!("commit {position}"),
        body: None,
    }
}

fn append(db: &store::StoreHandle, start: usize, nodes: &[CommitNode]) {
    assert!(!nodes.is_empty());
    let layout = nodes
        .iter()
        .enumerate()
        .map(|(offset, node)| GraphLayoutRow {
            sha: node.sha.clone(),
            row: start + offset,
            lane: 0,
            edges: Vec::new(),
        })
        .collect::<Vec<_>>();
    assert_eq!(layout.len(), nodes.len());
    store::append_indexed_commits(db, "repository", "snapshot", start as u64, nodes, &layout, &[])
        .expect("append");
}

#[test]
fn date_brush_uses_indexed_author_dates_and_rebuilds_after_append() {
    let db = store::open_in_memory().expect("store");
    let nodes = [node(0, 400), node(1, 100), node(2, 300), node(3, 200)];
    assert_eq!(nodes.len(), 4);
    store::begin_commit_index(&db, "repository", "snapshot").expect("begin");
    append(&db, 0, &nodes[..2]);
    let partial = store::graph_date_map(&db, "repository", "snapshot").expect("partial map");
    assert_eq!(partial.indexed_count, 2);
    assert_eq!(partial.bins.iter().map(|bin| bin.count).sum::<u64>(), 2);
    append(&db, 2, &nodes[2..]);
    let map = store::graph_date_map(&db, "repository", "snapshot").expect("rebuilt map");
    assert_eq!(map.indexed_count, nodes.len() as u64);
    assert_eq!(map.earliest_timestamp, 100);
    assert_eq!(map.latest_timestamp, 400);
    assert!(!map.bins.is_empty());
    assert_eq!(map.bins.iter().map(|bin| bin.count).sum::<u64>(), nodes.len() as u64);
    let selected =
        store::graph_date_selection(&db, "repository", "snapshot", 100, 200).expect("brush");
    assert_eq!(selected.first_position, Some(1));
    assert_eq!(selected.last_position, Some(3));
    let empty =
        store::graph_date_selection(&db, "repository", "snapshot", 500, 600).expect("empty brush");
    assert_eq!(empty.first_position, None);
    assert_eq!(empty.last_position, None);
    assert!(store::graph_date_map(&db, "repository", "stale").is_err());
}

#[test]
fn every_timestamp_is_inside_its_assigned_bin() {
    let cases = [(0, 100), (-100, 100), (i64::MIN, i64::MIN + 100), (i64::MAX - 100, i64::MAX)];
    for (earliest, latest) in cases {
        let layout = store::GraphDateBins::new(earliest, latest).expect("date bins");
        assert!(layout.bin_count() > 0);
        for timestamp in earliest..=latest {
            let index = layout.index(timestamp).expect("assigned bin");
            let (start, end) = layout.bounds(index).expect("bin bounds");
            assert!(start <= timestamp && timestamp <= end, "{timestamp} in {start}..={end}");
        }
    }
}
