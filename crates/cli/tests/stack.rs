mod common;

use clap::Parser;
use common::{assert_failure, assert_success};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

const NATIVE_PROVENANCE: &str = "{\"kind\":\"native\"}";

fn json_data(data_dir: &Path, repository: &Path, arguments: &[&str]) -> (i32, Value) {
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

fn stacked_fixture() -> StackedFixture {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let trunk_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let trunk_commit = fixture.repo.find_commit(fixture.head).unwrap();
    let node_branch = "feature".to_owned();
    fixture.repo.branch(&node_branch, &trunk_commit, false).unwrap();

    let head_tree = trunk_commit.tree().unwrap();
    let blob = fixture.repo.blob(b"feature\n").unwrap();
    let mut builder = fixture.repo.treebuilder(Some(&head_tree)).unwrap();
    builder.insert("feature.txt", blob, 0o100644).unwrap();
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

    StackedFixture { fixture, data_dir, stack_id, trunk_branch, node_branch }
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

    let node_ref = format!("refs/heads/{}", stacked.node_branch);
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
    let invalid = [
        vec!["gv", "stack"],
        vec!["gv", "stack", "show"],
        vec!["gv", "stack", "show", ""],
        vec!["gv", "stack", "create"],
        vec!["gv", "stack", "create", "--payload", ""],
        vec!["gv", "stack", "delete", ""],
        vec!["gv", "stack", "continue", "op-1"],
        vec!["gv", "stack", "continue", "", "branch"],
        vec!["gv", "stack", "restore-points"],
    ];
    assert_eq!(invalid.len(), 9);
    for arguments in invalid {
        assert!(gitvane_cli::Cli::try_parse_from(arguments.clone()).is_err(), "{arguments:?}");
    }
}

#[test]
fn clap_parses_every_stack_subcommand_shape() {
    use gitvane_cli::commands::stack::StackCommand;
    use gitvane_cli::Command;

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
        Command::Stack { command: StackCommand::Preview { stack_id: "s1".to_owned() } }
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
