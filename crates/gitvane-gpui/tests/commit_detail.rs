use std::path::PathBuf;

use gitvane_gpui::atoms::visible_rows;
use gitvane_gpui::model::{
    CommitHeader, DetailEffect, DetailModel, DetailStatus, DiffModel, FileLocation, GraphModel,
    Unavailable,
};
use gitvane_gpui::{copy, theme};
use shared_errors::Error;
use shared_types::{
    CommitNode, DiffFile, DiffFileStatus, DiffFileSummary, GraphLayoutRow, GraphPage,
    RepositoryUnavailableReason, Signature,
};

const HUGE_FILES: usize = 100_000;
const VIEWPORT_PX: f32 = 220.0;
const COMMITS: usize = 3;
const ERROR_CASES: usize = 3;
const SNAPSHOT: &str = "snapshot";

fn sha(index: usize) -> String {
    format!("{index:040x}")
}

fn node(index: usize, parents: Vec<String>, body: Option<&str>) -> CommitNode {
    let signature = Signature {
        name: "Ada".to_owned(),
        email: "ada@example.com".to_owned(),
        timestamp: 1_700_000_000,
        offset_minutes: 60,
    };
    CommitNode {
        sha: sha(index),
        parents,
        author: signature.clone(),
        committer: signature,
        summary: format!("commit {index}"),
        body: body.map(str::to_owned),
    }
}

fn graph() -> GraphModel {
    let nodes = vec![
        node(0, vec![sha(1), sha(2)], Some("  why  \n")),
        node(1, vec![sha(2)], Some("   ")),
        node(2, Vec::new(), None),
    ];
    let layout = nodes
        .iter()
        .enumerate()
        .map(|(row, node)| GraphLayoutRow {
            sha: node.sha.clone(),
            row,
            lane: 0,
            edges: Vec::new(),
        })
        .collect();
    let mut model = GraphModel::default();
    model.begin_reload();
    let request = model.request().unwrap().unwrap();
    let page = GraphPage {
        snapshot_id: SNAPSHOT.to_owned(),
        refs: Vec::new(),
        nodes,
        layout,
        opening_rails: Vec::new(),
        next_cursor: None,
        has_more: false,
        truncation: None,
    };
    model.apply(request.generation, Ok(page));
    model
}

fn summary(path: &str, status: DiffFileStatus) -> DiffFileSummary {
    DiffFileSummary {
        old_path: Some(path.to_owned()),
        new_path: Some(path.to_owned()),
        status,
        identity: None,
    }
}

fn header(model: &GraphModel, index: usize) -> CommitHeader {
    let (node, date) = model.detail(&sha(index)).unwrap();
    CommitHeader::new(node, date)
}

#[test]
fn selecting_a_graph_commit_yields_its_header_and_file_list() {
    let graph = graph();
    assert_eq!(graph.len(), COMMITS);
    let mut detail = DetailModel::default();
    assert_eq!(detail.status(), DetailStatus::Idle);
    let generation = detail.begin(header(&graph, 0));
    assert_eq!(detail.status(), DetailStatus::Loading);
    let files = vec![
        summary("a.rs", DiffFileStatus::Modified),
        DiffFileSummary {
            old_path: Some("old.rs".to_owned()),
            new_path: Some("new.rs".to_owned()),
            status: DiffFileStatus::Renamed,
            identity: None,
        },
    ];
    assert_eq!(detail.apply(generation, Ok(files)), DetailEffect::Applied);
    assert_eq!(detail.status(), DetailStatus::Ready);
    let shown = detail.header().unwrap();
    assert_eq!(shown.short.len(), theme::SHORT_SHA_LEN);
    assert_eq!(shown.body.as_ref().map(|body| body.as_ref()), Some("why"));
    assert!(shown.lineage().contains(copy::DETAIL_MERGE_COMMIT));
    assert_eq!(detail.len(), 2);
    assert_eq!(detail.visible(0..2)[1].title.as_ref(), "old.rs → new.rs");
    assert_eq!(detail.visible(0..2)[1].status, "Renamed");
}

#[test]
fn header_lineage_distinguishes_root_single_parent_and_merge() {
    let graph = graph();
    let lineages: Vec<String> =
        (0..COMMITS).map(|index| header(&graph, index).lineage().to_string()).collect();
    assert!(lineages[0].starts_with(copy::DETAIL_MERGE_COMMIT));
    assert!(lineages[0].contains(copy::SEPARATOR));
    let only_parent = &sha(2)[..theme::SHORT_SHA_LEN];
    assert!(lineages[1].ends_with(only_parent));
    assert_eq!(lineages[1].matches(only_parent).count(), 1);
    assert_eq!(lineages[2], copy::DETAIL_ROOT_COMMIT);
    assert_eq!(lineages.len(), graph.len());
    assert!(header(&graph, 1).body.is_none());
    assert!(graph.detail(&sha(COMMITS)).is_none());
}

#[test]
fn missing_commit_is_an_explicit_unavailable_state() {
    let mut detail = DetailModel::default();
    detail.mark_commit_missing();
    assert_eq!(detail.status(), DetailStatus::Unavailable(Unavailable::Commit));
    assert!(detail.header().is_none());
    assert!(!Unavailable::Commit.line().is_empty());
    assert!(!Unavailable::Commit.detail().is_empty());
}

#[test]
fn unreadable_repository_is_unavailable_and_other_errors_fail() {
    let graph = graph();
    let mut detail = DetailModel::default();
    let cases = [
        (
            Error::RepositoryNotFound { path: PathBuf::from("gone") },
            DetailStatus::Unavailable(Unavailable::Repository(
                RepositoryUnavailableReason::Missing,
            )),
        ),
        (
            Error::Validation { reason: "broken".to_owned() },
            DetailStatus::Unavailable(Unavailable::Repository(
                RepositoryUnavailableReason::InvalidRepository,
            )),
        ),
        (Error::Ipc { detail: "closed".to_owned() }, DetailStatus::Failed),
    ];
    assert_eq!(cases.len(), ERROR_CASES);
    let mut checked = 0;
    for (error, expected) in cases {
        let generation = detail.begin(header(&graph, 0));
        let effect = detail.apply(generation, Err(error));
        assert_eq!(detail.status(), expected);
        assert_eq!(matches!(effect, DetailEffect::Failed(_)), expected == DetailStatus::Failed);
        checked += 1;
    }
    assert_eq!(checked, ERROR_CASES);
}

#[test]
fn a_superseded_load_is_ignored() {
    let graph = graph();
    let mut detail = DetailModel::default();
    let first = detail.begin(header(&graph, 0));
    let second = detail.begin(header(&graph, 1));
    assert_eq!(detail.apply(first, Ok(Vec::new())), DetailEffect::Stale);
    assert_eq!(detail.status(), DetailStatus::Loading);
    assert_eq!(detail.apply(second, Ok(Vec::new())), DetailEffect::Applied);
    assert!(detail.is_empty());
}

#[test]
fn file_window_stays_bounded_across_a_huge_file_list() {
    let graph = graph();
    let mut detail = DetailModel::default();
    let generation = detail.begin(header(&graph, 0));
    let files =
        (0..HUGE_FILES).map(|index| summary(&format!("f{index}.rs"), DiffFileStatus::Added));
    detail.apply(generation, Ok(files.collect()));
    assert_eq!(detail.len(), HUGE_FILES);
    let bound = (VIEWPORT_PX / theme::COMMIT_ROW_HEIGHT_PX).ceil() as usize
        + 2 * theme::COMMIT_OVERSCAN_ROWS
        + 1;
    let mut checked = 0;
    let mut offset = 0.0;
    while offset < HUGE_FILES as f32 * theme::COMMIT_ROW_HEIGHT_PX {
        let window = visible_rows(offset, VIEWPORT_PX, detail.len());
        assert!(detail.visible(window.clone()).len() <= bound);
        checked += 1;
        offset += theme::COMMIT_ROW_HEIGHT_PX * 997.0;
    }
    assert!(checked >= HUGE_FILES / 997);
    assert_eq!(detail.visible(HUGE_FILES - 1..HUGE_FILES + 50).len(), 1);
}

#[test]
fn selecting_a_file_records_it_and_rejects_an_unknown_index() {
    let graph = graph();
    let mut detail = DetailModel::default();
    let generation = detail.begin(header(&graph, 0));
    detail.apply(generation, Ok(vec![summary("a.rs", DiffFileStatus::Added)]));
    assert!(detail.select(5).is_none());
    assert_eq!(detail.selected(), None);
    assert_eq!(detail.select(0).map(|file| file.title.to_string()), Some("a.rs".to_owned()));
    assert_eq!(detail.selected(), Some(0));
    let again = detail.begin(header(&graph, 1));
    assert_eq!(detail.selected(), None);
    assert_ne!(generation, again);
}

#[test]
fn diff_locates_the_header_row_of_a_selected_file() {
    let file = |path: &str| DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some(path.to_owned()),
        new_path: Some(path.to_owned()),
        status: DiffFileStatus::Modified,
        binary: true,
        old_blob: None,
        new_blob: None,
        hunks: Vec::new(),
    };
    let mut diff = DiffModel::default();
    let generation = diff.begin("abc1234");
    diff.apply(generation, Ok(vec![file("a.rs"), file("b.rs")]));
    assert_eq!(diff.len(), 4);
    assert_eq!(diff.locate_file("a.rs"), FileLocation::Row(0));
    assert_eq!(diff.locate_file("b.rs"), FileLocation::Row(2));
    assert_eq!(diff.locate_file("c.rs"), FileLocation::Missing);
}

#[test]
fn a_file_is_pending_while_the_diff_loads() {
    let mut diff = DiffModel::default();
    diff.begin("abc1234");
    assert_eq!(diff.locate_file("a.rs"), FileLocation::Pending);
}

#[test]
fn reset_returns_the_detail_to_idle_and_drops_in_flight_loads() {
    let graph = graph();
    let mut detail = DetailModel::default();
    let generation = detail.begin(header(&graph, 0));
    detail.reset();
    assert_eq!(detail.status(), DetailStatus::Idle);
    assert!(detail.header().is_none());
    assert_eq!(
        detail.apply(generation, Ok(vec![summary("a.rs", DiffFileStatus::Added)])),
        DetailEffect::Stale
    );
    assert!(detail.is_empty());
}

#[test]
fn separator_joins_the_signature() {
    assert_eq!(copy::detail_signature("Ada", "today"), format!("Ada{}today", copy::SEPARATOR));
}
