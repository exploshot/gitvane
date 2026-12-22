use std::path::PathBuf;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    CommitHeader, DetailEffect, DetailModel, DetailRow, DetailStatus, GraphModel, Unavailable,
};
use shared_errors::Error;
use shared_types::{
    CommitNode, DiffFileStatus, DiffFileSummary, GraphLayoutRow, GraphPage,
    RepositoryUnavailableReason, Signature,
};

const SNAPSHOT: &str = "snapshot";
const NOW_SECONDS: i64 = 1_700_000_000 + 7_200;

fn sha(index: usize) -> String {
    format!("{:x}{:039}", index + 1, 0)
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
        open_lanes: Default::default(),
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
        similarity: None,
        identity: None,
    }
}

fn header(model: &GraphModel, index: usize) -> CommitHeader {
    let (node, _) = model.detail(&sha(index)).unwrap();
    CommitHeader::new(node, NOW_SECONDS)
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
    for (error, expected) in cases {
        let generation = detail.begin(header(&graph, 0));
        let effect = detail.apply(generation, Err(error));
        assert_eq!(detail.status(), expected);
        assert_eq!(matches!(effect, DetailEffect::Failed(_)), expected == DetailStatus::Failed);
    }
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

const TREE_PATHS: [&str; 5] =
    ["src/a/x.rs", "src/a/y.rs", "src/b/z.rs", "README.md", "deep/er/f.rs"];
const TREE_ROWS: usize = 9;

fn tree_detail() -> DetailModel {
    let graph = graph();
    let mut detail = DetailModel::default();
    let generation = detail.begin(header(&graph, 0));
    let files = TREE_PATHS.iter().map(|path| summary(path, DiffFileStatus::Modified)).collect();
    detail.apply(generation, Ok(files));
    detail
}

fn labels(detail: &DetailModel) -> Vec<String> {
    detail
        .visible_rows(0..detail.row_count())
        .into_iter()
        .map(|row| match row {
            DetailRow::File { label, depth, .. } => format!("{depth}:{label}"),
            DetailRow::Directory { label, depth, collapsed, .. } => {
                format!("{depth}:{label}/{}", if collapsed { "closed" } else { "open" })
            }
        })
        .collect()
}

#[test]
fn tree_mode_nests_files_under_directories_and_folds_single_chains() {
    let mut detail = tree_detail();
    detail.toggle_tree();
    assert!(detail.is_tree());
    let shown = labels(&detail);
    assert_eq!(detail.row_count(), TREE_ROWS);
    assert_eq!(shown.len(), TREE_ROWS);
    assert_eq!(
        shown,
        [
            "0:deep/er/open",
            "1:f.rs",
            "0:src/open",
            "1:a/open",
            "2:x.rs",
            "2:y.rs",
            "1:b/open",
            "2:z.rs",
            "0:README.md",
        ]
    );
}

#[test]
fn a_changed_file_without_a_usable_path_fails_the_detail_instead_of_borrowing_a_title() {
    let pathless = |old_path: Option<&str>, new_path: Option<&str>| DiffFileSummary {
        old_path: old_path.map(str::to_owned),
        new_path: new_path.map(str::to_owned),
        status: DiffFileStatus::Modified,
        similarity: None,
        identity: None,
    };
    let cases = [pathless(None, None), pathless(None, Some("")), pathless(Some("/"), None)];
    assert_eq!(cases.len(), 3);
    for case in cases {
        let graph = graph();
        let mut detail = DetailModel::default();
        let generation = detail.begin(header(&graph, 0));
        let effect =
            detail.apply(generation, Ok(vec![summary("ok.rs", DiffFileStatus::Added), case]));
        assert!(matches!(
            effect,
            DetailEffect::Failed(message) if message.contains(copy::DETAIL_PATH_MISSING)
        ));
        assert_eq!(detail.status(), DetailStatus::Failed);
        assert!(detail.is_empty());
    }
}
