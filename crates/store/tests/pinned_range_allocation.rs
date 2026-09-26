use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use shared_types::{CommitNode, GraphLayoutEdge, GraphLayoutRow, Signature};

const NODE_COUNT: usize = 600;
const BODY_BYTES: usize = 24_000;
const EDGES_PER_CHILD: usize = 50;
const MAX_RANGE_JSON_BYTES: usize = 16 * 1024 * 1024;
const MAX_READ_ALLOCATED_BYTES: usize = 200 * 1024 * 1024;

static TRACK_ALLOCATIONS: AtomicBool = AtomicBool::new(false);
static ALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);

struct TrackingAllocator;

unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACK_ALLOCATIONS.load(Ordering::Relaxed) {
            ALLOCATED_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if TRACK_ALLOCATIONS.load(Ordering::Relaxed) {
            ALLOCATED_BYTES.fetch_add(new_size, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;

#[test]
fn oversized_pinned_range_trims_without_repeated_full_range_allocations() {
    let db = store::open_in_memory().expect("store");
    let parent_sha = format!("{:040x}", NODE_COUNT - 1);
    let nodes: Vec<_> = (0..NODE_COUNT)
        .map(|index| {
            let author = Signature {
                name: "Author".into(),
                email: "author@example.test".into(),
                timestamp: index as i64,
                offset_minutes: 0,
            };
            CommitNode {
                sha: format!("{index:040x}"),
                parents: if index + 1 == NODE_COUNT {
                    Vec::new()
                } else {
                    vec![parent_sha.clone()]
                },
                author: author.clone(),
                committer: author,
                summary: format!("commit {index}"),
                body: Some("x".repeat(BODY_BYTES)),
            }
        })
        .collect();
    assert_eq!(nodes.len(), NODE_COUNT);
    let layouts: Vec<_> = nodes
        .iter()
        .enumerate()
        .map(|(row, node)| GraphLayoutRow {
            sha: node.sha.clone(),
            row,
            lane: 0,
            edges: Vec::new(),
        })
        .collect();
    assert_eq!(layouts.len(), NODE_COUNT);
    store::begin_commit_index(&db, "repo", "snapshot").expect("begin");
    store::append_indexed_commits(&db, "repo", "snapshot", 0, &nodes, &layouts, &[])
        .expect("append");
    store::finish_commit_index(&db, "repo", "snapshot").expect("finish");
    let edge = GraphLayoutEdge { parent_sha, parent_lane: 0, parent_row: NODE_COUNT - 1 };
    let mut resolved_edges = Vec::with_capacity((NODE_COUNT - 1) * EDGES_PER_CHILD);
    for child in 0..NODE_COUNT - 1 {
        for _ in 0..EDGES_PER_CHILD {
            resolved_edges.push((child as u64, edge.clone()));
        }
    }
    assert_eq!(resolved_edges.len(), (NODE_COUNT - 1) * EDGES_PER_CHILD);
    store::append_pinned_layout(
        &db,
        "repo",
        "snapshot",
        &nodes[0].sha,
        0,
        &layouts,
        &resolved_edges,
    )
    .expect("pinned layout");

    ALLOCATED_BYTES.store(0, Ordering::Relaxed);
    TRACK_ALLOCATIONS.store(true, Ordering::Relaxed);
    let result = store::get_commit_range_with_pin(
        &db,
        "repo",
        "snapshot",
        0,
        NODE_COUNT as u32,
        &nodes[0].sha,
    );
    TRACK_ALLOCATIONS.store(false, Ordering::Relaxed);
    let allocated = ALLOCATED_BYTES.load(Ordering::Relaxed);
    let range = result.expect("pinned range");
    assert!(allocated < MAX_READ_ALLOCATED_BYTES, "allocated {allocated} bytes");
    assert!(!range.nodes.is_empty());
    assert!(range.nodes.len() < NODE_COUNT);
    assert_eq!(range.nodes.len(), range.layout.len());
    assert!(serde_json::to_vec(&range).expect("JSON").len() <= MAX_RANGE_JSON_BYTES);
    assert!(range.nodes.iter().zip(&nodes).all(|(actual, expected)| actual.sha == expected.sha));
    assert!(range.layout.iter().enumerate().all(|(row, layout)| layout.row == row));
    let next = store::get_commit_range_with_pin(
        &db,
        "repo",
        "snapshot",
        range.nodes.len() as u64,
        1,
        &nodes[0].sha,
    )
    .expect("next pinned row");
    assert_eq!(next.nodes.len(), 1);
    assert_eq!(next.layout.len(), 1);
    let mut extended = range;
    extended.nodes.extend(next.nodes);
    extended.layout.extend(next.layout);
    assert!(serde_json::to_vec(&extended).expect("extended JSON").len() > MAX_RANGE_JSON_BYTES);
}
