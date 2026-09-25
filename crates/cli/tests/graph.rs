mod common;

use clap::Parser;
use common::{assert_failure, gv_in, json_in, AUTHOR, EMAIL};
use gitvane_cli::{Cli, Command};
use shared_types::{CommitNode, GraphLayoutEdge, GraphLayoutRow, Signature};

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

    let output = gitvane_cli::views::graph(&commits, &layout, &[]);
    let connectors: Vec<_> = output.lines().skip(1).step_by(2).collect();
    assert_eq!(connectors.len(), 4);
    assert_eq!(&connectors[1..], &["| | |/", "| |/", "|/"]);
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
    assert_eq!(parsed.command, Command::Graph);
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
fn graph_refuses_an_unreadable_repository_with_a_typed_error() {
    let fixture = common::repository();
    let missing = fixture.path.join("missing");
    let output = common::gv(["graph", "--repo", missing.to_str().unwrap(), "--json"]);
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "validation", "invalid_input");
}
