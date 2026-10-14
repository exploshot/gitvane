use crate::common;

use clap::Parser;
use common::{AUTHOR, EMAIL, assert_failure, gv_in, json_in};
use gitvane_cli::commands::insights::{
    GroupBy, activity, activity_read_failure, settle_activity, wait_for_activity,
};
use gitvane_cli::reply::EXIT_UNAVAILABLE;
use gitvane_cli::target::Local;
use gitvane_cli::{Cli, Command, GlobalArgs, Target};
use gitvane_core::conflict_host::{HostClient, HostServices, start as start_conflict_host};
use shared_types::repository_insights::{ActivityUnavailableReason, RepositoryActivity};
use shared_types::{CommitNode, GraphLayoutEdge, GraphLayoutRow, GraphSeedFilter, Signature};
use std::path::Path;
use std::process::Command as ProcessCommand;
use std::sync::Arc;
use std::time::Duration;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::history_index::{HistoryAdmission, HistoryIndexService, HistoryOwner};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const PAGED_GRAPH_LIMIT: usize = 2;
const SILENT_GRAPH_BOUNDARY: usize = 256;
const INDEX_PROGRESS_POLLS: usize = 500;
const INDEX_PROGRESS_POLL_DELAY: Duration = Duration::from_millis(10);
const HOST_PING_TIMEOUT: Duration = Duration::from_secs(5);
const REPEATED_PROGRESS_REQUESTS: usize = 2;
const FIXTURE_COMMIT_COUNT: u64 = 1;
const INDEX_FAILURE: &str = "index progress callback failed";
const MERGE_GRAPH_COMMIT_COUNT: usize = 5;
const SOLO_GRAPH_COMMIT_COUNT: usize = 3;

#[tokio::test]
async fn insights_activity_json_matches_the_indexed_repository_projection() {
    let fixture = common::repository();
    let parsed =
        Cli::try_parse_from(["gv", "insights", "activity", "--group-by", "month", "--json"])
            .expect("insights command");
    assert!(matches!(parsed.command, Command::Insights { .. }));
    assert!(parsed.global.json);
    let (exit, reply) = json_in(&fixture.path, ["insights", "activity", "--group-by", "month"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["command"], "insights.activity");
    let result = &reply["result"];
    assert_eq!(result["state"], "ready");
    let calendar = result["calendar"].as_array().expect("calendar");
    assert!(!calendar.is_empty());
    assert_eq!(result["punchCard"].as_array().expect("punch card").len(), 7 * 24);
    assert!(!result["volume"].as_array().expect("volume").is_empty());
    assert!(!result["largest"].as_array().expect("largest").is_empty());
    assert!(result.get("contributors").is_none());
    assert!(result["largest"][0]["author"].is_string());

    let missing_repository = fixture.temp.path().join("missing-repository");
    let (missing_exit, missing_reply) = json_in(&missing_repository, ["insights", "activity"]);
    assert_eq!(missing_exit, 0, "{missing_reply}");
    assert_eq!(missing_reply["result"]["state"], "unavailable");
    assert_eq!(missing_reply["result"]["reason"], "repository");

    let remote_runtime = fixture.temp.path().join("missing-remote-runtime");
    let remote = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--remote")
        .arg(remote_runtime)
        .arg("--grant")
        .arg("missing-grant")
        .arg("--json")
        .args(["insights", "activity"])
        .output()
        .unwrap();
    let remote_reply: serde_json::Value = serde_json::from_slice(&remote.stdout).unwrap();
    assert_eq!(remote.status.code(), Some(0), "{remote_reply}");
    assert_eq!(remote_reply["status"], "success");
    assert_eq!(remote_reply["result"]["state"], "unavailable");
    assert_eq!(remote_reply["result"]["reason"], "remoteSession");

    let missing_repository =
        std::env::temp_dir().join(format!("gitvane-missing-activity-{}", std::process::id()));
    let invalid_dates = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(missing_repository)
        .arg("--json")
        .args(["insights", "activity", "--from-day", "12", "--through-day", "11"])
        .output()
        .unwrap();
    assert_eq!(invalid_dates.status.code(), Some(2));
    let invalid_reply: serde_json::Value = serde_json::from_slice(&invalid_dates.stdout).unwrap();
    assert_failure(&invalid_reply, "validation", "invalid_input");

    let failure = gitvane_cli::Failure::Local(shared_errors::Error::Repo {
        operation: "canonicalize_repository_path",
        path: Some(Path::new("missing").to_path_buf()),
        detail: "repository disappeared".to_owned(),
    });
    let history_failure = activity_read_failure(failure);
    assert!(history_failure.is_err());

    let failure = gitvane_cli::Failure::Local(shared_errors::Error::RepositoryPathUnavailable {
        path: Path::new("missing").to_path_buf(),
    });
    let history_failure = activity_read_failure(failure).expect("typed unavailable activity");
    assert_eq!(history_failure.result["reason"], "repository");

    let failure = gitvane_cli::Failure::Local(shared_errors::Error::RemotePeerClosed);
    let session_result = activity_read_failure(failure).expect("session loss is unavailable data");
    assert_eq!(session_result.result["state"], "unavailable");
    assert_eq!(session_result.result["reason"], "remoteSession");

    let failure = gitvane_cli::Failure::Local(shared_errors::Error::Repo {
        operation: "cli_result_mismatch",
        path: None,
        detail: "insights.activity".to_owned(),
    });
    let result = activity_read_failure(failure);
    assert!(result.is_err());

    let unavailable_failure = gitvane_cli::Failure::Remote {
        code: "process_state_unavailable",
        class: shared_errors::ErrorClass::Unavailable,
        message: "process state unavailable".to_owned(),
    };
    let result = activity_read_failure(unavailable_failure)
        .expect_err("non-repository unavailable failure must stay typed");
    assert_eq!(result.code(), "process_state_unavailable");

    let transport_failure = gitvane_cli::Failure::Local(shared_errors::Error::RemoteTransport {
        reason: "remote result mismatch",
    });
    let failure = activity_read_failure(transport_failure)
        .expect_err("remote protocol mismatch must remain an error");
    assert_eq!(failure.code(), "remote_transport");

    let session_failure =
        gitvane_cli::Failure::Local(shared_errors::Error::RemoteSessionUnavailable);
    let result = activity_read_failure(session_failure).expect("session loss is unavailable data");
    assert_eq!(result.result["state"], "unavailable");
    assert_eq!(result.result["reason"], "remoteSession");

    let fixture = common::repository();
    let global = GlobalArgs { repo: Some(fixture.path.clone()), ..GlobalArgs::default() };
    let target = Target::open(&global).await.expect("open repository");
    let moved = fixture.temp.path().join("moved-repository");
    std::fs::rename(&fixture.path, &moved).expect("move repository after opening");

    let output = activity(None, None, GroupBy::Week, &target).await.expect("typed unavailable");
    assert_eq!(output.result["state"], "unavailable");
    assert_eq!(output.result["reason"], "repository");

    std::fs::rename(&moved, &fixture.path).expect("restore repository before closing");
    target.close().await.expect("close repository");
}

#[test]
fn insights_activity_preserves_invalid_remote_token_and_grant_failures() {
    let runtime = tempfile::tempdir().expect("remote runtime");
    std::fs::write(runtime.path().join("token"), b"invalid token").expect("invalid remote token");
    let response = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--remote")
        .arg(runtime.path())
        .arg("--grant")
        .arg("missing-grant")
        .arg("--json")
        .args(["insights", "activity"])
        .output()
        .expect("activity reply");
    let reply: serde_json::Value = serde_json::from_slice(&response.stdout).expect("JSON reply");
    assert_eq!(response.status.code(), Some(2), "{reply}");
    assert_failure(&reply, "validation", "invalid_input");

    let grant_error =
        gitvane_cli::Failure::Local(shared_errors::Error::RepositoryNotInSession { path: None });
    let failure =
        activity_read_failure(grant_error).expect_err("invalid grant must remain a failure");
    assert_eq!(failure.code(), "repository_not_in_session");
}

#[tokio::test(flavor = "multi_thread")]
async fn insights_activity_preserves_shutdown_failure_after_read_failure() {
    let read_error = gitvane_cli::Failure::Local(shared_errors::Error::Repo {
        operation: "activity_read",
        path: None,
        detail: "read failed".to_owned(),
    });
    let shutdown_error = shared_errors::Error::Ipc { detail: "shutdown failed".to_owned() };
    let failure = settle_activity(Err(read_error), Err(shutdown_error))
        .expect_err("read and shutdown failures must remain visible");
    assert!(matches!(&failure, gitvane_cli::Failure::Settlement { .. }));
    assert!(failure.message().contains("read failed"));
    assert!(failure.message().contains("shutdown failed"));
    let reply = crate::ci_insights::interrupted_remote_command(
        &["insights", "activity"],
        crate::ci_insights::InterruptedRead::First,
    )
    .await;
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["result"]["reason"], "remoteSession");
    let progress = crate::ci_insights::interrupted_remote_command(
        &["insights", "activity"],
        crate::ci_insights::InterruptedRead::Progress,
    )
    .await;
    assert_eq!(progress["status"], "success");
    assert_eq!(progress["result"]["reason"], "remoteSession");
    let activity = crate::ci_insights::interrupted_remote_command(
        &["insights", "activity"],
        crate::ci_insights::InterruptedRead::Activity,
    )
    .await;
    assert_eq!(activity["status"], "success");
    assert_eq!(activity["result"]["reason"], "remoteSession");
    let activity =
        RepositoryActivity::Unavailable { reason: ActivityUnavailableReason::Repository };
    let output = gitvane_cli::Output::new("insights.activity", &activity, String::new())
        .expect("activity output");
    let result = settle_activity(Ok(output), Err(shared_errors::Error::RemotePeerClosed))
        .expect("remote session loss is unavailable data");
    assert_eq!(result.result["reason"], "remoteSession");
    let output = gitvane_cli::Output::new("insights.activity", &activity, String::new())
        .expect("activity output");
    let failure = settle_activity(
        Ok(output),
        Err(shared_errors::Error::Ipc { detail: "shutdown failed".to_owned() }),
    )
    .expect_err("unrelated shutdown failure");
    assert_eq!(failure.code(), "ipc");
}

#[tokio::test]
async fn insights_waits_for_activity_readiness_after_history_completion() {
    let mut responses = std::collections::VecDeque::from([
        RepositoryActivity::Building,
        RepositoryActivity::Ready {
            snapshot: "snapshot".into(),
            indexed_count: 1,
            is_complete: true,
            counts_complete: true,
            line_indexed_count: 1,
            lines_complete: true,
            calendar: Vec::new(),
            punch_card: Vec::new(),
            volume: Vec::new(),
            largest: Vec::new(),
            matches: None,
        },
        RepositoryActivity::Unavailable { reason: ActivityUnavailableReason::Cache },
    ]);
    let mut calls = 0;
    let result = wait_for_activity(|| {
        calls += 1;
        std::future::ready(Ok(responses.pop_front().expect("queued response")))
    })
    .await
    .expect("ready activity");
    assert!(matches!(result, RepositoryActivity::Ready { is_complete: true, .. }));
    assert_eq!(calls, 2);
}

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

#[test]
fn graph_insights_commands_preserve_the_snapshot_seed_filter() {
    let fixture = common::repository();
    let oid = fixture.head.to_string();
    let (status_exit, status) =
        json_in(&fixture.path, ["graph", "index-status", "--solo-ref", &oid]);
    assert_eq!(status_exit, 0, "{status}");
    let snapshot = status["result"]["snapshot"].as_str().expect("snapshot");
    let (map_exit, map) =
        json_in(&fixture.path, ["graph", "date-map", snapshot, "--solo-ref", &oid]);
    assert_eq!(map_exit, 0, "{map}");
    assert_eq!(map["result"]["data"]["indexedCount"], FIXTURE_COMMIT_COUNT);
    let (missing_exit, missing) = json_in(&fixture.path, ["graph", "date-map", snapshot]);
    assert_ne!(missing_exit, 0, "{missing}");
}

fn merge_graph_repository() -> (common::Fixture, git2::Oid, git2::Oid, git2::Oid) {
    let fixture = common::repository();
    let root = fixture.repo.find_commit(fixture.head).unwrap();
    let tree = root.tree().unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let main =
        fixture.repo.commit(Some("HEAD"), &signature, &signature, "main", &tree, &[&root]).unwrap();
    let side = fixture
        .repo
        .commit(Some("refs/heads/topic"), &signature, &signature, "side", &tree, &[&root])
        .unwrap();
    let side_commit = fixture.repo.find_commit(side).unwrap();
    let topic = fixture
        .repo
        .commit(Some("refs/heads/topic"), &signature, &signature, "topic", &tree, &[&side_commit])
        .unwrap();
    let main_commit = fixture.repo.find_commit(main).unwrap();
    let topic_commit = fixture.repo.find_commit(topic).unwrap();
    fixture
        .repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "merge",
            &tree,
            &[&main_commit, &topic_commit],
        )
        .unwrap();
    drop(topic_commit);
    drop(main_commit);
    drop(side_commit);
    drop(tree);
    drop(root);
    (fixture, main, side, topic)
}

fn index_progress_in_data_dir(
    repository: &Path,
    data_dir: &Path,
    snapshot: &str,
    solo_ref: Option<&str>,
) -> (i32, serde_json::Value) {
    let mut command = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"));
    command
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .args(["graph", "index-progress", snapshot])
        .env(workspace_runtime::app_data::DATA_DIR_ENV_VAR, data_dir);
    if let Some(value) = solo_ref {
        command.args(["--solo-ref", value]);
    }
    let output = command.output().unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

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
    assert_eq!(
        parsed.command,
        Command::Graph {
            command: None,
            limit: None,
            cursor: None,
            solo_ref: None,
            hidden_ref: Vec::new(),
            pinned: None,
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
    assert_eq!(output.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_NOT_FOUND)));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "repository_path_unavailable", "not_found");
}

#[test]
fn graph_initial_returns_gui_nodes_and_pinned_layout() {
    let (fixture, _, side, _) = merge_graph_repository();
    let side = side.to_string();
    let (plain_exit, plain) = json_in(&fixture.path, ["graph", "initial"]);
    let (pinned_exit, pinned) = json_in(&fixture.path, ["graph", "initial", "--pinned", &side]);

    assert_eq!(plain_exit, 0, "{plain}");
    assert_eq!(pinned_exit, 0, "{pinned}");
    assert_eq!(pinned["command"], "graph.initial");
    let nodes = pinned["result"]["nodes"].as_array().unwrap();
    let layout = pinned["result"]["layout"].as_array().unwrap();
    assert_eq!(nodes.len(), MERGE_GRAPH_COMMIT_COUNT);
    assert_eq!(layout.len(), MERGE_GRAPH_COMMIT_COUNT);
    assert_ne!(plain["result"]["layout"], pinned["result"]["layout"]);
    let commits: Vec<CommitNode> =
        serde_json::from_value(pinned["result"]["nodes"].clone()).unwrap();
    assert_eq!(
        pinned["result"]["layout"],
        serde_json::to_value(git_engine::layout_commits(&commits, Some(&side))).unwrap()
    );

    let human = gv_in(&fixture.path, ["graph", "initial", "--pinned", &side]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert_eq!(
        String::from_utf8(human.stdout).unwrap().lines().filter(|line| line.contains('*')).count(),
        MERGE_GRAPH_COMMIT_COUNT
    );
}

#[test]
fn graph_initial_applies_json_seed_filter() {
    let (fixture, main, side, topic) = merge_graph_repository();
    let filter = serde_json::json!({
        "hiddenRefs": [],
        "soloRef": topic.to_string()
    })
    .to_string();
    let (exit, reply) = json_in(&fixture.path, ["graph", "initial", "--seed-filter", &filter]);

    assert_eq!(exit, 0, "{reply}");
    let nodes = reply["result"]["nodes"].as_array().unwrap();
    let actual: std::collections::BTreeSet<_> =
        nodes.iter().map(|node| node["sha"].as_str().unwrap()).collect();
    let expected = [topic.to_string(), side.to_string(), fixture.head.to_string()];
    assert_eq!(actual.len(), SOLO_GRAPH_COMMIT_COUNT);
    assert_eq!(expected.len(), SOLO_GRAPH_COMMIT_COUNT);
    for sha in &expected {
        assert!(actual.contains(sha.as_str()));
    }
    assert!(!actual.contains(main.to_string().as_str()));
}

#[test]
fn graph_initial_refuses_bad_filter_pin_and_missing_repository() {
    let fixture = common::repository();
    let invalid = [
        ["graph", "initial", "--seed-filter", "{"],
        ["graph", "initial", "--seed-filter", "{\"hiddenRefs\":[],\"soloRef\":\"topic\"}"],
        ["graph", "initial", "--pinned", "invalid"],
    ];
    for arguments in invalid {
        let (exit, reply) = json_in(&fixture.path, arguments);
        assert_eq!(exit, 2, "{reply}");
        assert_failure(&reply, "validation", "invalid_input");
    }

    let missing = fixture.path.join("missing");
    let output = common::gv(["--repo", missing.to_str().unwrap(), "--json", "graph", "initial"]);
    assert_eq!(output.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_NOT_FOUND)));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "repository_path_unavailable", "not_found");
}

#[test]
fn graph_initial_refuses_page_options() {
    let fixture = common::repository();
    let oid = fixture.head.to_string();
    let options = [
        ("--limit", "1"),
        ("--solo-ref", oid.as_str()),
        ("--hidden-ref", oid.as_str()),
        ("--pinned", oid.as_str()),
    ];
    for (option, value) in options {
        let (exit, reply) = json_in(&fixture.path, ["graph", option, value, "initial"]);
        assert_eq!(exit, 2, "{reply}");
        assert_failure(&reply, "validation", "invalid_input");
    }
    for &(option, value) in &options[1..] {
        let (exit, reply) = json_in(&fixture.path, ["graph", option, value, "index-status"]);
        assert_eq!(exit, 2, "{reply}");
        assert_failure(&reply, "validation", "invalid_input");
    }
}

#[test]
fn graph_index_progress_refuses_unowned_local_snapshot_and_mismatched_filter() {
    let fixture = common::repository();
    let oid = fixture.head.to_string();
    let (status_exit, status) =
        json_in(&fixture.path, ["graph", "index-status", "--solo-ref", &oid]);
    assert_eq!(status_exit, 0, "{status}");
    let snapshot = status["result"]["snapshot"].as_str().unwrap();

    for _ in 0..REPEATED_PROGRESS_REQUESTS {
        let (progress_exit, progress) =
            json_in(&fixture.path, ["graph", "index-progress", snapshot, "--solo-ref", &oid]);
        assert_eq!(progress_exit, i32::from(EXIT_UNAVAILABLE), "{progress}");
        assert_failure(&progress, "process_state_unavailable", "unavailable");
        assert!(progress["message"].as_str().unwrap().contains("commit index progress"));
    }

    let human = gv_in(&fixture.path, ["graph", "index-progress", snapshot, "--solo-ref", &oid]);
    assert_eq!(human.status.code(), Some(i32::from(EXIT_UNAVAILABLE)));
    assert!(human.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&human.stderr).contains("commit index progress is unavailable")
    );

    let (refused_exit, refused) = json_in(&fixture.path, ["graph", "index-progress", snapshot]);
    assert_eq!(refused_exit, 2, "{refused}");
    assert_failure(&refused, "validation", "invalid_input");
    assert!(refused["message"].as_str().unwrap().contains("snapshot no longer matches"));
}

#[test]
fn graph_index_progress_refuses_when_gui_host_is_missing() {
    let fixture = common::repository();
    let (status_exit, status) = json_in(&fixture.path, ["graph", "index-status"]);
    assert_eq!(status_exit, 0, "{status}");
    let snapshot = status["result"]["snapshot"].as_str().unwrap();
    let absent_data_dir = fixture.temp.path().join("absent-gui-data");

    let (exit, reply) = index_progress_in_data_dir(&fixture.path, &absent_data_dir, snapshot, None);

    assert_eq!(exit, i32::from(EXIT_UNAVAILABLE), "{reply}");
    assert_failure(&reply, "process_state_unavailable", "unavailable");
}

#[tokio::test(flavor = "multi_thread")]
async fn graph_index_progress_reads_gui_host_owned_snapshot_with_bounded_polls() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("gui-data");
    let store = Arc::new(store::open_app_sql_store(&data_dir).unwrap());
    let path = fixture.path.clone();
    let local = Local::open(path.clone(), path.clone(), path, false, false, None).unwrap();
    let scope = local.scope();
    let leases = Arc::new(
        agents::LeaseService::new(
            DEFAULT_RUN_CAPACITY,
            Arc::new(agents::SystemLeaseClock::default()),
        )
        .unwrap(),
    );
    let services = Arc::new(
        RunServices::new_isolated_no_accounts(
            Arc::clone(&scope),
            Arc::clone(&store),
            GitScheduler::new(Default::default()).unwrap(),
            Arc::clone(&leases),
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::default(),
        )
        .unwrap(),
    );
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let history = Arc::new(HistoryIndexService::new(
        Arc::new(store::open_in_memory().unwrap()),
        Arc::clone(&scope),
        scheduler.clone(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| Ok(())),
    ));
    let admission = HistoryAdmission::new(
        Arc::clone(&scope),
        local.admission().unwrap(),
        HistoryOwner::in_process(),
    )
    .unwrap();
    let solo_ref = fixture.head.to_string();
    let started = history
        .start_admitted_history(
            fixture.path.to_str().unwrap().to_owned(),
            Some(GraphSeedFilter { hidden_refs: Vec::new(), solo_ref: Some(solo_ref.clone()) }),
            admission,
            false,
        )
        .unwrap();
    let _host = start_conflict_host(
        &tokio::runtime::Handle::current(),
        &data_dir,
        None,
        HostServices { store, services, scope, leases, history },
    )
    .unwrap();

    let mut completed = false;
    for _ in 0..INDEX_PROGRESS_POLLS {
        let (exit, reply) = index_progress_in_data_dir(
            &fixture.path,
            &data_dir,
            &started.snapshot,
            Some(&solo_ref),
        );
        assert_eq!(exit, 0, "{reply}");
        assert_eq!(reply["status"], "success", "{reply}");
        assert_eq!(reply["result"]["snapshot"], started.snapshot);
        if reply["result"]["isComplete"] == true {
            assert_eq!(reply["result"]["indexedCount"], FIXTURE_COMMIT_COUNT);
            completed = true;
            break;
        }
        tokio::time::sleep(INDEX_PROGRESS_POLL_DELAY).await;
    }
    assert!(completed);

    let (occupied_tx, occupied_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let occupied = tokio::spawn(async move {
        scheduler
            .run(
                workspace_runtime::jobs::GitOperationKind::IndexedRead,
                None,
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    assert!(occupied_tx.send(()).is_ok());
                    release_rx.recv().unwrap();
                    Ok(())
                },
            )
            .await
    });
    occupied_rx.await.unwrap();

    let client = HostClient::discover(data_dir.clone()).await.unwrap().unwrap();
    let ping = HostClient::discover(data_dir).await.unwrap().unwrap();
    let snapshot = started.snapshot.clone();
    let repository = fixture.path.clone();
    let progress =
        tokio::spawn(async move { client.commit_index_progress(repository, snapshot).await });
    let progress_result = tokio::time::timeout(HOST_PING_TIMEOUT, progress).await;
    let ping_result = tokio::time::timeout(HOST_PING_TIMEOUT, ping.ping()).await;

    release_tx.send(()).unwrap();
    occupied.await.unwrap().unwrap();
    let status = match progress_result.unwrap().unwrap() {
        Ok(status) => status,
        Err(_) => panic!("host progress failed"),
    };
    ping_result.unwrap().unwrap();
    assert_eq!(status.snapshot, started.snapshot);
}

#[tokio::test(flavor = "multi_thread")]
async fn graph_index_progress_preserves_gui_index_failure() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("gui-data");
    let store = Arc::new(store::open_app_sql_store(&data_dir).unwrap());
    let path = fixture.path.clone();
    let local = Local::open(path.clone(), path.clone(), path, false, false, None).unwrap();
    let scope = local.scope();
    let leases = Arc::new(
        agents::LeaseService::new(
            DEFAULT_RUN_CAPACITY,
            Arc::new(agents::SystemLeaseClock::default()),
        )
        .unwrap(),
    );
    let services = Arc::new(
        RunServices::new_isolated_no_accounts(
            Arc::clone(&scope),
            Arc::clone(&store),
            GitScheduler::new(Default::default()).unwrap(),
            Arc::clone(&leases),
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::default(),
        )
        .unwrap(),
    );
    let history = Arc::new(HistoryIndexService::new(
        Arc::new(store::open_in_memory().unwrap()),
        Arc::clone(&scope),
        GitScheduler::new(Default::default()).unwrap(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| Err(shared_errors::Error::Validation { reason: INDEX_FAILURE.to_owned() })),
    ));
    let admission = HistoryAdmission::new(
        Arc::clone(&scope),
        local.admission().unwrap(),
        HistoryOwner::in_process(),
    )
    .unwrap();
    let progress_admission = admission.clone();
    let started = history
        .start_admitted_history(fixture.path.to_str().unwrap().to_owned(), None, admission, false)
        .unwrap();
    let _host = start_conflict_host(
        &tokio::runtime::Handle::current(),
        &data_dir,
        None,
        HostServices { store, services, scope, leases, history: Arc::clone(&history) },
    )
    .unwrap();

    let mut failed = false;
    for _ in 0..INDEX_PROGRESS_POLLS {
        match history.progress(&progress_admission, &started.snapshot) {
            Err(shared_errors::Error::Validation { reason }) if reason.contains(INDEX_FAILURE) => {
                failed = true;
                break;
            }
            Ok(_) => tokio::time::sleep(INDEX_PROGRESS_POLL_DELAY).await,
            Err(error) => panic!("unexpected index failure: {error}"),
        }
    }
    assert!(failed);

    let (exit, reply) =
        index_progress_in_data_dir(&fixture.path, &data_dir, &started.snapshot, None);
    assert_eq!(exit, 2, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains(INDEX_FAILURE));
}

#[tokio::test]
async fn graph_index_progress_repeated_polls_share_one_live_target() {
    let fixture = common::repository();
    let global = GlobalArgs { repo: Some(fixture.path.clone()), ..GlobalArgs::default() };
    let target = Target::open(&global).await.unwrap();
    let started = target
        .read(ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false })
        .await
        .unwrap();
    let ReadResult::CommitIndexStatus(started) = started else {
        panic!("expected commit index status");
    };
    for _ in 0..REPEATED_PROGRESS_REQUESTS {
        let (exit, reply) = json_in(&fixture.path, ["graph", "index-progress", &started.snapshot]);
        assert_eq!(exit, i32::from(EXIT_UNAVAILABLE), "{reply}");
        assert_failure(&reply, "process_state_unavailable", "unavailable");
    }
    let mut previous_count = started.indexed_count;
    let mut completed = false;
    for _ in 0..INDEX_PROGRESS_POLLS {
        let result = target
            .read(ReadOperation::CommitIndexProgress { snapshot: started.snapshot.clone() })
            .await
            .unwrap();
        let ReadResult::CommitIndexProgress(progress) = result else {
            panic!("expected commit index progress");
        };
        assert_eq!(progress.snapshot, started.snapshot);
        assert!(progress.indexed_count >= previous_count);
        previous_count = progress.indexed_count;
        if progress.is_complete {
            completed = true;
            break;
        }
        tokio::time::sleep(INDEX_PROGRESS_POLL_DELAY).await;
    }
    assert!(completed);
    assert_eq!(previous_count, FIXTURE_COMMIT_COUNT);
    let repeated = target
        .read(ReadOperation::CommitIndexProgress { snapshot: started.snapshot })
        .await
        .unwrap();
    let ReadResult::CommitIndexProgress(repeated) = repeated else {
        panic!("expected repeated commit index progress");
    };
    assert_eq!(repeated.indexed_count, previous_count);
    assert!(repeated.is_complete);
    target.close().await.unwrap();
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
    let root = fixture.repo.find_commit(fixture.head).unwrap();
    let tree = root.tree().unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let main =
        fixture.repo.commit(Some("HEAD"), &signature, &signature, "main", &tree, &[&root]).unwrap();
    let topic = fixture
        .repo
        .commit(Some("refs/heads/topic"), &signature, &signature, "topic", &tree, &[&root])
        .unwrap();
    let topic = topic.to_string();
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
fn graph_page_refuses_invalid_pin_and_limit_above_the_bound() {
    let fixture = common::repository();
    let (pin_exit, pin) = json_in(&fixture.path, ["graph", "--pinned", "invalid"]);
    assert_eq!(pin_exit, 2, "{pin}");
    assert_failure(&pin, "validation", "invalid_input");

    let above_bound = (git_engine::GraphPageLimits::default().max_page_nodes + 1).to_string();
    let (limit_exit, limit) = json_in(&fixture.path, ["graph", "--limit", &above_bound]);
    assert_eq!(limit_exit, 2, "{limit}");
    assert_failure(&limit, "validation", "invalid_input");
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
