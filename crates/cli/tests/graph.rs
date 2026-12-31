use crate::common;

use clap::Parser;
use common::{assert_failure, commit_on, gv_in, json_in};
use gitvane_cli::commands::graph::GraphArgs;
use gitvane_cli::{Cli, Command};
const PAGED_GRAPH_LIMIT: usize = 2;
const SILENT_GRAPH_BOUNDARY: usize = 256;
const FIXTURE_COMMIT_COUNT: u64 = 1;
const SOLO_GRAPH_COMMIT_COUNT: usize = 3;

#[test]
fn graph_insights_json_matches_indexed_repository_and_rejects_stale_snapshot() {
    let fixture = common::repository();
    let (status_exit, status) = json_in(&fixture.path, ["graph", "index-status"]);
    assert_eq!(status_exit, 0, "{status}");
    let snapshot = status["result"]["snapshot"].as_str().expect("snapshot");
    let (map_exit, map) = json_in(&fixture.path, ["graph", "date-map", snapshot]);
    assert_eq!(map_exit, 0, "{map}");
    assert_eq!(map["result"]["status"], "ready");
    let bins = map["result"]["data"]["bins"].as_array().expect("bins");
    assert!(!bins.is_empty());
    assert_eq!(map["result"]["data"]["indexedCount"], FIXTURE_COMMIT_COUNT);
    let timestamp = map["result"]["data"]["earliestTimestamp"].as_i64().expect("timestamp");
    let timestamp_arg = timestamp.to_string();
    let (selection_exit, selection) = json_in(
        &fixture.path,
        ["graph", "date-selection", snapshot, &timestamp_arg, &timestamp_arg],
    );
    assert_eq!(selection_exit, 0, "{selection}");
    assert_eq!(selection["result"]["status"], "ready");
    assert_eq!(selection["result"]["data"]["firstPosition"], 0);
    assert_eq!(selection["result"]["data"]["lastPosition"], 0);
    let (heat_exit, heat) = json_in(
        &fixture.path,
        ["graph", "heat-range", snapshot, "0", "1", "--metric", "files-changed"],
    );
    assert_eq!(heat_exit, 0, "{heat}");
    assert_eq!(heat["result"]["status"], "ready");
    let points = heat["result"]["data"]["points"].as_array().expect("heat points");
    assert_eq!(points.len(), FIXTURE_COMMIT_COUNT as usize);
    assert_eq!(points[0]["position"], 0);
    let missing = fixture.path.join("missing");
    let (heat_missing_exit, heat_missing) =
        json_in(&missing, ["graph", "heat-range", snapshot, "0", "1", "--metric", "files-changed"]);
    assert_eq!(heat_missing_exit, 0, "{heat_missing}");
    assert_eq!(heat_missing["result"]["status"], "unavailable");
    assert_eq!(heat_missing["result"]["data"]["reason"], "repository");
    let (map_missing_exit, map_missing) = json_in(&missing, ["graph", "date-map", snapshot]);
    assert_eq!(map_missing_exit, 0, "{map_missing}");
    assert_eq!(map_missing["result"]["status"], "unavailable");
    assert_eq!(map_missing["result"]["data"]["reason"], "repository");
    let (selection_missing_exit, selection_missing) =
        json_in(&missing, ["graph", "date-selection", snapshot, &timestamp_arg, &timestamp_arg]);
    assert_eq!(selection_missing_exit, 0, "{selection_missing}");
    assert_eq!(selection_missing["result"]["status"], "unavailable");
    assert_eq!(selection_missing["result"]["data"]["reason"], "repository");
    let (stale_exit, stale) = json_in(&fixture.path, ["graph", "date-map", "stale"]);
    assert_ne!(stale_exit, 0, "{stale}");
}

fn merge_graph_repository() -> (common::Fixture, git2::Oid, git2::Oid, git2::Oid) {
    let fixture = common::repository();
    let main = commit_on(&fixture.repo, "HEAD", &[fixture.head], "main");
    let side = commit_on(&fixture.repo, "refs/heads/topic", &[fixture.head], "side");
    let topic = commit_on(&fixture.repo, "refs/heads/topic", &[side], "topic");
    commit_on(&fixture.repo, "HEAD", &[main, topic], "merge");
    (fixture, main, side, topic)
}

#[test]
fn graph_renders_merge_lanes_and_json_edges_from_a_repository() {
    let fixture = common::repository();
    let main = commit_on(&fixture.repo, "HEAD", &[fixture.head], "main");
    let side = commit_on(&fixture.repo, "refs/heads/topic", &[fixture.head], "side");
    let merge = commit_on(&fixture.repo, "HEAD", &[main, side], "merge");
    let expected_nodes = [merge, main, side, fixture.head];
    let expected_count = expected_nodes.len();
    assert!(!expected_nodes.is_empty());

    let parsed = Cli::try_parse_from(["gv", "graph"]).unwrap();
    assert_eq!(
        parsed.command,
        Command::Graph {
            args: GraphArgs {
                command: None,
                limit: None,
                cursor: None,
                solo_ref: None,
                hidden_ref: Vec::new(),
                pinned: None,
            }
        }
    );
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
    assert_eq!(output.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_NOT_FOUND)));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "repository_path_unavailable", "not_found");
}

#[test]
fn graph_pages_reconstruct_the_full_graph_across_processes() {
    let fixture = common::repository();
    let mut parent = fixture.head;
    for message in ["second", "third", "fourth", "fifth"] {
        parent = commit_on(&fixture.repo, "HEAD", &[parent], message);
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
fn graph_pages_keep_selected_seed_filter_and_pin_across_cursors() {
    let (fixture, main, side, topic) = merge_graph_repository();
    let topic = topic.to_string();
    let side = side.to_string();
    let (plain_exit, plain) =
        json_in(&fixture.path, ["graph", "--limit", "1", "--solo-ref", &topic]);
    let (first_exit, first) =
        json_in(&fixture.path, ["graph", "--limit", "1", "--solo-ref", &topic, "--pinned", &side]);
    assert_eq!(plain_exit, 0, "{plain}");
    assert_eq!(first_exit, 0, "{first}");
    assert_ne!(plain["result"]["nodes"][0]["lane"], first["result"]["nodes"][0]["lane"]);
    assert_eq!(first["result"]["nodes"][0]["sha"], topic);
    assert_eq!(first["result"]["hasMore"], true);

    let cursor = first["result"]["nextCursor"].as_str().unwrap();
    let (missing_pin_exit, missing_pin) =
        json_in(&fixture.path, ["graph", "--limit", "1", "--cursor", cursor, "--solo-ref", &topic]);
    assert_eq!(missing_pin_exit, 2, "{missing_pin}");
    assert_failure(&missing_pin, "graph_cursor_rejected", "invalid_input");
    let (missing_filter_exit, missing_filter) =
        json_in(&fixture.path, ["graph", "--limit", "1", "--cursor", cursor, "--pinned", &side]);
    assert_eq!(missing_filter_exit, 2, "{missing_filter}");
    assert_failure(&missing_filter, "graph_cursor_rejected", "invalid_input");

    let mut actual = vec![first["result"]["nodes"][0]["sha"].as_str().unwrap().to_owned()];
    let mut cursor = cursor.to_owned();
    loop {
        let (exit, reply) = json_in(
            &fixture.path,
            ["graph", "--limit", "1", "--cursor", &cursor, "--solo-ref", &topic, "--pinned", &side],
        );
        assert_eq!(exit, 0, "{reply}");
        let nodes = reply["result"]["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 1);
        actual.push(nodes[0]["sha"].as_str().unwrap().to_owned());
        if reply["result"]["hasMore"] == false {
            break;
        }
        cursor = reply["result"]["nextCursor"].as_str().unwrap().to_owned();
        assert!(actual.len() < SOLO_GRAPH_COMMIT_COUNT, "cursor did not advance: {reply}");
    }
    assert_eq!(actual, [topic, side, fixture.head.to_string()]);
    assert!(!actual.contains(&main.to_string()));
}

#[test]
fn graph_page_excludes_a_hidden_seed_reference() {
    let fixture = common::repository();
    let main = commit_on(&fixture.repo, "HEAD", &[fixture.head], "main");
    let topic = commit_on(&fixture.repo, "refs/heads/topic", &[fixture.head], "topic").to_string();
    let (exit, reply) = json_in(
        &fixture.path,
        ["graph", "--hidden-ref", &topic, "--hidden-ref", "refs/heads/topic"],
    );

    assert_eq!(exit, 0, "{reply}");
    let nodes = reply["result"]["nodes"].as_array().unwrap();
    let expected = [main.to_string(), fixture.head.to_string()];
    assert_eq!(nodes.len(), expected.len());
    for sha in expected {
        assert!(nodes.iter().any(|node| node["sha"] == sha));
    }
    assert!(!nodes.iter().any(|node| node["sha"] == topic));

    let filter = serde_json::json!({ "hiddenRefs": [topic.clone()], "soloRef": null }).to_string();
    let (initial_exit, initial) =
        json_in(&fixture.path, ["graph", "initial", "--seed-filter", &filter]);
    assert_eq!(initial_exit, 0, "{initial}");
    assert_eq!(initial["result"]["nodes"].as_array().unwrap().len(), nodes.len());
    assert!(
        !initial["result"]["nodes"].as_array().unwrap().iter().any(|node| node["sha"] == topic)
    );
}

#[test]
fn graph_includes_a_detached_head_commit_and_its_parent() {
    let fixture = common::repository();
    let tree = fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap();
    let signature = crate::common::signature();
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
    let main = commit_on(&fixture.repo, "HEAD", &[fixture.head], "main");
    let side = commit_on(&fixture.repo, "refs/heads/side", &[fixture.head], "side");
    commit_on(&fixture.repo, "HEAD", &[main, side], "merge");
    let output = gv_in(&fixture.path, ["graph", "--limit", "1"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("merge"), "{text}");
    assert_eq!(text.lines().filter(|line| line.contains('*')).count(), 1);
    assert!(!text.lines().any(|line| line.starts_with("next ")), "{text}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("--json gives the cursor"));
    let (exit, first) = json_in(&fixture.path, ["graph", "--limit", "1"]);
    assert_eq!(exit, 0, "{first}");
    let cursor = first["result"]["nextCursor"].as_str().unwrap();

    let second = gv_in(&fixture.path, ["graph", "--limit", "1", "--cursor", cursor]);
    assert!(second.status.success(), "{}", String::from_utf8_lossy(&second.stderr));
    let second_text = String::from_utf8(second.stdout).unwrap();
    let commit_line = second_text.lines().find(|line| line.contains('*')).unwrap();
    assert!(commit_line.contains('|'), "{second_text}");
}

#[test]
fn graph_exposes_continuation_past_the_old_silent_boundary() {
    let fixture = common::repository();
    let signature = crate::common::signature();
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
    assert!(!default_plain.lines().any(|line| line.starts_with("next ")), "{default_plain}");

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
    assert!(!plain.lines().any(|line| line.starts_with("next ")), "{plain}");
}
