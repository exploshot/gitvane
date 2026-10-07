use crate::common;

use clap::Parser;
use common::{AUTHOR, EMAIL, assert_failure, gv_in, json_in};
use gitvane_cli::{Cli, Command};
use shared_types::{CommitNode, GraphLayoutEdge, GraphLayoutRow, Signature};

const PAGED_GRAPH_LIMIT: usize = 2;
const SILENT_GRAPH_BOUNDARY: usize = 256;

#[test]
fn graph_closing_rows_keep_every_open_lane_to_the_left() {
    let signature =
        Signature { name: AUTHOR.into(), email: EMAIL.into(), timestamp: 0, offset_minutes: 0 };
    let commits = [
        ("merge", vec!["base", "one", "two", "three"]),
        ("three", vec!["base"]),
        ("two", vec!["base"]),
        ("one", vec!["base"]),
        ("base", vec![]),
    ]
    .into_iter()
    .map(|(sha, parents)| CommitNode {
        sha: sha.into(),
        parents: parents.into_iter().map(str::to_owned).collect(),
        author: signature.clone(),
        committer: signature.clone(),
        summary: sha.into(),
        body: None,
    })
    .collect::<Vec<_>>();
    let edge = |parent_sha: &str, parent_lane, parent_row| GraphLayoutEdge {
        parent_sha: parent_sha.into(),
        parent_lane,
        parent_row,
    };
    let layout = vec![
        GraphLayoutRow {
            sha: "merge".into(),
            row: 0,
            lane: 0,
            edges: vec![
                edge("base", 0, 4),
                edge("one", 1, 3),
                edge("two", 2, 2),
                edge("three", 3, 1),
            ],
        },
        GraphLayoutRow { sha: "three".into(), row: 1, lane: 3, edges: vec![edge("base", 0, 4)] },
        GraphLayoutRow { sha: "two".into(), row: 2, lane: 2, edges: vec![edge("base", 0, 4)] },
        GraphLayoutRow { sha: "one".into(), row: 3, lane: 1, edges: vec![edge("base", 0, 4)] },
        GraphLayoutRow { sha: "base".into(), row: 4, lane: 0, edges: vec![] },
    ];

    let refs_by_sha = gitvane_cli::views::graph_ref_index(&[]);
    let output = gitvane_cli::views::graph(&commits, &layout, &refs_by_sha, &[]).unwrap();
    let connectors: Vec<_> = output.lines().skip(1).step_by(2).collect();
    assert_eq!(connectors.len(), 4);
    assert_eq!(&connectors[1..], &["| | |/", "| |/", "|/"]);
}

#[test]
fn graph_rejects_a_lane_outside_the_bounded_layout() {
    let signature =
        Signature { name: AUTHOR.into(), email: EMAIL.into(), timestamp: 0, offset_minutes: 0 };
    let commits = [CommitNode {
        sha: "commit".into(),
        parents: Vec::new(),
        author: signature.clone(),
        committer: signature,
        summary: "commit".into(),
        body: None,
    }];
    let layout =
        [GraphLayoutRow { sha: "commit".into(), row: 0, lane: usize::MAX, edges: Vec::new() }];
    let refs_by_sha = gitvane_cli::views::graph_ref_index(&[]);

    let error = gitvane_cli::views::graph(&commits, &layout, &refs_by_sha, &[]).unwrap_err();

    assert!(matches!(error, shared_errors::Error::Validation { .. }));
}

#[test]
fn graph_renders_merge_lanes_and_json_edges_from_a_repository() {
    let fixture = common::repository();
    let tree = fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let root = fixture.repo.find_commit(fixture.head).unwrap();
    let main =
        fixture.repo.commit(Some("HEAD"), &signature, &signature, "main", &tree, &[&root]).unwrap();
    let side = fixture
        .repo
        .commit(Some("refs/heads/topic"), &signature, &signature, "side", &tree, &[&root])
        .unwrap();
    let main_commit = fixture.repo.find_commit(main).unwrap();
    let side_commit = fixture.repo.find_commit(side).unwrap();
    let merge = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "merge", &tree, &[&main_commit, &side_commit])
        .unwrap();
    let expected_nodes = [merge, main, side, fixture.head];
    let expected_count = expected_nodes.len();
    assert!(!expected_nodes.is_empty());

    let parsed = Cli::try_parse_from(["gv", "graph"]).unwrap();
    assert_eq!(parsed.command, Command::Graph { command: None, limit: None, cursor: None });
    let (exit, reply) = json_in(&fixture.path, ["graph"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "graph");
    let nodes = reply["result"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), expected_count);
    let actual: std::collections::BTreeSet<_> =
        nodes.iter().map(|node| node["sha"].as_str().unwrap()).collect();
    assert_eq!(actual.len(), expected_count);
    for oid in expected_nodes {
        assert!(actual.contains(oid.to_string().as_str()));
    }
    let merge_node = nodes.iter().find(|node| node["sha"] == merge.to_string()).unwrap();
    assert_eq!(merge_node["lane"], 0);
    let edges = merge_node["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 2);
    assert_eq!(edges[0]["parentSha"], main.to_string());
    assert_eq!(edges[1]["parentSha"], side.to_string());
    assert_ne!(edges[0]["parentLane"], edges[1]["parentLane"]);

    let human = gv_in(&fixture.path, ["graph"]);
    assert!(human.status.success());
    let output = String::from_utf8(human.stdout).unwrap();
    assert_eq!(output.lines().filter(|line| line.contains('*')).count(), expected_count);
    assert!(output.contains('\\'), "{output}");
    assert!(output.contains('|'), "{output}");
    assert!(output.contains("topic"), "{output}");
}

#[test]
fn graph_ref_index_groups_refs_by_target_sha() {
    let fixture = common::repository();
    let commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("index-one", &commit, false).unwrap();
    fixture.repo.branch("index-two", &commit, false).unwrap();
    let branches = git_engine::list_branches(fixture.path.to_str().unwrap()).unwrap();
    let expected: std::collections::BTreeSet<_> = branches
        .iter()
        .filter(|branch| branch.target_sha == fixture.head.to_string())
        .map(|branch| branch.name.as_str())
        .collect();
    assert!(expected.len() >= 3);
    let index = gitvane_cli::views::graph_ref_index(&branches);
    let actual: std::collections::BTreeSet<_> =
        index.get(fixture.head.to_string().as_str()).unwrap().iter().copied().collect();
    assert!(actual.len() >= expected.len());
    assert_eq!(actual, expected);
}

#[test]
fn graph_refuses_an_unreadable_repository_with_a_typed_error() {
    let fixture = common::repository();
    let missing = fixture.path.join("missing");
    let output = common::gv(["graph", "--repo", missing.to_str().unwrap(), "--json"]);
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn graph_index_progress_reports_local_snapshot_and_refuses_a_mismatched_filter() {
    let fixture = common::repository();
    let oid = fixture.head.to_string();
    let (status_exit, status) =
        json_in(&fixture.path, ["graph", "index-status", "--solo-ref", &oid]);
    assert_eq!(status_exit, 0, "{status}");
    let snapshot = status["result"]["snapshot"].as_str().unwrap();

    let (progress_exit, progress) =
        json_in(&fixture.path, ["graph", "index-progress", snapshot, "--solo-ref", &oid]);
    assert_eq!(progress_exit, 0, "{progress}");
    assert_eq!(progress["status"], "success", "{progress}");
    assert_eq!(progress["schemaVersion"], 1);
    assert_eq!(progress["command"], "graph.index-progress");
    assert_eq!(progress["result"]["snapshot"], snapshot);
    assert!(progress["result"]["indexedCount"].as_u64().unwrap() <= 1);
    assert!(progress["result"]["isComplete"].as_bool().is_some());

    let human = gv_in(&fixture.path, ["graph", "index-progress", snapshot, "--solo-ref", &oid]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains(" commits indexed; complete "), "{text}");
    assert!(text.ends_with('\n'), "{text}");

    let (refused_exit, refused) = json_in(&fixture.path, ["graph", "index-progress", snapshot]);
    assert_eq!(refused_exit, 2, "{refused}");
    assert_failure(&refused, "validation", "invalid_input");
    assert!(refused["message"].as_str().unwrap().contains("snapshot no longer matches"));
}

#[test]
fn graph_pages_reconstruct_the_full_graph_across_processes() {
    let fixture = common::repository();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let mut parent = fixture.head;
    for message in ["second", "third", "fourth", "fifth"] {
        let tree = fixture.repo.find_commit(parent).unwrap().tree().unwrap();
        let commit = fixture.repo.find_commit(parent).unwrap();
        parent = fixture
            .repo
            .commit(Some("HEAD"), &signature, &signature, message, &tree, &[&commit])
            .unwrap();
    }
    let (full_exit, full) = json_in(&fixture.path, ["graph"]);
    assert_eq!(full_exit, 0, "{full}");
    let expected = full["result"]["nodes"].as_array().unwrap();
    assert_eq!(expected.len(), 5);
    let mut actual = Vec::new();
    let mut cursor = None::<String>;
    loop {
        let page_limit = PAGED_GRAPH_LIMIT.to_string();
        let mut arguments = vec!["graph", "--limit", page_limit.as_str()];
        if let Some(value) = cursor.as_deref() {
            arguments.extend(["--cursor", value]);
        }
        let (exit, reply) = json_in(&fixture.path, arguments);
        assert_eq!(exit, 0, "{reply}");
        assert_eq!(reply["status"], "success", "{reply}");
        let nodes = reply["result"]["nodes"].as_array().unwrap();
        assert!(!nodes.is_empty());
        assert!(nodes.len() <= PAGED_GRAPH_LIMIT);
        actual.extend(nodes.iter().cloned());
        if reply["result"]["hasMore"] == false {
            break;
        }
        cursor = Some(reply["result"]["nextCursor"].as_str().unwrap().to_owned());
        assert!(actual.len() < expected.len(), "cursor did not advance: {reply}");
    }
    assert_eq!(actual.len(), expected.len());
    assert_eq!(actual.as_slice(), expected.as_slice());
}

#[test]
fn graph_includes_a_detached_head_commit_and_its_parent() {
    let fixture = common::repository();
    let tree = fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let detached =
        fixture.repo.commit(None, &signature, &signature, "detached", &tree, &[&parent]).unwrap();
    fixture.repo.set_head_detached(detached).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["graph"]);
    assert_eq!(exit, 0, "{reply}");
    let nodes = reply["result"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[0]["sha"], detached.to_string());
    assert_eq!(nodes[1]["sha"], fixture.head.to_string());
}

#[test]
fn graph_single_row_page_renders_parent_lanes_beyond_the_page() {
    let fixture = common::repository();
    let tree = fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let root = fixture.repo.find_commit(fixture.head).unwrap();
    let main =
        fixture.repo.commit(Some("HEAD"), &signature, &signature, "main", &tree, &[&root]).unwrap();
    let side = fixture
        .repo
        .commit(Some("refs/heads/side"), &signature, &signature, "side", &tree, &[&root])
        .unwrap();
    let main = fixture.repo.find_commit(main).unwrap();
    let side = fixture.repo.find_commit(side).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "merge", &tree, &[&main, &side])
        .unwrap();
    let output = gv_in(&fixture.path, ["graph", "--limit", "1"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("merge"), "{text}");
    assert_eq!(text.lines().filter(|line| line.contains('*')).count(), 1);
    assert!(text.lines().any(|line| line.starts_with("next ")), "{text}");

    let cursor = text.lines().find_map(|line| line.strip_prefix("next ")).unwrap();
    let second = gv_in(&fixture.path, ["graph", "--limit", "1", "--cursor", cursor]);
    assert!(second.status.success(), "{}", String::from_utf8_lossy(&second.stderr));
    let second_text = String::from_utf8(second.stdout).unwrap();
    let commit_line = second_text.lines().find(|line| line.contains('*')).unwrap();
    assert!(commit_line.contains('|'), "{second_text}");
}

#[test]
fn graph_default_window_reports_the_next_page() {
    let fixture = common::repository();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let mut parent = fixture.head;
    let total = usize::try_from(gitvane_cli::commands::log::DEFAULT_LIMIT).unwrap() + 1;
    assert!(total > 1);
    for index in 1..total {
        let commit = fixture.repo.find_commit(parent).unwrap();
        let tree = commit.tree().unwrap();
        parent = fixture
            .repo
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                &format!("commit {index}"),
                &tree,
                &[&commit],
            )
            .unwrap();
    }
    let (exit, reply) = json_in(&fixture.path, ["graph"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"]["nodes"].as_array().unwrap().len(), total - 1);
    assert_eq!(reply["result"]["hasMore"], true);
    let cursor = reply["result"]["nextCursor"].as_str().unwrap();
    let (next_exit, next) = json_in(&fixture.path, ["graph", "--cursor", cursor]);
    assert_eq!(next_exit, 0, "{next}");
    assert_eq!(next["result"]["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(next["result"]["hasMore"], false);
}

#[test]
fn graph_exposes_continuation_past_the_old_silent_boundary() {
    let fixture = common::repository();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let mut parent = fixture.head;
    let expected_count = SILENT_GRAPH_BOUNDARY + 1;
    for index in 1..expected_count {
        let commit = fixture.repo.find_commit(parent).unwrap();
        let tree = commit.tree().unwrap();
        parent = fixture
            .repo
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                &format!("commit {index}"),
                &tree,
                &[&commit],
            )
            .unwrap();
    }

    let stock = std::process::Command::new("git")
        .arg("rev-list")
        .args(["--count", "HEAD"])
        .current_dir(&fixture.path)
        .output()
        .unwrap();
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    let stock_count: usize = String::from_utf8(stock.stdout).unwrap().trim().parse().unwrap();
    assert_eq!(stock_count, expected_count);

    let (default_exit, default_page) = json_in(&fixture.path, ["graph"]);
    assert_eq!(default_exit, 0, "{default_page}");
    assert_eq!(default_page["result"]["hasMore"], true);
    assert!(default_page["result"]["nextCursor"].as_str().is_some());
    let default_plain = gv_in(&fixture.path, ["graph"]);
    assert!(default_plain.status.success());
    let default_plain = String::from_utf8(default_plain.stdout).unwrap();
    assert!(default_plain.lines().any(|line| line.starts_with("next ")), "{default_plain}");

    let limit = SILENT_GRAPH_BOUNDARY.to_string();
    let (exit, first) = json_in(&fixture.path, ["graph", "--limit", limit.as_str()]);
    assert_eq!(exit, 0, "{first}");
    assert_eq!(first["result"]["nodes"].as_array().unwrap().len(), SILENT_GRAPH_BOUNDARY);
    assert_eq!(first["result"]["hasMore"], true);
    let cursor = first["result"]["nextCursor"].as_str().unwrap();
    let (next_exit, next) = json_in(&fixture.path, ["graph", "--cursor", cursor]);
    assert_eq!(next_exit, 0, "{next}");
    assert_eq!(
        next["result"]["nodes"].as_array().unwrap().len(),
        stock_count - SILENT_GRAPH_BOUNDARY
    );
    assert_eq!(next["result"]["hasMore"], false);

    let plain = gv_in(&fixture.path, ["graph", "--limit", limit.as_str()]);
    assert!(plain.status.success(), "{}", String::from_utf8_lossy(&plain.stderr));
    let plain = String::from_utf8(plain.stdout).unwrap();
    assert_eq!(plain.lines().filter(|line| line.starts_with('*')).count(), SILENT_GRAPH_BOUNDARY);
    assert!(plain.lines().any(|line| line.starts_with("next ")), "{plain}");
}
