use gitvane_gpui::model::{GraphModel, GraphStatus, PageEffect};
use shared_types::{
    CommitNode, CommitRange, GraphCursor, GraphLayoutEdge, GraphLayoutRow, GraphPage, Signature,
};

const SNAPSHOT: &str = "snapshot";
const PAGE_ROWS: usize = 300;
const FEW_PAGES: usize = 3;
const MANY_PAGES: usize = 30;
const WINDOW_ROWS: usize = 20;
const QUERY: &str = "commit";

fn sha(index: usize) -> String {
    format!("{index:040x}")
}

fn signature() -> Signature {
    Signature {
        name: "Ada".to_owned(),
        email: "ada@example.com".to_owned(),
        timestamp: 1_700_000_000,
        offset_minutes: 60,
    }
}

fn page(index: usize, pages: usize) -> GraphPage {
    let first = index * PAGE_ROWS;
    let total = pages * PAGE_ROWS;
    let nodes: Vec<CommitNode> = (first..first + PAGE_ROWS)
        .map(|row| CommitNode {
            sha: sha(row),
            parents: vec![sha(row + 1)],
            author: signature(),
            committer: signature(),
            summary: format!("commit {row}"),
            body: None,
        })
        .collect();
    let layout = nodes
        .iter()
        .enumerate()
        .map(|(offset, node)| {
            let row = first + offset;
            let reach = if row == 0 { total - 1 } else { row + 1 };
            GraphLayoutRow {
                sha: node.sha.clone(),
                row,
                lane: usize::from(row == 0),
                edges: vec![GraphLayoutEdge {
                    parent_sha: sha(reach),
                    parent_lane: 0,
                    parent_row: reach,
                }],
            }
        })
        .collect();
    let has_more = index + 1 < pages;
    GraphPage {
        snapshot_id: SNAPSHOT.to_owned(),
        refs: Vec::new(),
        nodes,
        layout,
        opening_rails: Vec::new(),
        open_lanes: Default::default(),
        next_cursor: has_more.then(|| GraphCursor {
            snapshot_id: SNAPSHOT.to_owned(),
            position: sha(first + PAGE_ROWS),
        }),
        has_more,
        truncation: None,
    }
}

struct Delivery {
    loaded: usize,
    work_of_last_page: usize,
}

fn deliver(pages: usize) -> Delivery {
    let mut model = GraphModel::default();
    let generation = model.begin_reload();
    let mut last = 0;
    for index in 0..pages {
        model.request().expect("request").expect("a page is due");
        assert_eq!(model.apply(generation, Ok(page(index, pages))), PageEffect::Applied);
        let shown = model.find_hits(QUERY).len();
        assert_eq!(shown, model.len());
        let tail = model.len() - WINDOW_ROWS..model.len();
        assert_eq!(model.visible(tail).len(), WINDOW_ROWS);
        last = model.take_work();
    }
    Delivery { loaded: model.len(), work_of_last_page: last }
}

#[test]
fn ui_thread_work_per_delivered_page_does_not_grow_with_the_loaded_total() {
    let few = deliver(FEW_PAGES);
    let many = deliver(MANY_PAGES);
    assert!(few.loaded > 0 && many.loaded > few.loaded);
    assert!(few.work_of_last_page > 0);
    assert_eq!(many.loaded, MANY_PAGES * PAGE_ROWS);
    assert!(
        many.work_of_last_page <= few.work_of_last_page,
        "work per page grew from {} to {} while the loaded total grew from {} to {}",
        few.work_of_last_page,
        many.work_of_last_page,
        few.loaded,
        many.loaded
    );
    assert!(many.work_of_last_page < many.loaded);
}

fn deep_window(pages: usize) -> CommitRange {
    let parts: Vec<GraphPage> = (1..pages).map(|index| page(index, pages)).collect();
    CommitRange {
        snapshot: SNAPSHOT.to_owned(),
        start: PAGE_ROWS as u64,
        nodes: parts.iter().flat_map(|part| part.nodes.clone()).collect(),
        layout: parts.iter().flat_map(|part| part.layout.clone()).collect(),
        indexed_count: (pages * PAGE_ROWS) as u64,
        is_complete: true,
        layout_pending: false,
    }
}

#[test]
fn prepending_a_page_into_a_deep_window_costs_work_proportional_to_the_page() {
    let mut model = GraphModel::default();
    assert_eq!(model.show_window(deep_window(MANY_PAGES)), PageEffect::Applied);
    let loaded = model.len();
    assert_eq!(loaded, (MANY_PAGES - 1) * PAGE_ROWS);
    assert_eq!(model.find_hits(QUERY).len(), loaded);
    assert!(model.take_work() >= loaded);
    let request = model.request_before().expect("request").expect("a page above is due");
    assert_eq!(request.limit as usize, PAGE_ROWS);
    assert_eq!(model.apply(request.generation, Ok(page(0, MANY_PAGES))), PageEffect::Prepended);
    assert_eq!(model.len(), loaded + PAGE_ROWS);
    assert_eq!(model.origin(), 0);
    assert_eq!(model.find_hits(QUERY).len(), model.len());
    assert_eq!(model.visible(0..WINDOW_ROWS).len(), WINDOW_ROWS);
    let work = model.take_work();
    assert!(work > 0);
    assert!(
        work <= 3 * PAGE_ROWS + WINDOW_ROWS,
        "prepending {PAGE_ROWS} rows into {loaded} loaded rows did {work} units of work"
    );
}

#[test]
fn a_rejected_window_keeps_the_rows_on_screen_and_does_not_fail_the_graph() {
    let mut model = GraphModel::default();
    assert_eq!(model.show_window(deep_window(FEW_PAGES)), PageEffect::Applied);
    let shown = model.len();
    let origin = model.origin();
    assert!(shown > 0);
    let mut rejected = deep_window(MANY_PAGES);
    assert!(!rejected.nodes.is_empty());
    for node in &mut rejected.nodes {
        node.author.timestamp = i64::MAX;
    }
    assert!(matches!(model.show_window(rejected), PageEffect::Failed(_)));
    assert_eq!(model.len(), shown);
    assert_eq!(model.origin(), origin);
    assert_ne!(model.status(), GraphStatus::Failed);
    assert_eq!(model.find_hits(QUERY).len(), shown);
}
