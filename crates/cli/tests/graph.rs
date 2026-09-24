mod common;

use clap::Parser;
use common::{assert_failure, gv_in, json_in, AUTHOR, EMAIL};
use gitvane_cli::{Cli, Command};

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
