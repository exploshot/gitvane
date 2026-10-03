use crate::common;

use clap::{CommandFactory, Parser};
use common::{assert_failure, assert_success, close_and_wait, spawn_take};
use gitvane_core::stack_commands::{STACK_SERVICES, StackJobContext, sync_stack_impl};
use serde_json::Value;
use shared_errors::{Error, StackRejection};
use shared_types::Stack;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

const NATIVE_PROVENANCE: &str = "{\"kind\":\"native\"}";
const STACK_SUBCOMMAND: &str = "stack";
const STACK_READS: [&str; 7] = [
    "list",
    "show",
    "preview",
    "restore-points",
    "discover-local",
    "discover-provider",
    "reconcile",
];
const LEASE_OWNER: &str = "marc";
const LEASE_TASK: &str = "ngg-476";
const UNKNOWN_OPERATION: &str = "op-unknown";
const BUSY_EXIT: i32 = 6;

struct NoCancellation;

impl StackJobContext for NoCancellation {
    fn cancellation_requested(&self) -> shared_errors::Result<bool> {
        Ok(false)
    }

    fn complete_safe_point_cancellation(&self) -> shared_errors::Result<()> {
        Ok(())
    }
}

fn json_data(data_dir: &Path, repository: &Path, arguments: &[&str]) -> (i32, Value) {
    if !store::sql_database_path(data_dir).exists() {
        drop(store::open_app_sql_store(data_dir).unwrap());
    }
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

fn human_data(data_dir: &Path, repository: &Path, arguments: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .arg("--repo")
        .arg(repository)
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

struct StackedFixture {
    fixture: common::Fixture,
    data_dir: tempfile::TempDir,
    stack_id: String,
    trunk_branch: String,
    node_branch: String,
    payload: String,
}

fn advance_trunk(fixture: &common::Fixture, trunk_branch: &str) -> git2::Oid {
    std::fs::write(fixture.path.join(common::TRACKED), "two\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let new_tip = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "advance trunk", &tree, &[&parent])
        .unwrap();
    assert_eq!(fixture.repo.head().unwrap().shorthand().unwrap(), trunk_branch);
    new_tip
}

fn commit_on_branch(
    fixture: &common::Fixture,
    branch_name: &str,
    parent_oid: git2::Oid,
    message: &str,
) -> git2::Oid {
    let parent = fixture.repo.find_commit(parent_oid).unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let branch_ref = format!("refs/heads/{branch_name}");
    let tip =
        fixture.repo.commit(None, &signature, &signature, message, &tree, &[&parent]).unwrap();
    fixture.repo.find_reference(&branch_ref).unwrap().set_target(tip, message).unwrap();
    tip
}

fn stacked_fixture_with_node_edit(path: &str, content: &str) -> StackedFixture {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let trunk_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let trunk_commit = fixture.repo.find_commit(fixture.head).unwrap();
    let node_branch = "feature".to_owned();
    fixture.repo.branch(&node_branch, &trunk_commit, false).unwrap();

    let head_tree = trunk_commit.tree().unwrap();
    let blob = fixture.repo.blob(content.as_bytes()).unwrap();
    let mut builder = fixture.repo.treebuilder(Some(&head_tree)).unwrap();
    builder.insert(path, blob, 0o100644).unwrap();
    let tree = fixture.repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let node_ref = format!("refs/heads/{node_branch}");
    let feature_tip = fixture
        .repo
        .commit(Some(&node_ref), &signature, &signature, "feature work", &tree, &[&trunk_commit])
        .unwrap();

    let repo_path = fixture.path.to_str().unwrap().to_owned();
    let identity_path = git_engine::repository_identity(&repo_path).unwrap();
    let repository_identity =
        gitvane_core::stack_commands::path_to_utf8_owned(&identity_path).unwrap();

    let stack_id = "s1".to_owned();
    let payload = serde_json::json!({
        "id": stack_id,
        "repositoryIdentity": repository_identity,
        "trunkBranch": trunk_branch,
        "schemaVersion": shared_types::STACK_SCHEMA_VERSION,
        "provenance": serde_json::from_str::<Value>(NATIVE_PROVENANCE).unwrap(),
        "nodes": [{
            "branchName": node_branch,
            "tipOid": feature_tip.to_string(),
            "providerBinding": Value::Null,
        }],
        "edges": [{
            "childBranch": node_branch,
            "parentBranch": trunk_branch,
            "forkOid": fixture.head.to_string(),
            "primary": true,
        }],
        "nativeChainOverrides": [],
    })
    .to_string();

    let (exit, reply) =
        json_data(data_dir.path(), &fixture.path, &["stack", "create", "--payload", &payload]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.create", "create");
    assert_eq!(reply["result"]["data"]["id"], stack_id);
    drop(tree);
    drop(builder);
    drop(head_tree);
    drop(trunk_commit);

    StackedFixture { fixture, data_dir, stack_id, trunk_branch, node_branch, payload }
}

fn stacked_fixture() -> StackedFixture {
    stacked_fixture_with_node_edit("feature.txt", "feature\n")
}

#[test]
fn a_data_directory_without_a_database_is_initialized_for_stack_list() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let database = store::sql_database_path(data_dir.path());
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([STACK_SUBCOMMAND, "list", "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir.path())
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_success(&reply, "stack.list", "list");
    assert!(database.is_file());
}

#[test]
fn list_on_a_fresh_repository_is_empty() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let (exit, reply) = json_data(data_dir.path(), &fixture.path, &["stack", "list"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.list", "list");
    let stacks = reply["result"]["data"].as_array().unwrap();
    assert_eq!(stacks.len(), 0, "expected 0 stacks on a fresh repository, found {}", stacks.len());
}

#[test]
fn local_stack_discovery_is_available_through_the_cli() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let head = fixture.repo.head().unwrap();
    let trunk = head.shorthand().unwrap();
    let (exit, reply) = json_data(
        data_dir.path(),
        &fixture.path,
        &["stack", "discover-local", "--trunk-branch", trunk],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.discover-local", "discover");
    assert_eq!(reply["result"]["data"]["stacks"].as_array().unwrap().len(), 0);
    assert_eq!(reply["result"]["data"]["rejected"].as_array().unwrap().len(), 0);
}

#[test]
fn provider_stack_discovery_is_available_through_the_cli() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let head = fixture.repo.head().unwrap();
    let trunk = head.shorthand().unwrap();
    let (exit, reply) = json_data(
        data_dir.path(),
        &fixture.path,
        &["stack", "discover-provider", "--trunk-branch", trunk, "--links", "[]"],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.discover-provider", "discover");
    assert_eq!(reply["result"]["data"]["stacks"].as_array().unwrap().len(), 0);
    assert_eq!(reply["result"]["data"]["rejected"].as_array().unwrap().len(), 0);
}

#[test]
fn create_then_list_returns_exactly_one_stack() {
    let stacked = stacked_fixture();
    let (exit, reply) =
        json_data(stacked.data_dir.path(), &stacked.fixture.path, &["stack", "list"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.list", "list");
    let stacks = reply["result"]["data"].as_array().unwrap();
    assert_eq!(stacks.len(), 1, "expected exactly 1 stack after create, found {}", stacks.len());
    assert_eq!(stacks[0]["id"], stacked.stack_id);
    assert_eq!(stacks[0]["trunkBranch"], stacked.trunk_branch);
}

#[test]
fn update_persists_the_stack_payload() {
    let stacked = stacked_fixture();
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "update", stacked.stack_id.as_str(), "--payload", stacked.payload.as_str()],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.update", "update");
    assert_eq!(reply["result"]["data"]["id"], stacked.stack_id);
}

#[test]
fn reconcile_reports_current_stack_branch_tips() {
    let stacked = stacked_fixture();
    let node_ref = format!("refs/heads/{}", stacked.node_branch);
    let original_tip = stacked.fixture.repo.refname_to_id(&node_ref).unwrap();
    commit_on_branch(&stacked.fixture, &stacked.node_branch, original_tip, "advance feature");
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "reconcile", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.reconcile", "reconcile");
    let reconciliations = reply["result"]["data"].as_array().unwrap();
    assert_eq!(reconciliations.len(), 1, "expected one node reconciliation: {reply}");
    assert_eq!(reconciliations[0]["branchName"], stacked.node_branch);
}

#[test]
fn sync_adopts_fast_forwarded_stack_branch_tips() {
    let stacked = stacked_fixture();
    let node_ref = format!("refs/heads/{}", stacked.node_branch);
    let original_tip = stacked.fixture.repo.refname_to_id(&node_ref).unwrap();
    let new_tip =
        commit_on_branch(&stacked.fixture, &stacked.node_branch, original_tip, "advance feature");
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "sync", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.sync", "sync");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "expected one synchronized node: {reply}");
    assert_eq!(nodes[0]["tipOid"], new_tip.to_string());
}

#[tokio::test]
async fn sync_refuses_a_stack_changed_after_its_snapshot_was_loaded() {
    let stacked = stacked_fixture();
    let (exit, show_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 0, "{show_reply}");
    let stale: Stack = serde_json::from_value(show_reply["result"]["data"].clone()).unwrap();
    let mut updated_payload: Value = serde_json::from_str(&stacked.payload).unwrap();
    updated_payload["frozenBranches"] = serde_json::json!([stacked.node_branch.clone()]);
    let updated_payload = updated_payload.to_string();
    let (exit, update_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "update", stacked.stack_id.as_str(), "--payload", &updated_payload],
    );
    assert_eq!(exit, 0, "{update_reply}");
    assert_success(&update_reply, "stack.update", "update");
    assert_eq!(
        update_reply["result"]["data"]["frozenBranches"],
        serde_json::json!([stacked.node_branch.clone()])
    );
    let node_ref = format!("refs/heads/{}", stacked.node_branch);
    let original_tip = stacked.fixture.repo.refname_to_id(&node_ref).unwrap();
    commit_on_branch(&stacked.fixture, &stacked.node_branch, original_tip, "advance feature");
    let store = Arc::new(store::open_app_sql_store(stacked.data_dir.path()).unwrap());
    let repo_path = stacked.fixture.path.to_str().unwrap().to_owned();
    let canonical = stacked.fixture.path.canonicalize().unwrap();
    let error = tokio::task::spawn_blocking(move || {
        sync_stack_impl(&STACK_SERVICES, store, repo_path, stale, canonical, &NoCancellation)
    })
    .await
    .unwrap()
    .expect_err("stale stack must be rejected");
    assert!(
        matches!(
            &error,
            Error::Stack { reason: StackRejection::StackSyncStale { stack_id } }
                if stack_id == &stacked.stack_id
        ),
        "unexpected sync refusal: {error:?}"
    );
    let (exit, persisted) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 0, "{persisted}");
    let nodes = persisted["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "expected one stored node: {persisted}");
    assert_eq!(nodes[0]["tipOid"], original_tip.to_string());
    let frozen = persisted["result"]["data"]["frozenBranches"].as_array().unwrap();
    assert_eq!(frozen.len(), 1, "expected one retained frozen branch: {persisted}");
    assert_eq!(frozen[0], stacked.node_branch);
}

#[test]
fn sync_refuses_a_rewritten_stack_branch_tip() {
    let stacked = stacked_fixture();
    let rewritten_tip = commit_on_branch(
        &stacked.fixture,
        &stacked.node_branch,
        stacked.fixture.head,
        "rewrite feature",
    );
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "sync", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 4, "{reply}");
    assert_failure(&reply, "stack", "refused");
    assert!(reply["message"].as_str().unwrap().contains(&stacked.node_branch));
    assert_eq!(stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap(), rewritten_tip);
}

#[test]
fn sync_refuses_a_missing_stack_branch_tip() {
    let stacked = stacked_fixture();
    stacked
        .fixture
        .repo
        .find_branch(&stacked.node_branch, git2::BranchType::Local)
        .unwrap()
        .delete()
        .unwrap();
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "sync", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 4, "{reply}");
    assert_failure(&reply, "stack", "refused");
    assert!(reply["message"].as_str().unwrap().contains(&stacked.node_branch));
}

#[test]
fn delete_removes_the_stack_from_subsequent_listings() {
    let stacked = stacked_fixture();
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "delete", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.delete", "delete");

    let (exit, list_reply) =
        json_data(stacked.data_dir.path(), &stacked.fixture.path, &["stack", "list"]);
    assert_eq!(exit, 0, "{list_reply}");
    let stacks = list_reply["result"]["data"].as_array().unwrap();
    assert_eq!(stacks.len(), 0, "expected 0 stacks after delete, found {}", stacks.len());
}

#[test]
fn show_of_unknown_stack_id_is_a_typed_not_found_refusal() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let (exit, reply) =
        json_data(data_dir.path(), &fixture.path, &["stack", "show", "does-not-exist"]);
    assert_eq!(exit, 3);
    assert_failure(&reply, "record_not_found", "not_found");
}

#[test]
fn preview_and_restack_move_the_stacked_branch_onto_the_advanced_trunk() {
    let stacked = stacked_fixture();
    let node_ref = format!("refs/heads/{}", stacked.node_branch);
    let original_node_tip = stacked.fixture.repo.refname_to_id(&node_ref).unwrap();
    let new_trunk_tip = advance_trunk(&stacked.fixture, &stacked.trunk_branch);

    let (exit, preview_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "preview", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 0, "{preview_reply}");
    assert_success(&preview_reply, "stack.preview", "preview");
    let after_edges = preview_reply["result"]["data"]["afterEdges"].as_array().unwrap();
    assert_eq!(after_edges.len(), 1, "expected exactly 1 edge, found {}", after_edges.len());
    assert_eq!(after_edges[0]["parentBranch"], stacked.trunk_branch);
    assert_eq!(after_edges[0]["childBranch"], stacked.node_branch);

    let (exit, restack_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "restack", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 0, "{restack_reply}");
    assert_success(&restack_reply, "stack.restack", "restack");

    let new_node_tip = stacked.fixture.repo.refname_to_id(&node_ref).unwrap();
    let node_commit = stacked.fixture.repo.find_commit(new_node_tip).unwrap();
    assert_eq!(node_commit.parent_count(), 1, "restacked node should keep exactly one parent");
    assert_eq!(node_commit.parent_id(0).unwrap(), new_trunk_tip);

    let (exit, points_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "restore-points", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 0, "{points_reply}");
    assert_success(&points_reply, "stack.restore-points", "restorePoints");
    let points = points_reply["result"]["data"].as_array().unwrap();
    assert_eq!(points.len(), 1, "one restack yields exactly one restore point");
    for point in points {
        assert_eq!(point["stackId"], stacked.stack_id);
    }
    let operation_id = restack_reply["result"]["data"]["id"].as_str().unwrap();
    assert_eq!(points[0]["operationId"], operation_id);
    assert_eq!(points[0]["status"]["kind"], "restorable");
    let (restore_exit, restore_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "restore", operation_id],
    );
    assert_eq!(restore_exit, 0, "{restore_reply}");
    assert_success(&restore_reply, "stack.restore", "restore");
    assert_eq!(stacked.fixture.repo.refname_to_id(&node_ref).unwrap(), original_node_tip);
}

#[test]
fn preview_flags_show_clean_restack_verdict_and_existing_topology() {
    let stacked = stacked_fixture();
    advance_trunk(&stacked.fixture, &stacked.trunk_branch);
    let original_tip = stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap();
    let default_text = human_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "preview", stacked.stack_id.as_str()],
    );
    assert!(default_text.starts_with("Restack preview\n"), "{default_text}");
    assert!(!default_text.contains("Current topology\n"), "{default_text}");
    assert!(!default_text.contains("Node verdicts\n"), "{default_text}");

    let text = human_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "preview", stacked.stack_id.as_str(), "--show-before", "--show-verdicts"],
    );
    assert!(text.contains("Current topology\n"), "{text}");
    assert!(text.contains("CURRENT TIP"), "{text}");
    assert!(text.contains(&original_tip.to_string()), "{text}");
    assert!(text.contains("Restack preview\n"), "{text}");
    assert!(text.contains("Node verdicts\n"), "{text}");
    assert!(text.contains(&stacked.node_branch), "{text}");
    assert!(text.contains("clean"), "{text}");
    assert_eq!(stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap(), original_tip);
}

#[test]
fn preview_verdicts_expose_an_isolated_conflict_without_restacking() {
    let stacked = stacked_fixture_with_node_edit(common::TRACKED, "node edit\n");
    advance_trunk(&stacked.fixture, &stacked.trunk_branch);
    let original_tip = stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap();

    let text = human_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "preview", stacked.stack_id.as_str(), "--show-verdicts"],
    );
    assert!(text.contains("Node verdicts\n"), "{text}");
    assert!(text.contains("needs resolution"), "{text}");
    assert!(text.contains(&stacked.node_branch), "{text}");
    assert_eq!(stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap(), original_tip);
}

#[tokio::test]
async fn restack_conflict_returns_typed_failure_and_preserves_paused_operation() {
    let stacked = stacked_fixture_with_node_edit(common::TRACKED, "node edit\n");
    let original_tip = stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap();
    advance_trunk(&stacked.fixture, &stacked.trunk_branch);

    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "restack", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 5, "{reply}");
    assert_failure(&reply, "stack_restack_conflict", "conflict");
    assert!(reply["message"].as_str().unwrap().contains(&stacked.node_branch));
    assert_eq!(stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap(), original_tip);

    let store = store::open_app_sql_store(stacked.data_dir.path()).unwrap();
    let identity = git_engine::repository_identity(stacked.fixture.path.to_str().unwrap()).unwrap();
    let operations = gitvane_core::stack_commands::list_incomplete_stack_operations_impl(
        &gitvane_core::stack_commands::STACK_SERVICES,
        &store,
        identity,
    )
    .await
    .unwrap();
    assert_eq!(operations.len(), 1, "expected one persisted pause: {operations:?}");
    let shared_types::StackOperationState::Paused { pauses } = &operations[0].state else {
        panic!("expected persisted paused restack: {operations:?}");
    };
    assert_eq!(pauses.len(), 1, "expected one conflict pause: {pauses:?}");
    assert_eq!(pauses[0].reason, shared_types::StackPauseReason::Conflict);
    assert_eq!(pauses[0].conflicted_paths, vec![common::TRACKED.to_owned()]);
    let pause_repo = git2::Repository::open(&pauses[0].worktree_path).unwrap();
    let mut pause_index = pause_repo.index().unwrap();
    pause_index.read(true).unwrap();
    assert!(pause_index.has_conflicts());
    assert!(reply["message"].as_str().unwrap().contains(operations[0].id.as_str()));
}

#[tokio::test]
async fn abort_from_a_real_conflict_pause_preserves_the_original_branch() {
    let stacked = stacked_fixture_with_node_edit(common::TRACKED, "node edit\n");
    let original_tip = stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap();
    advance_trunk(&stacked.fixture, &stacked.trunk_branch);
    let (restack_exit, restack_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "restack", stacked.stack_id.as_str()],
    );
    assert_eq!(restack_exit, 5, "{restack_reply}");
    let store = store::open_app_sql_store(stacked.data_dir.path()).unwrap();
    let identity = git_engine::repository_identity(stacked.fixture.path.to_str().unwrap()).unwrap();
    let operations = gitvane_core::stack_commands::list_incomplete_stack_operations_impl(
        &gitvane_core::stack_commands::STACK_SERVICES,
        &store,
        identity,
    )
    .await
    .unwrap();
    assert_eq!(operations.len(), 1);
    let (abort_exit, abort_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "abort", operations[0].id.as_str()],
    );
    assert_eq!(abort_exit, 0, "{abort_reply}");
    assert_success(&abort_reply, "stack.abort", "abort");
    assert_eq!(abort_reply["result"]["data"]["state"]["kind"], "aborted");
    assert_eq!(stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap(), original_tip);
}

#[tokio::test]
async fn skip_from_a_real_conflict_pause_keeps_the_skipped_branch() {
    let stacked = stacked_fixture_with_node_edit(common::TRACKED, "node edit\n");
    let original_tip = stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap();
    advance_trunk(&stacked.fixture, &stacked.trunk_branch);
    let (restack_exit, restack_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "restack", stacked.stack_id.as_str()],
    );
    assert_eq!(restack_exit, 5, "{restack_reply}");
    let store = store::open_app_sql_store(stacked.data_dir.path()).unwrap();
    let identity = git_engine::repository_identity(stacked.fixture.path.to_str().unwrap()).unwrap();
    let operations = gitvane_core::stack_commands::list_incomplete_stack_operations_impl(
        &gitvane_core::stack_commands::STACK_SERVICES,
        &store,
        identity,
    )
    .await
    .unwrap();
    assert_eq!(operations.len(), 1);
    let (skip_exit, skip_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "skip", operations[0].id.as_str(), stacked.node_branch.as_str()],
    );
    assert_eq!(skip_exit, 0, "{skip_reply}");
    assert_success(&skip_reply, "stack.skip", "skip");
    assert_eq!(skip_reply["result"]["data"]["state"]["kind"], "completed");
    assert_eq!(stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap(), original_tip);
}

#[tokio::test]
async fn continue_resolved_conflict_updates_stack_show_and_list_to_the_git_ref() {
    let stacked = stacked_fixture_with_node_edit(common::TRACKED, "node edit\n");
    let original_tip = stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap();
    let new_trunk_tip = advance_trunk(&stacked.fixture, &stacked.trunk_branch);
    let (restack_exit, restack_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "restack", stacked.stack_id.as_str()],
    );
    assert_eq!(restack_exit, 5, "{restack_reply}");
    assert_failure(&restack_reply, "stack_restack_conflict", "conflict");

    let store = store::open_app_sql_store(stacked.data_dir.path()).unwrap();
    let identity = git_engine::repository_identity(stacked.fixture.path.to_str().unwrap()).unwrap();
    let operations = gitvane_core::stack_commands::list_incomplete_stack_operations_impl(
        &gitvane_core::stack_commands::STACK_SERVICES,
        &store,
        identity,
    )
    .await
    .unwrap();
    assert_eq!(operations.len(), 1, "expected one paused operation: {operations:?}");
    let shared_types::StackOperationState::Paused { pauses } = &operations[0].state else {
        panic!("expected paused restack: {operations:?}");
    };
    assert_eq!(pauses.len(), 1, "expected one conflict pause: {pauses:?}");
    let pause_path = Path::new(&pauses[0].worktree_path);
    let pause_repo = git2::Repository::open(pause_path).unwrap();
    std::fs::write(pause_path.join(common::TRACKED), "resolved\n").unwrap();
    let mut index = pause_repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    assert!(!index.has_conflicts());

    let (continue_exit, continue_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "continue", operations[0].id.as_str(), stacked.node_branch.as_str()],
    );
    assert_eq!(continue_exit, 0, "{continue_reply}");
    assert_success(&continue_reply, "stack.continue", "continue");
    assert_eq!(continue_reply["result"]["data"]["state"]["kind"], "completed");

    let actual_tip = stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap();
    assert_ne!(actual_tip, original_tip);
    let resolved_commit = stacked.fixture.repo.find_commit(actual_tip).unwrap();
    assert_eq!(resolved_commit.parent_id(0).unwrap(), new_trunk_tip);

    let (show_exit, show_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", stacked.stack_id.as_str()],
    );
    assert_eq!(show_exit, 0, "{show_reply}");
    assert_success(&show_reply, "stack.show", "show");
    let shown_nodes = show_reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(shown_nodes.len(), 1, "expected one stack node: {shown_nodes:?}");
    assert_eq!(shown_nodes[0]["tipOid"], actual_tip.to_string());
    let shown_edges = show_reply["result"]["data"]["edges"].as_array().unwrap();
    assert_eq!(shown_edges.len(), 1, "expected one stack edge: {shown_edges:?}");
    assert_eq!(shown_edges[0]["forkOid"], new_trunk_tip.to_string());

    let (list_exit, list_reply) =
        json_data(stacked.data_dir.path(), &stacked.fixture.path, &["stack", "list"]);
    assert_eq!(list_exit, 0, "{list_reply}");
    assert_success(&list_reply, "stack.list", "list");
    let listed_stacks = list_reply["result"]["data"].as_array().unwrap();
    assert_eq!(listed_stacks.len(), 1, "expected one stack: {listed_stacks:?}");
    let listed_nodes = listed_stacks[0]["nodes"].as_array().unwrap();
    assert_eq!(listed_nodes.len(), 1, "expected one listed node: {listed_nodes:?}");
    assert_eq!(listed_nodes[0]["tipOid"], actual_tip.to_string());
}

#[test]
fn empty_data_dir_env_var_is_refused_with_invalid_input() {
    let fixture = common::repository();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["stack", "list", "--json"])
        .arg("--repo")
        .arg(&fixture.path)
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, "")
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.status.code(), Some(2));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn remote_targeting_is_rejected_before_touching_the_local_repository() {
    let data_dir = tempfile::tempdir().unwrap();
    let runtime_dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["stack", "list", "--remote"])
        .arg(runtime_dir.path())
        .args(["--grant", "main", "--json"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir.path())
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.status.code(), Some(8));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "remote_transport", "transport");
}

#[test]
fn clap_rejects_missing_and_empty_stack_arguments() {
    let command = gitvane_cli::Cli::command();
    let stack = command.find_subcommand(STACK_SUBCOMMAND).unwrap();
    let names: Vec<&str> = stack.get_subcommands().map(|sub| sub.get_name()).collect();
    let bare: Vec<Vec<&str>> = stack
        .get_subcommands()
        .filter(|sub| sub.get_arguments().any(|argument| argument.is_required_set()))
        .map(|sub| vec!["gv", STACK_SUBCOMMAND, sub.get_name()])
        .collect();
    assert_eq!(bare.len() + 1, names.len(), "only list takes no argument: {names:?}");
    let mut invalid = vec![vec!["gv", STACK_SUBCOMMAND]];
    invalid.extend(bare);
    invalid.extend([
        vec!["gv", "stack", "show", ""],
        vec!["gv", "stack", "create", "--payload", ""],
        vec!["gv", "stack", "delete", ""],
        vec!["gv", "stack", "continue", "op-1"],
        vec!["gv", "stack", "continue", "", "branch"],
    ]);
    let accepted: Vec<&Vec<&str>> = invalid
        .iter()
        .filter(|arguments| gitvane_cli::Cli::try_parse_from(arguments.iter().copied()).is_ok())
        .collect();
    assert!(invalid.len() > names.len(), "{} invalid shapes", invalid.len());
    assert!(accepted.is_empty(), "{accepted:?}");
}

#[test]
fn clap_parses_every_stack_subcommand_shape() {
    use gitvane_cli::Command;
    use gitvane_cli::commands::stack::StackCommand;

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "list"]).unwrap();
    assert_eq!(cli.command, Command::Stack { command: StackCommand::List });

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "show", "s1"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack { command: StackCommand::Show { stack_id: "s1".to_owned() } }
    );

    let cli =
        gitvane_cli::Cli::try_parse_from(["gv", "stack", "create", "--payload", "{}"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack { command: StackCommand::Create { payload: "{}".to_owned() } }
    );

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "delete", "s1"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack { command: StackCommand::Delete { stack_id: "s1".to_owned() } }
    );

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "preview", "s1"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::Preview {
                stack_id: "s1".to_owned(),
                show_before: false,
                show_verdicts: false,
            }
        }
    );

    let cli = gitvane_cli::Cli::try_parse_from([
        "gv",
        "stack",
        "preview",
        "s1",
        "--show-before",
        "--show-verdicts",
    ])
    .unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::Preview {
                stack_id: "s1".to_owned(),
                show_before: true,
                show_verdicts: true,
            }
        }
    );

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "restack", "s1"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack { command: StackCommand::Restack { stack_id: "s1".to_owned() } }
    );

    let cli =
        gitvane_cli::Cli::try_parse_from(["gv", "stack", "continue", "op-1", "feature"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::Continue {
                operation_id: "op-1".to_owned(),
                branch_name: "feature".to_owned(),
            }
        }
    );

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "skip", "op-1", "feature"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::Skip {
                operation_id: "op-1".to_owned(),
                branch_name: "feature".to_owned(),
            }
        }
    );

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "abort", "op-1"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack { command: StackCommand::Abort { operation_id: "op-1".to_owned() } }
    );

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "restore-points", "s1"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack { command: StackCommand::RestorePoints { stack_id: "s1".to_owned() } }
    );

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "restore", "op-1"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack { command: StackCommand::Restore { operation_id: "op-1".to_owned() } }
    );
}

#[test]
fn human_readable_output_matches_the_table_view() {
    let stacked = stacked_fixture();
    let text = human_data(stacked.data_dir.path(), &stacked.fixture.path, &["stack", "list"]);
    assert!(text.starts_with("Stacks\nID"), "{text}");
    assert!(text.contains(&stacked.stack_id));

    let text = human_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", stacked.stack_id.as_str()],
    );
    let expected_title = format!("Stack {} (trunk {})", stacked.stack_id, stacked.trunk_branch);
    assert!(text.starts_with(&expected_title), "{text}");
    assert!(text.contains(&stacked.node_branch));
}

#[test]
fn every_stack_mutation_is_refused_as_busy_under_a_held_lease() {
    let stacked = stacked_fixture();
    let stack_id = stacked.stack_id.as_str();
    let node = stacked.node_branch.as_str();
    let mutations: Vec<Vec<&str>> = vec![
        vec!["create", "--payload", stacked.payload.as_str()],
        vec!["update", stack_id, "--payload", stacked.payload.as_str()],
        vec!["delete", stack_id],
        vec!["sync", stack_id],
        vec!["restack", stack_id],
        vec!["continue", UNKNOWN_OPERATION, node],
        vec!["skip", UNKNOWN_OPERATION, node],
        vec!["abort", UNKNOWN_OPERATION],
        vec!["restore", UNKNOWN_OPERATION],
    ];
    let command = gitvane_cli::Cli::command();
    let stack = command.find_subcommand(STACK_SUBCOMMAND).unwrap();
    let mut expected: Vec<&str> = stack
        .get_subcommands()
        .map(|sub| sub.get_name())
        .filter(|name| !STACK_READS.contains(name))
        .collect();
    expected.sort_unstable();
    let mut covered: Vec<&str> = mutations.iter().map(|arguments| arguments[0]).collect();
    covered.sort_unstable();
    assert!(!expected.is_empty());
    assert_eq!(covered, expected);

    let held = spawn_take(&stacked.fixture.path, LEASE_OWNER, LEASE_TASK);
    assert_success(&held.reply, "lease.take", "lease");
    let mut refused = 0;
    for arguments in &mutations {
        let mut full = vec![STACK_SUBCOMMAND];
        full.extend(arguments.iter().copied());
        let (exit, reply) = json_data(stacked.data_dir.path(), &stacked.fixture.path, &full);
        assert_eq!(exit, BUSY_EXIT, "{arguments:?}: {reply}");
        assert_failure(&reply, "worktree_occupied_by_agent", "busy");
        refused += 1;
    }
    assert_eq!(refused, mutations.len());
    let (exit, listed) =
        json_data(stacked.data_dir.path(), &stacked.fixture.path, &[STACK_SUBCOMMAND, "list"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["result"]["data"].as_array().unwrap().len(), 1);
    assert_success(&close_and_wait(held), "lease.release", "lease");

    let (exit, deleted) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &[STACK_SUBCOMMAND, "delete", stack_id],
    );
    assert_eq!(exit, 0, "{deleted}");
    assert_success(&deleted, "stack.delete", "delete");
}
