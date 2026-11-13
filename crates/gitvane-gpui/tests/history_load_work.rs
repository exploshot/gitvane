use gitvane_gpui::model::{GraphModel, PageEffect};
use shared_types::{
    CommitNode, GraphCursor, GraphLayoutEdge, GraphLayoutRow, GraphPage, Signature,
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
        let shown = model.match_count(QUERY);
        assert_eq!(shown, model.len());
        let tail = model.len() - WINDOW_ROWS..model.len();
        assert_eq!(model.visible(tail, "").len(), WINDOW_ROWS);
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
