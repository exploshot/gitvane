use crate::common;
use providers::transport::SpendCaller;

use clap::{CommandFactory, Parser};
use common::{assert_failure, assert_success, close_and_wait, spawn_take};
use gitvane_cli::commands::stack::{self, PlanCommand, StackCommand};
use gitvane_cli::commands::transport::TokenArgs;
use gitvane_cli::{Failure, GlobalArgs, Target};
use gitvane_core::stack_commands::{STACK_SERVICES, StackJobContext, sync_stack_impl};
use serde_json::Value;
use shared_errors::{Error, StackRejection};
use shared_types::Stack;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

const NATIVE_PROVENANCE: &str = "{\"kind\":\"native\"}";
const STACK_SUBCOMMAND: &str = "stack";
const STACK_READS: [&str; 21] = [
    "list",
    "candidates",
    "show",
    "preview",
    "restore-points",
    "discover-local",
    "discover-provider",
    "reconcile",
    "submit-preview",
    "land-preview",
    "bind-provider-preview",
    "overlaps",
    "revision",
    "branches",
    "operation",
    "incomplete",
    "recoverable",
    "import-preview",
    "projection",
    "navigation",
    "detect-merge",
];
const STACK_RECOVERY_MUTATIONS: [&str; 5] =
    ["dropped", "import", "reparent", "refresh-restore", "restore-backup"];
const STACK_PROVIDER_MUTATIONS: [&str; 6] =
    ["submit", "submit-recover", "land", "land-recover", "bind-provider", "adopt-remote"];
const LEASE_OWNER: &str = "marc";
const LEASE_TASK: &str = "ngg-476";
const UNKNOWN_OPERATION: &str = "op-unknown";
const BUSY_EXIT: i32 = 6;
const CONFIRMATION_VERSION: u32 = 1;
const LAND_TOKEN_ENV: &str = "GV_LAND_TEST_TOKEN";
const LAND_LINKED_WORKTREE: &str = "linked-land";
const BIND_OPEN_PR_NUMBER: u64 = 17;
const BIND_SECOND_PR_NUMBER: u64 = 18;
const ADOPTION_UPPER_BRANCH: &str = "feature-top";
const BIND_MERGED_PR_NUMBER: u64 = 21;
const BIND_FORK_REPOSITORY_ID: u64 = 99;
const BIND_LAND_REMOTE: &str = "origin";
const BIND_UNEXPECTED_LAND_WRITE: &str = "unexpected land write";
const UNAVAILABLE_LINKED_WORKTREE: &str = "linked-unavailable";
const BIND_TEST_STORE_REVISION: i64 = 0;
const LOCAL_CHAIN_BRANCHES: [&str; 3] = ["feature/z", "feature/a", "feature/m"];
const UNRELATED_LOCAL_BRANCH: &str = "other";
const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
#[cfg(unix)]
const GUI_OWNER_LOCK_SUFFIX: &str = "-gui.lock";
const REMOTE_CANDIDATE_REMOTE: &str = "origin";
const REMOTE_CANDIDATE_HOST: &str = "github.com";
const REMOTE_CANDIDATE_FULL_PATH: &str = "group/project";
const REMOTE_CANDIDATE_MIRROR_DIRECTORY: &str = "remote-mirror.git";
const REMOTE_CANDIDATE_REWRITE_KEY_PREFIX: &str = "url.";
const REMOTE_CANDIDATE_REWRITE_KEY_SUFFIX: &str = ".insteadOf";
const REMOTE_CANDIDATE_BRANCH_A: &str = "feature-a";
const REMOTE_CANDIDATE_BRANCH_B: &str = "feature-b";
const REMOTE_CANDIDATE_PR_A: i32 = 101;
const REMOTE_CANDIDATE_PR_B: i32 = 102;

#[cfg(unix)]
fn assert_no_gui_owner(data_dir: &Path) {
    let lock_path =
        store::sidecar_path(&store::durable_engine_path(data_dir), GUI_OWNER_LOCK_SUFFIX);
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)
        .expect("GUI owner lock file");
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .expect("zero GUI owners");
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::Unlock).expect("release GUI owner probe");
}

fn reopen_gui_owner(data_dir: &Path) -> store::SqlStore {
    #[cfg(unix)]
    assert_no_gui_owner(data_dir);
    store::open_app_sql_store(data_dir).expect("reopened GUI owner")
}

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
    if !store::durable_engine_path(data_dir).exists() {
        let store = store::open_app_sql_store(data_dir).unwrap();
        drop(store);
        #[cfg(unix)]
        assert_no_gui_owner(data_dir);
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

fn create_branch_commit(
    fixture: &common::Fixture,
    branch_name: &str,
    parent_oid: git2::Oid,
) -> git2::Oid {
    let parent = fixture.repo.find_commit(parent_oid).unwrap();
    fixture.repo.branch(branch_name, &parent, false).unwrap();
    commit_on_branch(fixture, branch_name, parent_oid, branch_name)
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

fn plan_payload(display_name: &str, branch: &str) -> String {
    serde_json::json!({
        "display_name": display_name,
        "layers": [{
            "id": 1,
            "branch_name": branch,
            "title": "",
            "source": { "Existing": { "branch": branch } },
        }],
    })
    .to_string()
}

fn verify_plan_create_stores_the_stack_and_rejects_duplicate_branches() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("feature", &parent, false).unwrap();
    commit_on_branch(&fixture, "feature", fixture.head, "feature work");
    let payload = plan_payload("Delivery", "feature");

    let (set_exit, saved) = json_data(
        data_dir.path(),
        &fixture.path,
        &["stack", "plan", "set", "--payload", payload.as_str()],
    );
    assert_eq!(set_exit, 0, "{saved}");
    assert_success(&saved, "stack.plan-set", "planSet");
    let (exit, created) = json_data(data_dir.path(), &fixture.path, &["stack", "plan", "create"]);
    assert_eq!(exit, 0, "{created}");
    assert_success(&created, "stack.plan-create", "planCreate");
    assert_eq!(created["result"]["data"]["displayName"], "Delivery");
    assert_eq!(created["result"]["data"]["nodes"].as_array().unwrap().len(), 1);

    let (list_exit, listed) = json_data(data_dir.path(), &fixture.path, &["stack", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    assert_eq!(listed["result"]["data"]["stacks"].as_array().unwrap().len(), 1);

    let (resave_exit, resaved) = json_data(
        data_dir.path(),
        &fixture.path,
        &["stack", "plan", "set", "--payload", payload.as_str()],
    );
    assert_eq!(resave_exit, 0, "{resaved}");
    let (duplicate_exit, duplicate) =
        json_data(data_dir.path(), &fixture.path, &["stack", "plan", "create"]);
    assert_ne!(duplicate_exit, 0);
    assert_failure(&duplicate, "stack", "refused");
}

fn verify_plan_create_rejects_invalid_name_without_persisting() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("feature", &parent, false).unwrap();
    let payload = plan_payload("  ", "feature");
    let (set_exit, saved) = json_data(
        data_dir.path(),
        &fixture.path,
        &["stack", "plan", "set", "--payload", payload.as_str()],
    );
    assert_eq!(set_exit, 0, "{saved}");
    let (exit, rejected) = json_data(data_dir.path(), &fixture.path, &["stack", "plan", "create"]);
    assert_ne!(exit, 0);
    assert_failure(&rejected, "validation", "invalid_input");
    let (list_exit, listed) = json_data(data_dir.path(), &fixture.path, &["stack", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    assert_eq!(listed["result"]["data"]["stacks"].as_array().unwrap().len(), 0);
}

#[test]
fn a_data_directory_without_a_database_is_initialized_for_stack_list() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let database = store::durable_engine_path(data_dir.path());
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
    let stacks = reply["result"]["data"]["stacks"].as_array().unwrap();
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
fn list_and_explicit_discovery_agree_on_a_plain_local_chain() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let trunk = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let first = create_branch_commit(&fixture, LOCAL_CHAIN_BRANCHES[0], fixture.head);
    let second = create_branch_commit(&fixture, LOCAL_CHAIN_BRANCHES[1], first);
    create_branch_commit(&fixture, LOCAL_CHAIN_BRANCHES[2], second);
    create_branch_commit(&fixture, UNRELATED_LOCAL_BRANCH, fixture.head);
    fixture
        .repo
        .set_head(&format!("{LOCAL_BRANCH_REF_PREFIX}{}", LOCAL_CHAIN_BRANCHES[2]))
        .unwrap();

    let (list_exit, listing) = json_data(data_dir.path(), &fixture.path, &["stack", "list"]);
    assert_eq!(list_exit, 0, "{listing}");
    assert_success(&listing, "stack.list", "list");
    let stacks = listing["result"]["data"]["stacks"].as_array().unwrap();
    assert!(stacks.is_empty());
    let candidates = listing["result"]["data"]["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0]["stack"];
    let nodes = candidate["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), LOCAL_CHAIN_BRANCHES.len());
    let names: Vec<&str> = nodes.iter().map(|node| node["branchName"].as_str().unwrap()).collect();
    assert_eq!(names, LOCAL_CHAIN_BRANCHES);
    assert!(nodes.iter().all(|node| node["branchName"] != UNRELATED_LOCAL_BRANCH));
    let listed_id = candidate["id"].as_str().unwrap();
    let (missing_exit, missing) =
        json_data(data_dir.path(), &fixture.path, &["stack", "show", listed_id]);
    assert_ne!(missing_exit, 0, "{missing}");
    let (adopt_exit, adopted) =
        json_data(data_dir.path(), &fixture.path, &["stack", "adopt", listed_id]);
    assert_eq!(adopt_exit, 0, "{adopted}");
    assert_success(&adopted, "stack.adopt", "adopt");
    assert_eq!(adopted["result"]["data"]["id"], listed_id);
    let (show_exit, shown) =
        json_data(data_dir.path(), &fixture.path, &["stack", "show", listed_id]);
    assert_eq!(show_exit, 0, "{shown}");
    assert_success(&shown, "stack.show", "show");
    assert_eq!(shown["result"]["data"]["id"], listed_id);

    let (discover_exit, discovery) = json_data(
        data_dir.path(),
        &fixture.path,
        &["stack", "discover-local", "--trunk-branch", &trunk],
    );
    assert_eq!(discover_exit, 0, "{discovery}");
    assert_success(&discovery, "stack.discover-local", "discover");
    let discovered = discovery["result"]["data"]["stacks"].as_array().unwrap();
    assert_eq!(discovered.len(), 1);
    assert_eq!(*candidate, discovered[0]);
}

#[test]
fn discovery_keeps_a_descendant_under_its_amended_parent() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let trunk = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let lower = create_branch_commit(&fixture, LOCAL_CHAIN_BRANCHES[0], fixture.head);
    create_branch_commit(&fixture, LOCAL_CHAIN_BRANCHES[1], lower);
    commit_on_branch(&fixture, LOCAL_CHAIN_BRANCHES[0], fixture.head, "amended lower");

    let (exit, discovery) = json_data(
        data_dir.path(),
        &fixture.path,
        &["stack", "discover-local", "--trunk-branch", &trunk],
    );
    assert_eq!(exit, 0, "{discovery}");
    let discovered = discovery["result"]["data"]["stacks"].as_array().unwrap();
    assert_eq!(discovered.len(), 1);
    let edges = discovered[0]["edges"].as_array().unwrap();
    let upper_edge =
        edges.iter().find(|edge| edge["childBranch"] == LOCAL_CHAIN_BRANCHES[1]).unwrap();
    assert_eq!(upper_edge["parentBranch"], LOCAL_CHAIN_BRANCHES[0]);
}

#[test]
fn discovery_gives_diverged_siblings_no_false_parent() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let trunk = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let [first, sibling, dependent] = LOCAL_CHAIN_BRANCHES;
    let shared = create_branch_commit(&fixture, first, fixture.head);
    let sibling_base = fixture.repo.find_commit(shared).unwrap();
    fixture.repo.branch(sibling, &sibling_base, false).unwrap();
    commit_on_branch(&fixture, sibling, shared, "sibling advance");
    let first_tip = commit_on_branch(&fixture, first, shared, "first advance");
    create_branch_commit(&fixture, dependent, first_tip);

    let (exit, discovery) = json_data(
        data_dir.path(),
        &fixture.path,
        &["stack", "discover-local", "--trunk-branch", &trunk],
    );
    assert_eq!(exit, 0, "{discovery}");
    let discovered = discovery["result"]["data"]["stacks"].as_array().unwrap();
    let edges: Vec<&Value> =
        discovered.iter().flat_map(|stack| stack["edges"].as_array().unwrap()).collect();
    let parent_of = |child: &str| -> Option<&str> {
        edges
            .iter()
            .find(|edge| edge["childBranch"] == child)
            .map(|edge| edge["parentBranch"].as_str().unwrap())
    };
    assert_eq!(parent_of(dependent), Some(first));
    assert_ne!(parent_of(first), Some(sibling));
    assert_ne!(parent_of(sibling), Some(first));
    assert_ne!(parent_of(sibling), Some(dependent));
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
    let stacks = reply["result"]["data"]["stacks"].as_array().unwrap();
    assert_eq!(stacks.len(), 1, "expected exactly 1 stack after create, found {}", stacks.len());
    assert_eq!(stacks[0]["id"], stacked.stack_id);
    assert_eq!(stacks[0]["trunkBranch"], stacked.trunk_branch);
    verify_plan_create_stores_the_stack_and_rejects_duplicate_branches();
    verify_plan_create_rejects_invalid_name_without_persisting();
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
fn stack_update_preserves_a_concurrently_renamed_title_in_cli_views() {
    const DISPLAY_NAME: &str = "Phase 4 delivery";
    const STALE_DISPLAY_NAME: &str = "Stale title";

    let stacked = stacked_fixture();
    let (exit, renamed) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "rename", stacked.stack_id.as_str(), "--name", DISPLAY_NAME],
    );
    assert_eq!(exit, 0, "{renamed}");
    assert_success(&renamed, "stack.rename", "rename");
    let mut payload: Value = serde_json::from_str(&stacked.payload).expect("stack payload");
    payload["displayName"] = Value::String(STALE_DISPLAY_NAME.to_string());
    let payload = serde_json::to_string(&payload).expect("named stack payload");
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "update", stacked.stack_id.as_str(), "--payload", payload.as_str()],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.update", "update");
    assert_eq!(reply["result"]["data"]["displayName"], DISPLAY_NAME);

    let (exit, reply) =
        json_data(stacked.data_dir.path(), &stacked.fixture.path, &["stack", "list"]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.list", "list");
    let rows = reply["result"]["data"]["stacks"].as_array().expect("stack rows");
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["displayName"], DISPLAY_NAME);
    let stack: Stack = serde_json::from_value(rows[0].clone()).expect("named stack decoded");
    assert!(gitvane_cli::views::stack::list(std::slice::from_ref(&stack)).contains(DISPLAY_NAME));
    assert!(gitvane_cli::views::stack::show(&stack).contains(DISPLAY_NAME));
}

#[test]
fn stack_rename_uses_the_title_only_path_and_keeps_cli_view_parity() {
    const DISPLAY_NAME: &str = "Renamed delivery";

    let stacked = stacked_fixture();
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "rename", stacked.stack_id.as_str(), "--name", DISPLAY_NAME],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.rename", "rename");
    assert_eq!(reply["result"]["data"]["displayName"], DISPLAY_NAME);

    let (exit, listed) =
        json_data(stacked.data_dir.path(), &stacked.fixture.path, &["stack", "list"]);
    assert_eq!(exit, 0, "{listed}");
    assert_success(&listed, "stack.list", "list");
    let rows = listed["result"]["data"]["stacks"].as_array().expect("stack rows");
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["displayName"], DISPLAY_NAME);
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
fn show_reports_the_live_tip_of_a_branch_committed_after_the_stack_was_stored() {
    let stacked = stacked_fixture();
    let node_ref = format!("refs/heads/{}", stacked.node_branch);
    let stored_tip = stacked.fixture.repo.refname_to_id(&node_ref).unwrap();
    let new_tip =
        commit_on_branch(&stacked.fixture, &stacked.node_branch, stored_tip, "advance feature");
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.show", "show");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "expected one stack node: {reply}");
    assert_eq!(nodes[0]["tipOid"], new_tip.to_string());
    assert!(reply["result"]["data"].get("staleTips").is_none(), "{reply}");
    let text = human_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", stacked.stack_id.as_str()],
    );
    assert!(text.contains(&stored_tip.to_string()), "{text}");
    assert!(text.contains(&new_tip.to_string()), "{text}");
    assert!(text.contains(&format!("{} (stored {stored_tip})", stacked.node_branch)), "{text}");
    let (_, settled) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "sync", stacked.stack_id.as_str()],
    );
    assert_success(&settled, "stack.sync", "sync");
    let (_, current) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", stacked.stack_id.as_str()],
    );
    let current_text = human_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", stacked.stack_id.as_str()],
    );
    assert!(!current_text.contains("(stored"), "{current_text}");
    assert!(current["result"]["data"].get("staleTips").is_none(), "{current}");
}

#[test]
fn show_keeps_the_stored_tip_and_marks_a_deleted_branch_ref_missing() {
    let stacked = stacked_fixture();
    let node_ref = format!("refs/heads/{}", stacked.node_branch);
    let stored_tip = stacked.fixture.repo.refname_to_id(&node_ref).unwrap();
    stacked.fixture.repo.find_reference(&node_ref).unwrap().delete().unwrap();
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", stacked.stack_id.as_str()],
    );
    assert_eq!(exit, 0, "{reply}");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "expected one stack node: {reply}");
    assert_eq!(nodes[0]["tipOid"], stored_tip.to_string());
    let text = human_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", stacked.stack_id.as_str()],
    );
    assert!(
        text.contains(&format!(
            "live ref is missing: {} (stored {stored_tip})",
            stacked.node_branch
        )),
        "{text}"
    );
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
    let store = Arc::new(reopen_gui_owner(stacked.data_dir.path()));
    let repo_path = stacked.fixture.path.to_str().unwrap().to_owned();
    let canonical = stacked.fixture.path.canonicalize().unwrap();
    let error = tokio::task::spawn_blocking(move || {
        sync_stack_impl(&STACK_SERVICES, store, repo_path, stale, &[], canonical, &NoCancellation)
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
    let text = human_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", stacked.stack_id.as_str()],
    );
    assert!(text.contains(&format!("{} (stored {original_tip})", stacked.node_branch)), "{text}");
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
    assert!(reply["warning"].as_str().unwrap().contains("--adopt-rewritten 'feature'"));
    assert_eq!(stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap(), rewritten_tip);
}

fn two_node_stack(fixture: &common::Fixture, data_dir: &Path) -> (git2::Oid, git2::Oid) {
    let trunk_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let parent_tip = create_branch_commit(fixture, "parent", fixture.head);
    let child_tip = create_branch_commit(fixture, "child", parent_tip);
    let repo_path = fixture.path.to_str().unwrap().to_owned();
    let identity_path = git_engine::repository_identity(&repo_path).unwrap();
    let repository_identity =
        gitvane_core::stack_commands::path_to_utf8_owned(&identity_path).unwrap();
    let payload = serde_json::json!({
        "id": "s2",
        "repositoryIdentity": repository_identity,
        "trunkBranch": trunk_branch,
        "schemaVersion": shared_types::STACK_SCHEMA_VERSION,
        "provenance": serde_json::from_str::<Value>(NATIVE_PROVENANCE).unwrap(),
        "nodes": [
            { "branchName": "parent", "tipOid": parent_tip.to_string(), "providerBinding": Value::Null },
            { "branchName": "child", "tipOid": child_tip.to_string(), "providerBinding": Value::Null },
        ],
        "edges": [
            { "childBranch": "parent", "parentBranch": trunk_branch, "forkOid": fixture.head.to_string(), "primary": true },
            { "childBranch": "child", "parentBranch": "parent", "forkOid": parent_tip.to_string(), "primary": true },
        ],
        "nativeChainOverrides": [],
    })
    .to_string();
    let (exit, reply) =
        json_data(data_dir, &fixture.path, &["stack", "create", "--payload", &payload]);
    assert_eq!(exit, 0, "{reply}");
    (parent_tip, child_tip)
}

#[test]
fn adopting_a_rewritten_parent_and_child_recomputes_forks_so_restack_succeeds() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let trunk_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    two_node_stack(&fixture, data_dir.path());
    let amended_parent = commit_on_branch(&fixture, "parent", fixture.head, "amended parent");
    let rebased_child = commit_on_branch(&fixture, "child", amended_parent, "rebased child");
    let (exit, adopted) = json_data(
        data_dir.path(),
        &fixture.path,
        &["stack", "sync", "s2", "--adopt-rewritten", "parent", "--adopt-rewritten", "child"],
    );
    assert_eq!(exit, 0, "{adopted}");
    let data = &adopted["result"]["data"];
    let child_node = data["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["branchName"] == "child")
        .unwrap();
    let child_edge = data["edges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|edge| edge["childBranch"] == "child")
        .unwrap();
    assert_eq!(child_node["tipOid"], rebased_child.to_string());
    assert_eq!(child_edge["forkOid"], amended_parent.to_string());
    advance_trunk(&fixture, &trunk_branch);
    let (exit, restack) = json_data(data_dir.path(), &fixture.path, &["stack", "restack", "s2"]);
    assert_eq!(exit, 0, "{restack}");
    assert_success(&restack, "stack.restack", "restack");
}

#[test]
fn adopting_an_unknown_branch_is_refused_naming_it() {
    let stacked = stacked_fixture();
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "sync", stacked.stack_id.as_str(), "--adopt-rewritten", "unrelated"],
    );
    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains("unrelated"));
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
    let stacks = list_reply["result"]["data"]["stacks"].as_array().unwrap();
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
    let (restore_preview_exit, restore_preview_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "restore-backup", operation_id],
    );
    assert_eq!(restore_preview_exit, 0, "{restore_preview_reply}");
    let token = restore_preview_reply["result"]["data"]["confirmationToken"].as_str().unwrap();
    let (restore_exit, restore_reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "restore-backup", operation_id, "--confirm", token],
    );
    assert_eq!(restore_exit, 0, "{restore_reply}");
    assert_success(&restore_reply, "stack.restore-backup", "restoreBackup");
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

    let store = reopen_gui_owner(stacked.data_dir.path());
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
    let store = reopen_gui_owner(stacked.data_dir.path());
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
    let store = reopen_gui_owner(stacked.data_dir.path());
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

    let store = reopen_gui_owner(stacked.data_dir.path());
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
    let listed_stacks = list_reply["result"]["data"]["stacks"].as_array().unwrap();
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
    assert_eq!(output.status.code(), Some(4));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "credential_file", "refused");
}

#[test]
fn clap_rejects_missing_and_empty_stack_arguments() {
    const NO_ARGUMENT_COMMANDS: [&str; 7] =
        ["list", "overlaps", "revision", "incomplete", "recoverable", "candidates", "adopt-remote"];
    const SUBCOMMAND_COMMANDS: [&str; 2] = ["plan", "dropped"];
    let command = gitvane_cli::Cli::command();
    let stack = command.find_subcommand(STACK_SUBCOMMAND).unwrap();
    let names: Vec<&str> = stack.get_subcommands().map(|sub| sub.get_name()).collect();
    let bare: Vec<Vec<&str>> = stack
        .get_subcommands()
        .filter(|sub| sub.get_arguments().any(|argument| argument.is_required_set()))
        .map(|sub| vec!["gv", STACK_SUBCOMMAND, sub.get_name()])
        .collect();
    assert_eq!(
        bare.len() + NO_ARGUMENT_COMMANDS.len() + SUBCOMMAND_COMMANDS.len(),
        names.len(),
        "{names:?}"
    );
    for name in NO_ARGUMENT_COMMANDS {
        assert!(names.contains(&name));
        assert!(gitvane_cli::Cli::try_parse_from(["gv", STACK_SUBCOMMAND, name]).is_ok());
    }
    let mut invalid = vec![vec!["gv", STACK_SUBCOMMAND]];
    invalid.extend(bare);
    invalid.extend(SUBCOMMAND_COMMANDS.map(|name| vec!["gv", STACK_SUBCOMMAND, name]));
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

    let cli = gitvane_cli::Cli::try_parse_from([
        "gv",
        "stack",
        "adopt",
        "candidate",
        "--into-stack",
        "saved",
    ])
    .unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::Adopt {
                candidate_id: "candidate".to_owned(),
                into_stack: Some("saved".to_owned()),
                trunk_branch: None,
            }
        }
    );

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

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "plan", "set", "--payload", "{}"])
        .unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::Plan { command: PlanCommand::Set { payload: "{}".to_owned() } }
        }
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

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "restore-backup", "op-1"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::RestoreBackup { operation_id: "op-1".to_owned(), confirm: None }
        }
    );

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "submit-preview", "s1"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::SubmitPreview {
                stack_id: "s1".to_owned(),
                token: Default::default(),
            }
        }
    );
    let cli =
        gitvane_cli::Cli::try_parse_from(["gv", "stack", "submit", "s1", "--confirm", "token"])
            .unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::Submit {
                stack_id: "s1".to_owned(),
                confirm: "token".to_owned(),
                token: Default::default(),
            }
        }
    );
    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "submit-recover", "s1"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::SubmitRecover {
                stack_id: "s1".to_owned(),
                token: Default::default(),
            }
        }
    );
    assert!(gitvane_cli::Cli::try_parse_from(["gv", "stack", "submit", "s1"]).is_err());

    let cli = gitvane_cli::Cli::try_parse_from([
        "gv",
        "stack",
        "bind-provider-preview",
        "s1",
        "--token-env",
        "GV_TOKEN",
    ])
    .unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::BindProviderPreview {
                stack_id: "s1".to_owned(),
                token: gitvane_cli::commands::transport::TokenArgs {
                    token_env: Some("GV_TOKEN".to_owned()),
                    token_file: None,
                },
            }
        }
    );
    let cli = gitvane_cli::Cli::try_parse_from([
        "gv",
        "stack",
        "bind-provider",
        "s1",
        "--confirm",
        "token",
        "--token-file",
        "token.txt",
    ])
    .unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::BindProvider {
                stack_id: "s1".to_owned(),
                confirm: "token".to_owned(),
                token: gitvane_cli::commands::transport::TokenArgs {
                    token_env: None,
                    token_file: Some("token.txt".into()),
                },
            }
        }
    );
    assert!(gitvane_cli::Cli::try_parse_from(["gv", "stack", "bind-provider", "s1"]).is_err());

    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "land-preview", "s1"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::LandPreview {
                stack_id: "s1".to_owned(),
                token: Default::default(),
            }
        }
    );
    let cli = gitvane_cli::Cli::try_parse_from(["gv", "stack", "land", "s1", "--confirm", "token"])
        .unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::Land {
                stack_id: "s1".to_owned(),
                confirm: "token".to_owned(),
                token: Default::default(),
            }
        }
    );
    let cli = gitvane_cli::Cli::try_parse_from([
        "gv",
        "stack",
        "land-recover",
        "s1",
        "--confirm",
        "token",
    ])
    .unwrap();
    assert_eq!(
        cli.command,
        Command::Stack {
            command: StackCommand::LandRecover {
                stack_id: "s1".to_owned(),
                confirm: "token".to_owned(),
                token: Default::default(),
            }
        }
    );
    assert!(gitvane_cli::Cli::try_parse_from(["gv", "stack", "land", "s1"]).is_err());
}

#[test]
fn land_refuses_a_confirmation_token_for_another_stack() {
    let stacked = stacked_fixture();
    let preview = serde_json::json!({
        "stackId": "another-stack",
        "repositoryIdentity": "unused",
        "remoteName": "origin",
        "trunkBranch": "main",
        "trunkTipOid": stacked.fixture.head.to_string(),
        "requestsBottomToTop": [],
    });
    let token = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        serde_json::to_vec(
            &serde_json::json!({"version": CONFIRMATION_VERSION, "preview": preview}),
        )
        .unwrap(),
    );
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "land", stacked.stack_id.as_str(), "--confirm", &token],
    );
    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn land_preview_refuses_an_empty_stack_before_provider_setup() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let identity = git_engine::repository_identity(fixture.path.to_str().unwrap()).unwrap();
    let trunk = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let payload = serde_json::json!({
        "id": "empty-stack",
        "repositoryIdentity": identity.to_str().unwrap(),
        "trunkBranch": trunk,
        "schemaVersion": shared_types::STACK_SCHEMA_VERSION,
        "provenance": serde_json::json!({"kind": "native"}),
        "nodes": [],
        "edges": [],
        "nativeChainOverrides": [],
    })
    .to_string();
    let (created_exit, created) =
        json_data(data_dir.path(), &fixture.path, &["stack", "create", "--payload", &payload]);
    assert_eq!(created_exit, 0, "{created}");
    let (exit, reply) =
        json_data(data_dir.path(), &fixture.path, &["stack", "land-preview", "empty-stack"]);
    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "stack", "refused");
    assert!(reply["message"].as_str().unwrap().contains("no nodes"));
}

fn linked_land_fixture() -> (StackedFixture, std::path::PathBuf) {
    use shared_types::provider::{
        ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
    };

    let stacked = stacked_fixture();
    stacked.fixture.repo.remote("origin", "https://github.com/owner/repo.git").unwrap();
    let tip =
        stacked.fixture.repo.refname_to_id(&format!("refs/heads/{}", stacked.node_branch)).unwrap();
    stacked
        .fixture
        .repo
        .reference(
            &format!("refs/remotes/origin/{}", stacked.trunk_branch),
            tip,
            true,
            "fixture trunk",
        )
        .unwrap();
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: "github|https://api.github.com:443|1".to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "tester".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    let sql = reopen_gui_owner(stacked.data_dir.path());
    store::put_provider_profile(&sql, &profile).unwrap();
    let scope = gitvane_core::provider_commands::profile_scope(&profile).unwrap();
    let reference = providers::contract::credential_owner::CredentialOwner::for_api(&scope)
        .reference()
        .unwrap();
    let registration = store::PullRequestCacheRegistration {
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").unwrap(),
        origin: "https://github.com:443".to_owned(),
        remote_account_id: "1".to_owned(),
        credential_reference: store::CredentialReference::parse(&reference).unwrap(),
        login: Some("tester".to_owned()),
        remote_repository_id: "42".to_owned(),
        display_name: "owner/repo".to_owned(),
        full_path: "owner/repo".to_owned(),
    };
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(sql.register_pull_request_cache(registration))
        .unwrap();
    drop(sql);
    let head = stacked.fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let branch = stacked.fixture.repo.branch(LAND_LINKED_WORKTREE, &head, false).unwrap();
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let linked = stacked.fixture.temp.path().join(LAND_LINKED_WORKTREE);
    stacked.fixture.repo.worktree(LAND_LINKED_WORKTREE, &linked, Some(&options)).unwrap();
    drop(branch);
    drop(head);
    (stacked, linked)
}

fn json_land_data(data_dir: &Path, repository: &Path, arguments: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir)
        .env(LAND_TOKEN_ENV, "fixture-token")
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

#[test]
fn land_commands_use_main_and_linked_working_directories() {
    let (stacked, linked) = linked_land_fixture();
    let identity = git_engine::repository_identity(stacked.fixture.path.to_str().unwrap()).unwrap();
    let tip =
        stacked.fixture.repo.refname_to_id(&format!("refs/heads/{}", stacked.node_branch)).unwrap();
    let preview = serde_json::json!({
        "stackId": stacked.stack_id,
        "repositoryIdentity": identity.to_str().unwrap(),
        "remoteName": "origin",
        "trunkBranch": stacked.trunk_branch,
        "trunkTipOid": tip.to_string(),
        "requestsBottomToTop": [],
    });
    let token = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        serde_json::to_vec(
            &serde_json::json!({"version": CONFIRMATION_VERSION, "preview": preview}),
        )
        .unwrap(),
    );
    for working in [stacked.fixture.path.as_path(), linked.as_path()] {
        let (exit, reply) = json_land_data(
            stacked.data_dir.path(),
            working,
            &["stack", "land-preview", stacked.stack_id.as_str(), "--token-env", LAND_TOKEN_ENV],
        );
        assert_ne!(exit, 0, "{reply}");
        assert_failure(&reply, "stack", "refused");
        assert!(reply["message"].as_str().unwrap().contains("no provider pull request"));
        let (exit, reply) = json_land_data(
            stacked.data_dir.path(),
            working,
            &[
                "stack",
                "land",
                stacked.stack_id.as_str(),
                "--confirm",
                &token,
                "--token-env",
                LAND_TOKEN_ENV,
            ],
        );
        assert_ne!(exit, 0, "{reply}");
        assert_failure(&reply, "stack", "refused");
        assert!(reply["message"].as_str().unwrap().contains("no provider pull request"));
        let (exit, reply) = json_land_data(
            stacked.data_dir.path(),
            working,
            &[
                "stack",
                "land-recover",
                stacked.stack_id.as_str(),
                "--confirm",
                &token,
                "--token-env",
                LAND_TOKEN_ENV,
            ],
        );
        assert_ne!(exit, 0, "{reply}");
        assert_failure(&reply, "stack", "refused");
        assert!(reply["message"].as_str().unwrap().contains("no longer matches"));
    }
}

#[test]
fn human_readable_output_matches_the_table_view() {
    let stacked = stacked_fixture();
    let text = human_data(stacked.data_dir.path(), &stacked.fixture.path, &["stack", "list"]);
    assert!(text.starts_with("Stacks\nNAME"), "{text}");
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
        vec!["plan", "create"],
        vec!["update", stack_id, "--payload", stacked.payload.as_str()],
        vec!["delete", stack_id],
        vec!["adopt", UNKNOWN_OPERATION],
        vec!["rename", stack_id, "--name", "Renamed"],
        vec!["sync", stack_id],
        vec!["restack", stack_id],
        vec!["continue", UNKNOWN_OPERATION, node],
        vec!["skip", UNKNOWN_OPERATION, node],
        vec!["abort", UNKNOWN_OPERATION],
    ];
    let command = gitvane_cli::Cli::command();
    let stack = command.find_subcommand(STACK_SUBCOMMAND).unwrap();
    let mut expected: Vec<&str> = stack
        .get_subcommands()
        .map(|sub| sub.get_name())
        .filter(|name| {
            !STACK_READS.contains(name)
                && !STACK_PROVIDER_MUTATIONS.contains(name)
                && !STACK_RECOVERY_MUTATIONS.contains(name)
        })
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
    assert_eq!(listed["result"]["data"]["stacks"].as_array().unwrap().len(), 1);
    assert_success(&close_and_wait(held), "lease.release", "lease");

    let (exit, deleted) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &[STACK_SUBCOMMAND, "delete", stack_id],
    );
    assert_eq!(exit, 0, "{deleted}");
    assert_success(&deleted, "stack.delete", "delete");
}

#[test]
fn submit_preview_plans_push_and_pull_request_for_each_tree_level() {
    use shared_types::provider::ProviderKind;
    use shared_types::{
        ProviderRepositoryKey, StackEdge, StackNode, StackSubmissionAction,
        StackSubmissionObservedTip, StackSubmissionRemoteTip,
    };

    let stacked = stacked_fixture();
    let mut stack: Stack = serde_json::from_str(&stacked.payload).unwrap();
    let parent_oid = git2::Oid::from_str(&stack.nodes[0].tip_oid).unwrap();
    let parent = stacked.fixture.repo.find_commit(parent_oid).unwrap();
    let child_branch = "feature-child";
    stacked.fixture.repo.branch(child_branch, &parent, false).unwrap();
    let child_oid = commit_on_branch(&stacked.fixture, child_branch, parent_oid, "child work");
    stack.nodes.push(StackNode {
        branch_name: child_branch.to_owned(),
        tip_oid: child_oid.to_string(),
        provider_binding: None,
    });
    stack.edges.push(StackEdge {
        child_branch: child_branch.to_owned(),
        parent_branch: stacked.node_branch.clone(),
        fork_oid: parent_oid.to_string(),
        primary: true,
    });
    assert_eq!(stack.nodes.len(), 2);
    let repository = git_engine::StackRepository::open(
        stacked.fixture.path.to_str().unwrap(),
        git_engine::STACK_ANCESTRY_MAX_COMMITS,
    )
    .unwrap();
    let validated = git_engine::validate_stack(&stack, &repository).unwrap();
    let projection = git_engine::project_for_providers(&validated);
    let sync = git_engine::diff_against_observed(
        &validated,
        &projection,
        &git_engine::ObservedProviderState {
            change_requests: Vec::new(),
            native_stack_repositories: Vec::new(),
        },
    )
    .unwrap();
    let tips = stack
        .nodes
        .iter()
        .map(|node| StackSubmissionObservedTip {
            branch_name: node.branch_name.clone(),
            tip: StackSubmissionRemoteTip::Absent,
        })
        .collect::<Vec<_>>();
    assert_eq!(tips.len(), stack.nodes.len());
    let creation = git_engine::SubmissionCreateTarget {
        account_id: "account-1".to_owned(),
        repository: ProviderRepositoryKey {
            provider: ProviderKind::GitHub,
            remote_repository_id: "42".to_owned(),
        },
    };
    let preview = git_engine::plan_stack_subtree_submission_for_creation(
        &validated,
        &projection,
        &sync,
        "origin",
        &tips,
        None,
        Some(&creation),
    )
    .unwrap();
    assert_eq!(preview.planned_actions.len(), stack.nodes.len() * 2);
    assert!(
        matches!(&preview.planned_actions[0], StackSubmissionAction::LeasePush { layer, .. } if layer.branch_name == stacked.node_branch)
    );
    assert!(
        matches!(&preview.planned_actions[1], StackSubmissionAction::CreateChangeRequest { branch_name, target_branch, .. } if branch_name == &stacked.node_branch && target_branch == &stacked.trunk_branch)
    );
    assert!(
        matches!(&preview.planned_actions[2], StackSubmissionAction::LeasePush { layer, .. } if layer.branch_name == child_branch)
    );
    assert!(
        matches!(&preview.planned_actions[3], StackSubmissionAction::CreateChangeRequest { branch_name, target_branch, .. } if branch_name == child_branch && target_branch == &stacked.node_branch)
    );
    let text = gitvane_cli::views::stack::submission_preview(&preview, "confirmation");
    assert!(text.contains(child_branch));
    assert!(text.contains("Confirmation token: confirmation"));
    stacked.fixture.repo.remote("origin", stacked.fixture.path.to_str().unwrap()).unwrap();
    git_engine::verify_submission_preview_is_current_for_creation(
        stacked.fixture.path.to_str().unwrap(),
        &validated,
        &projection,
        &sync,
        &preview,
        "origin",
        Some(&creation),
    )
    .unwrap();
    let mut stale = preview.clone();
    stale.layers_bottom_to_top[0].tip_oid = "c".repeat(40);
    assert!(matches!(
        git_engine::verify_submission_preview_is_current_for_creation(
            stacked.fixture.path.to_str().unwrap(),
            &validated,
            &projection,
            &sync,
            &stale,
            "origin",
            Some(&creation),
        ),
        Err(Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } })
    ));
}

#[test]
fn submit_refuses_invalid_confirmation_token_before_provider_access() {
    let stacked = stacked_fixture();
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "submit", &stacked.stack_id, "--confirm", "invalid-token"],
    );
    assert_eq!(exit, 2, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn submit_recover_refuses_when_no_uncertain_operation_exists() {
    let stacked = stacked_fixture();
    let (exit, reply) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "submit-recover", &stacked.stack_id],
    );
    assert_eq!(exit, 2, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn submission_recovery_renders_each_outcome_accurately() {
    let preview = create_preview(vec![create_action("feature", "main")]);
    let mut operation = gitvane_core::stack_submission::operation_for(
        &preview,
        shared_types::StackOperationId::new("recovered-creation".to_owned()),
    )
    .unwrap();
    operation.state = shared_types::StackOperationState::Failed {
        detail: "stack submission recovery observed applied".to_owned(),
    };
    let mut checked = 0;
    for (outcome, label) in [
        (shared_types::StackStepState::Applied, "recovered: applied"),
        (shared_types::StackStepState::NotApplied, "not applied"),
        (shared_types::StackStepState::Diverged, "diverged"),
        (shared_types::StackStepState::Failed, "failed"),
    ] {
        operation.steps[0].state = outcome;
        let text = gitvane_cli::views::stack::submission_recovery(&operation, outcome);
        assert!(text.ends_with(&format!(": {label}\n")), "{text}");
        assert_eq!(text.contains("recovered:"), outcome == shared_types::StackStepState::Applied);
        checked += 1;
    }
    assert_eq!(checked, 4);
}

struct SubmissionTransport {
    replies: std::sync::Mutex<std::collections::VecDeque<providers::transport::TransportResult>>,
    requests: std::sync::Mutex<Vec<reqwest::Request>>,
}

impl SubmissionTransport {
    fn new(replies: Vec<providers::transport::TransportResult>) -> Arc<Self> {
        Arc::new(Self {
            replies: std::sync::Mutex::new(replies.into()),
            requests: std::sync::Mutex::new(Vec::new()),
        })
    }
}

impl providers::transport::HttpTransport for SubmissionTransport {
    fn send(&self, request: reqwest::Request) -> providers::transport::ResponseFuture<'_> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            self.replies.lock().unwrap().pop_front().expect("scripted reply")
        })
    }
}

struct SubmissionConnection(gitvane_core::provider_adapter::Adapter);

struct RecoverySubmissionProvider {
    account: shared_types::provider::ProviderAccountView,
    connection: Arc<SubmissionConnection>,
    repository: shared_types::ProviderRepositoryKey,
}

impl gitvane_core::stack_submission::SubmissionProvider for RecoverySubmissionProvider {
    fn accounts(
        &self,
    ) -> gitvane_core::provider_commands::ProviderFuture<
        '_,
        shared_types::provider::ProviderAccountListing,
    > {
        Box::pin(async {
            Ok(shared_types::provider::ProviderAccountListing {
                accounts: vec![self.account.clone()],
                unavailable: Vec::new(),
            })
        })
    }

    fn connection<'a>(
        &'a self,
        id: &'a str,
    ) -> gitvane_core::provider_commands::ProviderFuture<
        'a,
        Arc<dyn gitvane_core::stack_submission::SubmissionConnection>,
    > {
        Box::pin(async move {
            if id != self.account.connection_id {
                return Err(Error::Validation { reason: "unexpected connection".to_owned() });
            }
            let connection: Arc<dyn gitvane_core::stack_submission::SubmissionConnection> =
                self.connection.clone();
            Ok(connection)
        })
    }

    fn report_credential_warning(&self, warning: String) {
        panic!("unexpected warning: {warning}");
    }

    fn creation_target(&self) -> Option<(String, shared_types::ProviderRepositoryKey)> {
        Some((self.account.provider_account_id.clone(), self.repository.clone()))
    }
}

struct NoSubmissionCredentials;

impl git_engine::CredentialSource for NoSubmissionCredentials {
    fn credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> shared_errors::Result<git_engine::GitCredential> {
        Err(Error::MissingCredential { host: request.remote().host().to_owned(), username: None })
    }
}

impl gitvane_core::stack_submission::SubmissionConnection for SubmissionConnection {
    fn adapter(&self) -> &gitvane_core::provider_adapter::Adapter {
        &self.0
    }
}

fn submission_response(
    branch: &str,
    base: &str,
    head: &str,
    number: u64,
) -> providers::transport::TransportResult {
    let body = serde_json::json!({
        "id": number,
        "number": number,
        "title": branch,
        "body": "",
        "state": "open",
        "draft": false,
        "user": {"login": "tester"},
        "head": {"repo": {"id": 42, "full_name": "group/project"}, "ref": branch, "sha": head},
        "base": {"repo": {"id": 42, "full_name": "group/project"}, "ref": base, "sha": head},
        "html_url": format!("https://github.com/group/project/pull/{number}"),
        "created_at": "2026-10-03T12:00:00Z",
        "updated_at": "2026-10-03T12:00:00Z"
    });
    Ok(providers::transport::HttpResponse {
        status: reqwest::StatusCode::CREATED,
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&body).unwrap(),
    })
}

fn submission_repository_response() -> providers::transport::TransportResult {
    let body = serde_json::json!({
        "id": 42,
        "full_name": "group/project",
        "fork": false,
        "default_branch": "main",
        "permissions": {"pull": true, "push": true, "admin": false},
        "html_url": "https://github.com/group/project",
    });
    Ok(providers::transport::HttpResponse {
        status: reqwest::StatusCode::OK,
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&body).unwrap(),
    })
}

fn submission_list_response(
    branch: &str,
    base: &str,
    head: &str,
    number: u64,
) -> providers::transport::TransportResult {
    let single = submission_response(branch, base, head, number).unwrap();
    let value: Value = serde_json::from_slice(&single.body).unwrap();
    Ok(providers::transport::HttpResponse {
        status: reqwest::StatusCode::OK,
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&vec![value]).unwrap(),
    })
}

fn submission_stack_list_response(
    entries: &[(&str, &str, &str, u64)],
) -> providers::transport::TransportResult {
    let values: Vec<Value> = entries
        .iter()
        .map(|(branch, base, head, number)| {
            let single = submission_response(branch, base, head, *number).unwrap();
            serde_json::from_slice(&single.body).unwrap()
        })
        .collect();
    Ok(providers::transport::HttpResponse {
        status: reqwest::StatusCode::OK,
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&values).unwrap(),
    })
}

fn adoption_tips(stacked: &StackedFixture) -> (String, String) {
    let head: Value = serde_json::from_str(&stacked.payload).unwrap();
    (
        head["nodes"][0]["tipOid"].as_str().unwrap().to_owned(),
        head["nodes"][1]["tipOid"].as_str().unwrap().to_owned(),
    )
}

fn adoption_stack_replies(stacked: &StackedFixture) -> Vec<providers::transport::TransportResult> {
    let (lower_tip, upper_tip) = adoption_tips(stacked);
    let stack_list = || {
        submission_stack_list_response(&[
            (&stacked.node_branch, &stacked.trunk_branch, &lower_tip, BIND_OPEN_PR_NUMBER),
            (ADOPTION_UPPER_BRANCH, &stacked.node_branch, &upper_tip, BIND_SECOND_PR_NUMBER),
        ])
    };
    vec![submission_repository_response(), stack_list(), stack_list()]
}

fn adopted_node<'a>(stack: &'a shared_types::Stack, branch: &str) -> &'a shared_types::StackNode {
    stack.nodes.iter().find(|node| node.branch_name == branch).unwrap()
}

fn assert_nodes_bound_to_their_pull_requests(
    stack: &shared_types::Stack,
    stacked: &StackedFixture,
) {
    assert_eq!(stack.nodes.len(), 2);
    assert_eq!(
        adopted_node(stack, &stacked.node_branch)
            .provider_binding
            .as_ref()
            .unwrap()
            .change_request_number,
        BIND_OPEN_PR_NUMBER
    );
    assert_eq!(
        adopted_node(stack, ADOPTION_UPPER_BRANCH)
            .provider_binding
            .as_ref()
            .unwrap()
            .change_request_number,
        BIND_SECOND_PR_NUMBER
    );
}

fn submission_adapter(
    transport: Arc<SubmissionTransport>,
) -> (gitvane_core::provider_adapter::Adapter, providers::contract::identity::RepositoryIdentity) {
    use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
    use providers::contract::identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
        RepositoryIdentity, RepositoryLocator,
    };
    use providers::transport::origin::InstanceOrigin;

    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").unwrap(),
        InstanceOrigin::parse("https://github.com").unwrap(),
    );
    let scope = AccountScope::new(instance, AccountId::new("1").unwrap());
    let identity = RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    );
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitHub),
        ApiToken::new("fixture-token").unwrap(),
    )
    .unwrap();
    let client =
        providers::transport::ApiClient::new(credential, transport, SpendCaller::Cli).unwrap();
    (
        gitvane_core::provider_adapter::Adapter::for_kind(ProviderKind::GitHub, client).unwrap(),
        identity,
    )
}

fn bind_provider_fixture(
    stacked: &StackedFixture,
    transport: Arc<SubmissionTransport>,
) -> (Arc<store::SqlStore>, RecoverySubmissionProvider, std::path::PathBuf, tokio::runtime::Runtime)
{
    use providers::contract::identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
    };
    use providers::transport::origin::InstanceOrigin;
    use shared_types::provider::{
        ProviderAccount, ProviderDeployment, ProviderKind as DtoProviderKind,
    };

    let store = Arc::new(store::open_peer_sql_store(stacked.data_dir.path()).unwrap());
    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").unwrap(),
        InstanceOrigin::parse("https://github.com").unwrap(),
    );
    let scope = AccountScope::new(instance, AccountId::new("1").unwrap());
    let reference = providers::contract::credential_owner::CredentialOwner::for_api(&scope)
        .reference()
        .unwrap();
    let registration = store::PullRequestCacheRegistration {
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").unwrap(),
        origin: "https://github.com:443".to_owned(),
        remote_account_id: "1".to_owned(),
        credential_reference: store::CredentialReference::parse(&reference).unwrap(),
        login: Some("fixture".to_owned()),
        remote_repository_id: "42".to_owned(),
        display_name: "group/project".to_owned(),
        full_path: "group/project".to_owned(),
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let registered = runtime.block_on(store.register_pull_request_cache(registration)).unwrap();
    let (adapter, _) = submission_adapter(transport);
    let account = shared_types::provider::ProviderAccountView::new(
        ProviderAccount {
            connection_id: "fixture-connection".to_owned(),
            kind: DtoProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "fixture".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        registered.account.id.as_str().to_owned(),
    );
    let provider = RecoverySubmissionProvider {
        account,
        connection: Arc::new(SubmissionConnection(adapter)),
        repository: shared_types::ProviderRepositoryKey {
            provider: DtoProviderKind::GitHub,
            remote_repository_id: "42".to_owned(),
        },
    };
    let canonical =
        git_engine::repository_identity(stacked.fixture.path.to_str().unwrap()).unwrap();
    (store, provider, canonical, runtime)
}

struct BoundLandPreviewProvider(providers::contract::dto::ChangeRequest);

impl gitvane_core::stack_land::StackLandProvider for BoundLandPreviewProvider {
    fn request(
        &self,
        _binding: &shared_types::StackProviderBinding,
    ) -> shared_errors::Result<providers::contract::dto::ChangeRequest> {
        Ok(self.0.clone())
    }

    fn trunk_tip(
        &self,
        _binding: &shared_types::StackProviderBinding,
        _branch: &str,
    ) -> shared_errors::Result<String> {
        Err(Error::Validation { reason: BIND_UNEXPECTED_LAND_WRITE.to_owned() })
    }

    fn unstack(
        &self,
        _binding: &shared_types::StackProviderBinding,
        _stack_number: u64,
    ) -> shared_errors::Result<
        providers::contract::dto::WriteOutcome<providers::contract::dto::ProviderStack>,
    > {
        Err(Error::Validation { reason: BIND_UNEXPECTED_LAND_WRITE.to_owned() })
    }

    fn close(
        &self,
        _binding: &shared_types::StackProviderBinding,
        _head_oid: &str,
        _trunk_branch: &str,
    ) -> shared_errors::Result<
        providers::contract::dto::WriteOutcome<providers::contract::dto::ChangeRequest>,
    > {
        Err(Error::Validation { reason: BIND_UNEXPECTED_LAND_WRITE.to_owned() })
    }
}

#[test]
fn bind_provider_preview_and_confirmation_persist_an_existing_pull_request() {
    use gitvane_core::stack_provider_binding::{
        confirm_stack_provider_binding_impl, preview_stack_provider_binding_impl,
    };

    let stacked = stacked_fixture();
    let head: Value = serde_json::from_str(&stacked.payload).unwrap();
    let tip = head["nodes"][0]["tipOid"].as_str().unwrap();
    let replies = vec![
        submission_repository_response(),
        submission_list_response(
            &stacked.node_branch,
            &stacked.trunk_branch,
            tip,
            BIND_OPEN_PR_NUMBER,
        ),
        submission_list_response(
            &stacked.node_branch,
            &stacked.trunk_branch,
            tip,
            BIND_OPEN_PR_NUMBER,
        ),
    ];
    let transport = SubmissionTransport::new(replies);
    let (store, provider, canonical, runtime) =
        bind_provider_fixture(&stacked, Arc::clone(&transport));
    let _runtime_guard = runtime.enter();
    let preview = preview_stack_provider_binding_impl(
        &store,
        &provider,
        stacked.fixture.path.to_str().unwrap(),
        &canonical,
        &stacked.stack_id,
    )
    .unwrap();
    assert_eq!(preview.bound.nodes.len(), 1);
    assert_eq!(
        preview.bound.nodes[0].provider_binding.as_ref().unwrap().change_request_number,
        BIND_OPEN_PR_NUMBER
    );
    let saved = confirm_stack_provider_binding_impl(
        &store,
        &provider,
        stacked.fixture.path.to_str().unwrap(),
        &canonical,
        preview,
    )
    .unwrap();
    assert_eq!(saved.nodes.len(), 1);
    stacked.fixture.repo.remote(BIND_LAND_REMOTE, "https://github.com/group/project.git").unwrap();
    let remote_trunk = format!("refs/remotes/{BIND_LAND_REMOTE}/{}", stacked.trunk_branch);
    stacked
        .fixture
        .repo
        .reference(&remote_trunk, git2::Oid::from_str(tip).unwrap(), true, "land preview fixture")
        .unwrap();
    let land_request = observed_submission_request(
        &stacked.node_branch,
        &stacked.trunk_branch,
        tip,
        BIND_OPEN_PR_NUMBER,
    );
    let land = gitvane_core::stack_land::preview_with_provider(
        stacked.fixture.path.to_str().unwrap(),
        &saved,
        BIND_LAND_REMOTE,
        &BoundLandPreviewProvider(land_request),
    )
    .unwrap();
    assert_eq!(land.requests_bottom_to_top.len(), saved.nodes.len());
    let (exit, shown) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "show", &stacked.stack_id],
    );
    assert_eq!(exit, 0, "{shown}");
    assert_eq!(
        shown["result"]["data"]["nodes"][0]["providerBinding"]["changeRequestNumber"],
        BIND_OPEN_PR_NUMBER
    );
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert!(requests.iter().all(|request| request.method() == reqwest::Method::GET));
    assert!(
        requests
            .iter()
            .filter(|request| request
                .url()
                .query()
                .is_some_and(|query| query.contains("state=all")))
            .count()
            == 2
    );
}

fn unbound_adoption_fixture() -> (StackedFixture, String) {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let trunk_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let node_branch = "feature".to_owned();
    let lower_tip = create_branch_commit(&fixture, &node_branch, fixture.head);
    let upper_tip = create_branch_commit(&fixture, ADOPTION_UPPER_BRANCH, lower_tip);
    let identity = git_engine::repository_identity(fixture.path.to_str().unwrap()).unwrap();
    let identity_text = gitvane_core::stack_commands::path_to_utf8_owned(&identity).unwrap();
    let repository = git_engine::StackRepository::open(
        fixture.path.to_str().unwrap(),
        git_engine::STACK_ANCESTRY_MAX_COMMITS,
    )
    .unwrap();
    let discovery = repository.discover_local_stacks_auto(&identity_text).unwrap();
    assert_eq!(discovery.stacks.len(), 1);
    assert_eq!(discovery.stacks[0].stack().nodes.len(), 2);
    let candidate_id = discovery.stacks[0].stack().id.as_str().to_owned();
    let stacked = StackedFixture {
        fixture,
        data_dir,
        stack_id: String::new(),
        trunk_branch,
        node_branch,
        payload: serde_json::json!({
            "nodes": [{ "tipOid": lower_tip.to_string() }, { "tipOid": upper_tip.to_string() }]
        })
        .to_string(),
    };
    (stacked, candidate_id)
}

fn adopt_with_provider(
    stacked: &StackedFixture,
    candidate_id: String,
    store: &Arc<store::SqlStore>,
    provider: &RecoverySubmissionProvider,
) -> (shared_types::Stack, Vec<String>) {
    let canonical = stacked.fixture.path.canonicalize().unwrap();
    let warnings = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&warnings);
    let sink: gitvane_core::stack_submission_session::CredentialWarningSink =
        Arc::new(move |warning| sink.lock().unwrap().push(warning));
    let adopted = gitvane_core::remote_stacks::adopt_and_bind_impl(
        store,
        provider,
        stacked.fixture.path.to_str().unwrap(),
        &canonical,
        candidate_id,
        &NoCancellation,
        &sink,
    )
    .unwrap();
    let collected = warnings.lock().unwrap().clone();
    (adopted, collected)
}

#[test]
fn adopted_remote_stack_branches_link_to_their_pull_requests() {
    let (stacked, candidate_id) = unbound_adoption_fixture();
    let replies = adoption_stack_replies(&stacked);
    let (store, provider, _, runtime) =
        bind_provider_fixture(&stacked, SubmissionTransport::new(replies));
    let _runtime_guard = runtime.enter();
    let (adopted, warnings) = adopt_with_provider(&stacked, candidate_id, &store, &provider);
    assert_nodes_bound_to_their_pull_requests(&adopted, &stacked);
    assert!(warnings.is_empty());
}

#[test]
fn imported_stack_nodes_bind_to_their_pull_requests() {
    let (stacked, _) = unbound_adoption_fixture();
    let (lower_tip, upper_tip) = adoption_tips(&stacked);
    let metadata = serde_json::json!({
        "schemaVersion": 1,
        "repository": "group/project",
        "stacks": [{
            "id": "stack-1",
            "trunk": { "branch": stacked.trunk_branch },
            "branches": [
                { "branch": stacked.node_branch, "head": lower_tip },
                { "branch": ADOPTION_UPPER_BRANCH, "head": upper_tip }
            ]
        }]
    });
    std::fs::write(stacked.fixture.path.join(".git").join("gh-stack"), metadata.to_string())
        .unwrap();
    let replies = adoption_stack_replies(&stacked);
    let (store, provider, _, runtime) =
        bind_provider_fixture(&stacked, SubmissionTransport::new(replies));
    let _runtime_guard = runtime.enter();
    let canonical = stacked.fixture.path.canonicalize().unwrap();
    let repo_path = stacked.fixture.path.to_str().unwrap();
    let identity_path = git_engine::repository_identity(repo_path).unwrap();
    let preview = gitvane_core::stack_commands::preview_stack_import_impl(
        &STACK_SERVICES,
        Arc::clone(&store),
        repo_path.to_owned(),
        shared_types::ForeignStackTool::GhStack,
        identity_path,
    )
    .unwrap()
    .unwrap();
    let sink: gitvane_core::stack_submission_session::CredentialWarningSink =
        Arc::new(|warning| panic!("{warning}"));
    let outcome = gitvane_core::stack_provider_binding::confirm_import_and_bind_impl(
        gitvane_core::stack_commands::StackExecutionScope {
            services: &STACK_SERVICES,
            store: Arc::clone(&store),
            canonical,
        },
        shared_types::ForeignStackTool::GhStack,
        preview,
        Some(&provider),
        repo_path,
        &sink,
    )
    .unwrap();
    assert_eq!(outcome.imported_stacks.len(), 1);
    assert_nodes_bound_to_their_pull_requests(&outcome.imported_stacks[0], &stacked);
}

#[test]
fn adopted_remote_stack_on_an_unsupported_provider_stays_adopted_without_error() {
    let (stacked, candidate_id) = unbound_adoption_fixture();
    let (store, mut provider, _, runtime) =
        bind_provider_fixture(&stacked, SubmissionTransport::new(Vec::new()));
    provider.account.kind = shared_types::provider::ProviderKind::GitLab;
    provider.repository.provider = shared_types::provider::ProviderKind::GitLab;
    let _runtime_guard = runtime.enter();
    let (adopted, warnings) = adopt_with_provider(&stacked, candidate_id, &store, &provider);
    assert_eq!(adopted.nodes.len(), 2);
    assert!(adopted.nodes.iter().all(|node| node.provider_binding.is_none()));
    assert!(warnings.is_empty());
}

fn linked_provider_warnings(
    data_dir: &Path,
    repo_path: &Path,
    runtime: &tokio::runtime::Runtime,
) -> (bool, Vec<String>) {
    let _runtime_guard = runtime.enter();
    let store = Arc::new(store::open_app_sql_store(data_dir).unwrap());
    let session = workspace_runtime::dashboard_session::DashboardSession::open(
        store,
        shared_types::recent_repositories::RecentRepositoryProfile::Development,
        Arc::new(workspace_runtime::dashboard_session::UnsupportedRemoteReopener),
    )
    .unwrap();
    runtime.block_on(session.open_repository(repo_path.to_path_buf())).unwrap();
    let warnings = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&warnings);
    let sink: gitvane_core::stack_submission_session::CredentialWarningSink =
        Arc::new(move |warning| sink.lock().unwrap().push(warning));
    let provider = runtime.block_on(gitvane_core::remote_stacks::linked_provider(
        &session,
        repo_path.to_path_buf(),
        sink,
    ));
    let collected = warnings.lock().unwrap().clone();
    (provider.is_some(), collected)
}

#[test]
fn linked_provider_is_silent_when_unlinked_and_warns_when_the_linked_account_is_disconnected() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let unlinked = common::repository();
    let unlinked_data = tempfile::tempdir().unwrap();
    let (provider_found, warnings) =
        linked_provider_warnings(unlinked_data.path(), &unlinked.path, &runtime);
    assert!(!provider_found);
    assert!(warnings.is_empty());

    let linked = common::repository();
    linked.repo.remote(BIND_LAND_REMOTE, "https://github.com/group/project.git").unwrap();
    let linked_data = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(linked_data.path()).unwrap();
    let registered = runtime
        .block_on(sql.register_pull_request_cache(store::PullRequestCacheRegistration {
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").unwrap(),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "1".to_owned(),
            credential_reference:
                store::CredentialReference::parse("keychain:github.com/one").unwrap(),
            login: Some("fixture".to_owned()),
            remote_repository_id: "42".to_owned(),
            display_name: "group/project".to_owned(),
            full_path: "group/project".to_owned(),
        }))
        .unwrap();
    runtime
        .block_on(gitvane_core::repository_provider_links::persist_forward_link(
            &sql,
            linked.path.to_str().unwrap().to_owned(),
            registered.repository,
            shared_types::LinkedProviderRepository {
                provider_account_id: registered.account.id.as_str().to_owned(),
                host: "github.com".to_owned(),
                full_path: "group/project".to_owned(),
            },
        ))
        .unwrap();
    drop(sql);
    let (provider_found, warnings) =
        linked_provider_warnings(linked_data.path(), &linked.path, &runtime);
    assert!(!provider_found);
    assert_eq!(warnings.len(), 1);
}

#[test]
fn bind_provider_confirmation_uses_repository_identity_for_a_non_bare_checkout() {
    use gitvane_core::stack_provider_binding::preview_stack_provider_binding_impl;
    use shared_types::provider::{
        ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
    };

    let stacked = stacked_fixture();
    stacked.fixture.repo.remote(BIND_LAND_REMOTE, "https://github.com/group/project.git").unwrap();
    let head: Value = serde_json::from_str(&stacked.payload).unwrap();
    let tip = head["nodes"][0]["tipOid"].as_str().unwrap();
    let transport = SubmissionTransport::new(vec![
        submission_repository_response(),
        submission_list_response(
            &stacked.node_branch,
            &stacked.trunk_branch,
            tip,
            BIND_OPEN_PR_NUMBER,
        ),
    ]);
    let (store, provider, identity, runtime) = bind_provider_fixture(&stacked, transport);
    let _runtime_guard = runtime.enter();
    assert_ne!(stacked.fixture.path.canonicalize().unwrap(), identity);
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: "github|https://api.github.com:443|1".to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "fixture".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    store::put_provider_profile(&store, &profile).unwrap();
    let preview = preview_stack_provider_binding_impl(
        &store,
        &provider,
        stacked.fixture.path.to_str().unwrap(),
        &identity,
        &stacked.stack_id,
    )
    .unwrap();
    assert!(!preview.bound.nodes.is_empty());
    let token = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        serde_json::to_vec(
            &serde_json::json!({"version": CONFIRMATION_VERSION, "preview": preview}),
        )
        .unwrap(),
    );
    let mut empty: Value = serde_json::from_str(&stacked.payload).unwrap();
    empty["nodes"] = serde_json::json!([]);
    empty["edges"] = serde_json::json!([]);
    let (exit, updated) = json_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &["stack", "update", &stacked.stack_id, "--payload", &empty.to_string()],
    );
    assert_eq!(exit, 0, "{updated}");
    assert_success(&updated, "stack.update", "update");
    let (exit, reply) = json_land_data(
        stacked.data_dir.path(),
        &stacked.fixture.path,
        &[
            "stack",
            "bind-provider",
            &stacked.stack_id,
            "--confirm",
            &token,
            "--token-env",
            LAND_TOKEN_ENV,
        ],
    );
    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "stack", "refused");
    assert!(reply["message"].as_str().unwrap().contains("no nodes"), "{reply}");
}

#[tokio::test]
async fn removed_linked_worktree_reports_typed_unavailable_for_stack_binding_and_list() {
    use gitvane_core::stack_provider_binding::StackProviderBindPreview;

    let stacked = stacked_fixture();
    let head = stacked.fixture.repo.find_commit(stacked.fixture.head).unwrap();
    let branch = stacked.fixture.repo.branch(UNAVAILABLE_LINKED_WORKTREE, &head, false).unwrap();
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let linked =
        stacked.fixture.temp.path().canonicalize().unwrap().join(UNAVAILABLE_LINKED_WORKTREE);
    stacked.fixture.repo.worktree(UNAVAILABLE_LINKED_WORKTREE, &linked, Some(&options)).unwrap();
    drop(branch);
    drop(head);

    let main = Target::open(&GlobalArgs {
        repo: Some(stacked.fixture.path.clone()),
        ..GlobalArgs::default()
    })
    .await
    .unwrap();
    let linked_target =
        Target::open(&GlobalArgs { repo: Some(linked.clone()), ..GlobalArgs::default() })
            .await
            .unwrap();
    let main_identity =
        git_engine::repository_identity(stacked.fixture.path.to_str().unwrap()).unwrap();
    let linked_identity = git_engine::repository_identity(linked.to_str().unwrap()).unwrap();
    assert_eq!(main_identity, linked_identity);
    assert_eq!(main.local().unwrap().admission().unwrap().common(), main_identity.as_path());
    assert_eq!(
        linked_target.local().unwrap().admission().unwrap().common(),
        linked_identity.as_path()
    );

    let stack: Stack = serde_json::from_str(&stacked.payload).unwrap();
    let preview = StackProviderBindPreview {
        original: stack.clone(),
        bound: stack,
        store_revision: BIND_TEST_STORE_REVISION,
    };
    let confirm = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        serde_json::to_vec(&serde_json::json!({
            "version": CONFIRMATION_VERSION,
            "preview": preview,
        }))
        .unwrap(),
    );
    std::fs::remove_dir_all(&linked).unwrap();

    let binding = stack::run(
        StackCommand::BindProvider {
            stack_id: stacked.stack_id.clone(),
            confirm,
            token: TokenArgs::default(),
        },
        &linked_target,
    )
    .await
    .unwrap_err();
    assert!(matches!(
        binding,
        Failure::Local(Error::RepositoryPathUnavailable { path }) if path == linked
    ));

    let saved = reopen_gui_owner(stacked.data_dir.path());
    let listing = stack::list_with_store(linked_target.local().unwrap(), &saved).await.unwrap();
    let stacks = listing.result["data"]["stacks"].as_array().unwrap();
    assert!(!stacks.is_empty());
    assert_eq!(stacks.len(), 1);
    assert_eq!(stacks[0]["id"], stacked.stack_id);
    assert_eq!(listing.result["data"]["discoveryState"], "repositoryUnavailable");
    assert!(listing.text.contains("Repository unavailable"));
}

#[test]
fn bind_provider_preview_reports_the_node_and_mismatched_base() {
    use gitvane_core::stack_provider_binding::preview_stack_provider_binding_impl;

    let stacked = stacked_fixture();
    let head: Value = serde_json::from_str(&stacked.payload).unwrap();
    let tip = head["nodes"][0]["tipOid"].as_str().unwrap();
    let observed_base = "release";
    let transport = SubmissionTransport::new(vec![
        submission_repository_response(),
        submission_list_response(&stacked.node_branch, observed_base, tip, BIND_OPEN_PR_NUMBER),
    ]);
    let (store, provider, canonical, runtime) = bind_provider_fixture(&stacked, transport);
    let _runtime_guard = runtime.enter();
    let result = preview_stack_provider_binding_impl(
        &store,
        &provider,
        stacked.fixture.path.to_str().unwrap(),
        &canonical,
        &stacked.stack_id,
    );
    assert!(matches!(
        result,
        Err(shared_errors::Error::Stack {
            reason: shared_errors::StackRejection::ProviderBindingBaseMismatch {
                branch_name,
                expected_base,
                observed_base: actual_base,
            },
        }) if branch_name == stacked.node_branch
            && expected_base == stacked.trunk_branch
            && actual_base == observed_base
    ));
}

#[test]
fn bind_provider_preview_refuses_a_fork_head() {
    use gitvane_core::stack_provider_binding::preview_stack_provider_binding_impl;

    let stacked = stacked_fixture();
    let head: Value = serde_json::from_str(&stacked.payload).unwrap();
    let tip = head["nodes"][0]["tipOid"].as_str().unwrap();
    let response =
        submission_response(&stacked.node_branch, &stacked.trunk_branch, tip, BIND_OPEN_PR_NUMBER)
            .unwrap();
    let mut request: Value = serde_json::from_slice(&response.body).unwrap();
    request["head"]["repo"]["id"] = Value::from(BIND_FORK_REPOSITORY_ID);
    let listing = Ok(providers::transport::HttpResponse {
        status: reqwest::StatusCode::OK,
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&vec![request]).unwrap(),
    });
    let transport = SubmissionTransport::new(vec![submission_repository_response(), listing]);
    let (store, provider, canonical, runtime) = bind_provider_fixture(&stacked, transport);
    let _runtime_guard = runtime.enter();
    let result = preview_stack_provider_binding_impl(
        &store,
        &provider,
        stacked.fixture.path.to_str().unwrap(),
        &canonical,
        &stacked.stack_id,
    );
    assert!(matches!(
        result,
        Err(Error::Stack {
            reason: StackRejection::LandSourceRepositoryMismatch { branch_name, number }
        }) if branch_name == stacked.node_branch && number == BIND_OPEN_PR_NUMBER
    ));
}

#[test]
fn bind_provider_preview_refuses_gitlab() {
    use gitvane_core::stack_provider_binding::preview_stack_provider_binding_impl;

    let stacked = stacked_fixture();
    let transport = SubmissionTransport::new(Vec::new());
    let (store, mut provider, canonical, runtime) = bind_provider_fixture(&stacked, transport);
    let _runtime_guard = runtime.enter();
    provider.account.kind = shared_types::provider::ProviderKind::GitLab;
    provider.repository.provider = shared_types::provider::ProviderKind::GitLab;
    let result = preview_stack_provider_binding_impl(
        &store,
        &provider,
        stacked.fixture.path.to_str().unwrap(),
        &canonical,
        &stacked.stack_id,
    );
    assert!(matches!(
        result,
        Err(Error::Stack { reason: StackRejection::LandProviderUnsupported { provider } })
        if provider == shared_types::provider::ProviderKind::GitLab.to_string()
    ));
}

#[test]
fn bind_provider_confirmation_refuses_a_stale_preview() {
    use gitvane_core::stack_provider_binding::{
        confirm_stack_provider_binding_impl, preview_stack_provider_binding_impl,
    };

    let stacked = stacked_fixture();
    let head: Value = serde_json::from_str(&stacked.payload).unwrap();
    let tip = head["nodes"][0]["tipOid"].as_str().unwrap();
    let transport = SubmissionTransport::new(vec![
        submission_repository_response(),
        submission_list_response(
            &stacked.node_branch,
            &stacked.trunk_branch,
            tip,
            BIND_OPEN_PR_NUMBER,
        ),
        submission_list_response(
            &stacked.node_branch,
            &stacked.trunk_branch,
            tip,
            BIND_OPEN_PR_NUMBER,
        ),
    ]);
    let (store, provider, canonical, runtime) = bind_provider_fixture(&stacked, transport);
    let _runtime_guard = runtime.enter();
    let mut preview = preview_stack_provider_binding_impl(
        &store,
        &provider,
        stacked.fixture.path.to_str().unwrap(),
        &canonical,
        &stacked.stack_id,
    )
    .unwrap();
    preview.store_revision += 1;
    let result = confirm_stack_provider_binding_impl(
        &store,
        &provider,
        stacked.fixture.path.to_str().unwrap(),
        &canonical,
        preview,
    );
    assert!(matches!(
        result,
        Err(Error::Stack { reason: StackRejection::StackProviderBindingPreviewStale { stack_id } })
        if stack_id == stacked.stack_id
    ));
}

#[test]
fn bind_provider_preview_refuses_ambiguous_existing_pull_requests() {
    use gitvane_core::stack_provider_binding::preview_stack_provider_binding_impl;

    let stacked = stacked_fixture();
    let head: Value = serde_json::from_str(&stacked.payload).unwrap();
    let tip = head["nodes"][0]["tipOid"].as_str().unwrap();
    let first =
        submission_response(&stacked.node_branch, &stacked.trunk_branch, tip, BIND_OPEN_PR_NUMBER)
            .unwrap();
    let second = submission_response(
        &stacked.node_branch,
        &stacked.trunk_branch,
        tip,
        BIND_SECOND_PR_NUMBER,
    )
    .unwrap();
    let first: Value = serde_json::from_slice(&first.body).unwrap();
    let second: Value = serde_json::from_slice(&second.body).unwrap();
    let listing = Ok(providers::transport::HttpResponse {
        status: reqwest::StatusCode::OK,
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&vec![first, second]).unwrap(),
    });
    let transport = SubmissionTransport::new(vec![submission_repository_response(), listing]);
    let (store, provider, canonical, runtime) =
        bind_provider_fixture(&stacked, Arc::clone(&transport));
    let _runtime_guard = runtime.enter();
    let result = preview_stack_provider_binding_impl(
        &store,
        &provider,
        stacked.fixture.path.to_str().unwrap(),
        &canonical,
        &stacked.stack_id,
    );
    assert!(matches!(
        result,
        Err(Error::Stack { reason: StackRejection::ProviderBindingAmbiguous { branch_name } })
        if branch_name == stacked.node_branch
    ));
    assert_eq!(transport.requests.lock().unwrap().len(), 2);
}

#[test]
fn bind_provider_preview_refuses_a_stack_node_without_a_pull_request() {
    use gitvane_core::stack_provider_binding::preview_stack_provider_binding_impl;

    let stacked = stacked_fixture();
    let listing = Ok(providers::transport::HttpResponse {
        status: reqwest::StatusCode::OK,
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&Vec::<Value>::new()).unwrap(),
    });
    let transport = SubmissionTransport::new(vec![submission_repository_response(), listing]);
    let (store, provider, canonical, runtime) =
        bind_provider_fixture(&stacked, Arc::clone(&transport));
    let _runtime_guard = runtime.enter();
    let result = preview_stack_provider_binding_impl(
        &store,
        &provider,
        stacked.fixture.path.to_str().unwrap(),
        &canonical,
        &stacked.stack_id,
    );
    assert!(matches!(
        result,
        Err(Error::Stack { reason: StackRejection::LandBindingMissing { branch_name } })
        if branch_name == stacked.node_branch
    ));
    assert_eq!(transport.requests.lock().unwrap().len(), 2);
}

#[test]
fn bind_provider_preview_accepts_a_merged_pull_request() {
    use gitvane_core::stack_provider_binding::preview_stack_provider_binding_impl;

    let stacked = stacked_fixture();
    let head: Value = serde_json::from_str(&stacked.payload).unwrap();
    let tip = head["nodes"][0]["tipOid"].as_str().unwrap();
    let response = submission_response(
        &stacked.node_branch,
        &stacked.trunk_branch,
        tip,
        BIND_MERGED_PR_NUMBER,
    )
    .unwrap();
    let mut request: Value = serde_json::from_slice(&response.body).unwrap();
    request["state"] = Value::String("closed".to_owned());
    request["merged_at"] = Value::String("2026-10-05T12:00:00Z".to_owned());
    let listing = Ok(providers::transport::HttpResponse {
        status: reqwest::StatusCode::OK,
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&vec![request]).unwrap(),
    });
    let transport = SubmissionTransport::new(vec![submission_repository_response(), listing]);
    let (store, provider, canonical, runtime) =
        bind_provider_fixture(&stacked, Arc::clone(&transport));
    let _runtime_guard = runtime.enter();
    let preview = preview_stack_provider_binding_impl(
        &store,
        &provider,
        stacked.fixture.path.to_str().unwrap(),
        &canonical,
        &stacked.stack_id,
    )
    .unwrap();
    let binding = preview.bound.nodes[0].provider_binding.as_ref().unwrap();
    assert_eq!(preview.bound.nodes.len(), 1);
    assert_eq!(binding.change_request_number, BIND_MERGED_PR_NUMBER);
    assert_eq!(binding.state, shared_types::provider::ProviderRequestState::Merged);
    assert_eq!(transport.requests.lock().unwrap().len(), 2);
}

fn observed_submission_request(
    branch: &str,
    base: &str,
    head: &str,
    number: u64,
) -> providers::contract::dto::ChangeRequest {
    let transport = SubmissionTransport::new(vec![
        submission_repository_response(),
        submission_response(branch, base, head, number),
    ]);
    let (adapter, identity) = submission_adapter(transport);
    tokio::runtime::Runtime::new().unwrap().block_on(adapter.request(&identity, number)).unwrap()
}

fn create_action(branch: &str, base: &str) -> shared_types::StackSubmissionAction {
    shared_types::StackSubmissionAction::CreateChangeRequest {
        branch_name: branch.to_owned(),
        target_branch: base.to_owned(),
        account_id: "account-1".to_owned(),
        repository: shared_types::ProviderRepositoryKey {
            provider: shared_types::provider::ProviderKind::GitHub,
            remote_repository_id: "42".to_owned(),
        },
    }
}

fn create_preview(
    actions: Vec<shared_types::StackSubmissionAction>,
) -> shared_types::StackSubmissionPreview {
    let layers = actions
        .iter()
        .map(|action| {
            let shared_types::StackSubmissionAction::CreateChangeRequest { branch_name, .. } =
                action
            else {
                panic!("creation action expected");
            };
            shared_types::StackSubmissionLayer {
                branch_name: branch_name.clone(),
                tip_oid: if branch_name == "feature" { "a".repeat(40) } else { "b".repeat(40) },
                provider_binding: None,
            }
        })
        .collect();
    let id = shared_types::StackId::new("stack-test".to_owned());
    shared_types::StackSubmissionPreview {
        root_branch: None,
        repository_identity: "fixture".to_owned(),
        stack_id: id.clone(),
        stack_schema_version: shared_types::STACK_SCHEMA_VERSION,
        trunk_branch: "main".to_owned(),
        remote_name: "origin".to_owned(),
        layers_bottom_to_top: layers,
        observed_remote_tips: Vec::new(),
        provider_sync_steps: Vec::new(),
        planned_actions: actions,
        provider_projection: shared_types::StackProviderProjection {
            stack_id: id,
            native_chains: Vec::new(),
            native_child_by_branch: Default::default(),
            base_chains: Vec::new(),
            change_request_bases: Vec::new(),
            unprojected_edges: Vec::new(),
            rejected_overrides: Vec::new(),
        },
    }
}

#[test]
fn confirm_actions_create_pull_requests_with_parent_bases() {
    use gitvane_core::stack_submission::{
        ActionExecutionContext, ActionResult, BoundRepositories, BoundRepository,
        submission_run_action,
    };
    let transport = SubmissionTransport::new(vec![
        submission_repository_response(),
        submission_response("feature", "main", &"a".repeat(40), 1),
        submission_response("feature/child", "feature", &"b".repeat(40), 2),
    ]);
    let (adapter, identity) = submission_adapter(Arc::clone(&transport));
    let actions = vec![create_action("feature", "main"), create_action("feature/child", "feature")];
    let preview = create_preview(actions.clone());
    let mut repositories = BoundRepositories::new();
    repositories.insert(
        (
            "account-1".to_owned(),
            shared_types::ProviderRepositoryKey {
                provider: shared_types::provider::ProviderKind::GitHub,
                remote_repository_id: "42".to_owned(),
            },
        ),
        BoundRepository {
            connection: Arc::new(SubmissionConnection(adapter)),
            identity,
            host: "github.com".to_owned(),
            full_path: "group/project".to_owned(),
        },
    );
    let bindings = Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = Arc::clone(&bindings);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        tokio::task::spawn_blocking(move || {
            let record = |branch: &str, binding: &shared_types::StackProviderBinding| {
                captured.lock().unwrap().push((branch.to_owned(), binding.clone()));
                Ok(())
            };
            let context = ActionExecutionContext {
                repo_path: "unused",
                remote_name: "origin",
                preview: &preview,
                repositories: &repositories,
                credentials: &NoSubmissionCredentials,
                report_warning: &|_| {},
                record_created_binding: &record,
                layer_title: &|branch| Ok(branch.to_string()),
            };
            for action in &actions {
                assert!(matches!(
                    submission_run_action(action, None, &context).unwrap(),
                    ActionResult::Applied
                ));
            }
        })
        .await
        .unwrap();
    });
    let recorded = bindings.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].1.target_branch, "main");
    assert_eq!(recorded[1].1.target_branch, "feature");
    assert_eq!(recorded[0].1.source_repository_id, None);
    assert_eq!(recorded[1].1.source_repository_id, None);
    let stacked = stacked_fixture();
    let mut saved: Stack = serde_json::from_str(&stacked.payload).unwrap();
    saved.nodes[0].provider_binding = Some(recorded[0].1.clone());
    let observed = observed_submission_request("feature", "main", &"a".repeat(40), 1);
    let next_preview = gitvane_core::stack_submission_sources::enrich_observed_sources(
        &saved,
        &[("feature".to_owned(), observed)],
    )
    .unwrap();
    assert_eq!(next_preview.nodes[0].provider_binding, saved.nodes[0].provider_binding);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    let posts: Vec<_> =
        requests.iter().filter(|request| request.method() == reqwest::Method::POST).collect();
    assert_eq!(posts.len(), 2);
    for (request, expected_base) in posts.into_iter().zip(["main", "feature"]) {
        assert_eq!(request.method(), reqwest::Method::POST);
        let body: Value =
            serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body["base"], expected_base);
    }
}

#[test]
fn uncertain_pull_request_write_stops_submission() {
    use gitvane_core::stack_submission::{
        ActionExecutionContext, ActionResult, BoundRepositories, BoundRepository,
        submission_run_action,
    };
    let transport = SubmissionTransport::new(vec![
        submission_repository_response(),
        Err(providers::transport::TransportFault::new(
            providers::transport::diagnostics::ConnectionFailure::Timeout,
        )),
    ]);
    let (adapter, identity) = submission_adapter(Arc::clone(&transport));
    let action = create_action("feature", "main");
    let preview = create_preview(vec![action.clone()]);
    let mut repositories = BoundRepositories::new();
    repositories.insert(
        (
            "account-1".to_owned(),
            shared_types::ProviderRepositoryKey {
                provider: shared_types::provider::ProviderKind::GitHub,
                remote_repository_id: "42".to_owned(),
            },
        ),
        BoundRepository {
            connection: Arc::new(SubmissionConnection(adapter)),
            identity,
            host: "github.com".to_owned(),
            full_path: "group/project".to_owned(),
        },
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let result = runtime.block_on(async {
        tokio::task::spawn_blocking(move || {
            submission_run_action(
                &action,
                None,
                &ActionExecutionContext {
                    repo_path: "unused",
                    remote_name: "origin",
                    preview: &preview,
                    repositories: &repositories,
                    credentials: &NoSubmissionCredentials,
                    report_warning: &|_| {},
                    record_created_binding: &|_, _| panic!("uncertain write cannot bind"),
                    layer_title: &|branch| Ok(branch.to_string()),
                },
            )
            .unwrap()
        })
        .await
        .unwrap()
    });
    assert!(matches!(result, ActionResult::Uncertain));
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
}

#[test]
fn confirmed_creation_binding_failure_returns_local_error_and_remains_recoverable() {
    use gitvane_core::stack_journal::SqlStackOperationJournal;
    use gitvane_core::stack_submission::{
        ActionExecutionContext, BoundRepositories, BoundRepository, execute_submission_action,
        operation_for,
    };
    use shared_types::{StackOperationId, StackOperationState, StackStepState};

    let stacked = stacked_fixture();
    let stack: Stack = serde_json::from_str(&stacked.payload).unwrap();
    let transport = SubmissionTransport::new(vec![
        submission_repository_response(),
        submission_response(
            &stacked.node_branch,
            &stacked.trunk_branch,
            &stack.nodes[0].tip_oid,
            7,
        ),
    ]);
    let (adapter, identity) = submission_adapter(Arc::clone(&transport));
    let mut repositories = BoundRepositories::new();
    repositories.insert(
        (
            "account-1".to_owned(),
            shared_types::ProviderRepositoryKey {
                provider: shared_types::provider::ProviderKind::GitHub,
                remote_repository_id: "42".to_owned(),
            },
        ),
        BoundRepository {
            connection: Arc::new(SubmissionConnection(adapter)),
            identity,
            host: "github.com".to_owned(),
            full_path: "group/project".to_owned(),
        },
    );
    let action = create_action(&stacked.node_branch, &stacked.trunk_branch);
    let mut preview = create_preview(vec![action.clone()]);
    preview.stack_id = stack.id;
    preview.repository_identity = stack.repository_identity.clone();
    preview.layers_bottom_to_top[0].tip_oid = stack.nodes[0].tip_oid.clone();
    let repository_identity = preview.repository_identity.clone();
    let operation_id =
        StackOperationId::new(store::RecordId::generate().unwrap().as_str().to_owned());
    let operation = operation_for(&preview, operation_id.clone()).unwrap();
    let sql = Arc::new(reopen_gui_owner(stacked.data_dir.path()));
    let thread_store = Arc::clone(&sql);
    let thread_id = operation_id.clone();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let error = runtime.block_on(async {
        tokio::task::spawn_blocking(move || {
            let mut journal =
                SqlStackOperationJournal::new(thread_store, stack.repository_identity);
            git_engine::StackOperationJournal::begin(&mut journal, &operation).unwrap();
            execute_submission_action(
                &mut journal,
                &thread_id,
                0,
                &action,
                None,
                &ActionExecutionContext {
                    repo_path: "unused",
                    remote_name: "origin",
                    preview: &preview,
                    repositories: &repositories,
                    credentials: &NoSubmissionCredentials,
                    report_warning: &|_| {},
                    record_created_binding: &|_, _| {
                        Err(Error::Validation { reason: "local binding rejected".to_owned() })
                    },
                    layer_title: &|branch| Ok(branch.to_string()),
                },
            )
            .err()
            .expect("local error returned")
        })
        .await
        .unwrap()
    });
    assert!(matches!(error, Error::Validation { reason } if reason == "local binding rejected"));
    let stored = runtime
        .block_on(sql.find_stack_operation(
            store::RecordId::parse(operation_id.as_str()).unwrap(),
            repository_identity,
        ))
        .unwrap()
        .unwrap();
    let recovered = gitvane_core::stack_convert::stored_stack_operation_to_dto(stored).unwrap();
    assert_eq!(recovered.steps.len(), 1);
    assert_eq!(recovered.steps[0].state, StackStepState::Uncertain);
    assert!(matches!(recovered.state, StackOperationState::Failed { .. }));
    assert_eq!(transport.requests.lock().unwrap().len(), 2);
}

#[test]
fn uncertain_pull_request_is_recovered_and_bound_to_the_stack() {
    use gitvane_core::stack_journal::SqlStackOperationJournal;
    use gitvane_core::stack_submission::operation_for;
    use shared_types::provider::{ProviderAccount, ProviderDeployment, ProviderKind};
    use shared_types::{StackOperationId, StackOperationState, StackStepState};

    let stacked = stacked_fixture();
    let stack: Stack = serde_json::from_str(&stacked.payload).unwrap();
    let transport = SubmissionTransport::new(vec![
        submission_repository_response(),
        submission_list_response(
            &stacked.node_branch,
            &stacked.trunk_branch,
            &stack.nodes[0].tip_oid,
            7,
        ),
    ]);
    let (adapter, identity) = submission_adapter(Arc::clone(&transport));
    let sql = Arc::new(reopen_gui_owner(stacked.data_dir.path()));
    let scope = identity.scope().clone();
    let reference = providers::contract::credential_owner::CredentialOwner::for_api(&scope)
        .reference()
        .unwrap();
    let registration = store::PullRequestCacheRegistration {
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").unwrap(),
        origin: "https://github.com:443".to_owned(),
        remote_account_id: "1".to_owned(),
        credential_reference: store::CredentialReference::parse(&reference).unwrap(),
        login: Some("tester".to_owned()),
        remote_repository_id: "42".to_owned(),
        display_name: "group/project".to_owned(),
        full_path: "group/project".to_owned(),
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let registered = runtime.block_on(sql.register_pull_request_cache(registration)).unwrap();
    let account = shared_types::provider::ProviderAccountView::new(
        ProviderAccount {
            connection_id: scope.id().as_str().to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "tester".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        registered.account.id.as_str().to_owned(),
    );
    let provider = RecoverySubmissionProvider {
        account: account.clone(),
        connection: Arc::new(SubmissionConnection(adapter)),
        repository: shared_types::ProviderRepositoryKey {
            provider: ProviderKind::GitHub,
            remote_repository_id: "42".to_owned(),
        },
    };
    let mut action = create_action(&stacked.node_branch, &stacked.trunk_branch);
    let shared_types::StackSubmissionAction::CreateChangeRequest { account_id, .. } = &mut action
    else {
        panic!("creation action expected");
    };
    *account_id = registered.account.id.as_str().to_owned();
    let mut preview = create_preview(vec![action]);
    preview.stack_id = stack.id.clone();
    preview.repository_identity = stack.repository_identity.clone();
    preview.layers_bottom_to_top[0].tip_oid = stack.nodes[0].tip_oid.clone();
    let operation_id =
        StackOperationId::new(store::RecordId::generate().unwrap().as_str().to_owned());
    let operation = operation_for(&preview, operation_id.clone()).unwrap();
    let mut journal =
        SqlStackOperationJournal::new(Arc::clone(&sql), stack.repository_identity.clone());
    let runtime_guard = runtime.enter();
    git_engine::StackOperationJournal::begin(&mut journal, &operation).unwrap();
    git_engine::StackOperationJournal::set_step_state(
        &mut journal,
        &operation_id,
        0,
        StackStepState::Dispatching,
        gitvane_core::stack_submission::now_unix_ms().unwrap(),
    )
    .unwrap();
    git_engine::StackOperationJournal::set_step_state(
        &mut journal,
        &operation_id,
        0,
        StackStepState::Uncertain,
        gitvane_core::stack_submission::now_unix_ms().unwrap(),
    )
    .unwrap();
    git_engine::StackOperationJournal::transition(
        &mut journal,
        &operation_id,
        &StackOperationState::Failed {
            detail: gitvane_core::stack_submission::SUBMISSION_UNCERTAIN.to_owned(),
        },
        gitvane_core::stack_submission::now_unix_ms().unwrap(),
    )
    .unwrap();
    drop(runtime_guard);
    let operation_id = operation_id.as_str().to_owned();
    let path = stacked.fixture.path.clone();
    let recovery_store = Arc::clone(&sql);
    let recovered = runtime.block_on(async {
        tokio::task::spawn_blocking(move || {
            gitvane_core::stack_submission_recovery::recover_uncertain_submission_with_provider(
                &recovery_store,
                &path,
                &operation_id,
                &NoSubmissionCredentials,
                &provider,
            )
        })
        .await
        .unwrap()
        .unwrap()
    });
    assert_eq!(recovered.steps.len(), 1);
    assert_eq!(recovered.steps[0].state, StackStepState::Applied);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let verify_store = store::open_peer_sql_store(stacked.data_dir.path()).unwrap();
    let stored = runtime
        .block_on(verify_store.load_stack_with_import(
            stack.id.as_str().to_owned(),
            stack.repository_identity.clone(),
        ))
        .unwrap()
        .unwrap();
    let saved = gitvane_core::stack_convert::stack_with_import_to_dto(stored).unwrap();
    let binding = saved.nodes[0].provider_binding.as_ref().unwrap();
    assert_eq!(binding.change_request_number, 7);
    assert_eq!(binding.target_branch, stacked.trunk_branch);
    assert_eq!(binding.source_repository_id, None);
    let observed = observed_submission_request(
        &stacked.node_branch,
        &stacked.trunk_branch,
        &stack.nodes[0].tip_oid,
        7,
    );
    let next_preview = gitvane_core::stack_submission_sources::enrich_observed_sources(
        &saved,
        &[(stacked.node_branch.clone(), observed)],
    )
    .unwrap();
    assert_eq!(next_preview.nodes[0].provider_binding, saved.nodes[0].provider_binding);

    for (observed_base, expected_state) in
        [("review-base", StackStepState::Applied), (&stacked.trunk_branch, StackStepState::Failed)]
    {
        let transport = SubmissionTransport::new(vec![
            submission_repository_response(),
            submission_response(&stacked.node_branch, observed_base, &stack.nodes[0].tip_oid, 7),
        ]);
        let (adapter, _) = submission_adapter(Arc::clone(&transport));
        let provider = RecoverySubmissionProvider {
            account: account.clone(),
            connection: Arc::new(SubmissionConnection(adapter)),
            repository: shared_types::ProviderRepositoryKey {
                provider: ProviderKind::GitHub,
                remote_repository_id: "42".to_owned(),
            },
        };
        let mut base_preview = preview.clone();
        base_preview.planned_actions = vec![shared_types::StackSubmissionAction::RetargetBase {
            branch_name: stacked.node_branch.clone(),
            binding: binding.clone(),
            projected_base: shared_types::StackProjectedBase {
                branch_name: stacked.node_branch.clone(),
                target_branch: "review-base".to_owned(),
            },
        }];
        let base_operation_id =
            StackOperationId::new(store::RecordId::generate().unwrap().as_str().to_owned());
        let base_operation = operation_for(&base_preview, base_operation_id.clone()).unwrap();
        let mut base_journal =
            SqlStackOperationJournal::new(Arc::clone(&sql), stack.repository_identity.clone());
        let runtime_guard = runtime.enter();
        git_engine::StackOperationJournal::begin(&mut base_journal, &base_operation).unwrap();
        git_engine::StackOperationJournal::set_step_state(
            &mut base_journal,
            &base_operation_id,
            0,
            StackStepState::Dispatching,
            gitvane_core::stack_submission::now_unix_ms().unwrap(),
        )
        .unwrap();
        git_engine::StackOperationJournal::set_step_state(
            &mut base_journal,
            &base_operation_id,
            0,
            StackStepState::Uncertain,
            gitvane_core::stack_submission::now_unix_ms().unwrap(),
        )
        .unwrap();
        git_engine::StackOperationJournal::transition(
            &mut base_journal,
            &base_operation_id,
            &StackOperationState::Failed {
                detail: gitvane_core::stack_submission::SUBMISSION_UNCERTAIN.to_owned(),
            },
            gitvane_core::stack_submission::now_unix_ms().unwrap(),
        )
        .unwrap();
        drop(runtime_guard);
        let recovery_store = Arc::clone(&sql);
        let path = stacked.fixture.path.clone();
        let base_operation_id = base_operation_id.as_str().to_owned();
        let recovered = runtime.block_on(async {
            tokio::task::spawn_blocking(move || {
                gitvane_core::stack_submission_recovery::recover_uncertain_submission_with_provider(
                    &recovery_store,
                    &path,
                    &base_operation_id,
                    &NoSubmissionCredentials,
                    &provider,
                )
            })
            .await
            .unwrap()
            .unwrap()
        });
        assert_eq!(recovered.steps.len(), 1);
        assert_eq!(recovered.steps[0].state, expected_state);
        assert_eq!(transport.requests.lock().unwrap().len(), 2);
    }
}

#[test]
fn adopt_with_the_discovery_trunk_accepts_a_candidate_after_the_trunk_advanced() {
    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let trunk = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let first = create_branch_commit(&fixture, LOCAL_CHAIN_BRANCHES[0], fixture.head);
    create_branch_commit(&fixture, LOCAL_CHAIN_BRANCHES[1], first);
    advance_trunk(&fixture, &trunk);

    let (discover_exit, discovery) = json_data(
        data_dir.path(),
        &fixture.path,
        &["stack", "discover-local", "--trunk-branch", &trunk],
    );
    assert_eq!(discover_exit, 0, "{discovery}");
    let discovered = discovery["result"]["data"]["stacks"].as_array().unwrap();
    assert_eq!(discovered.len(), 1);
    let candidate_id = discovered[0]["id"].as_str().unwrap();

    let (adopt_exit, adopted) = json_data(
        data_dir.path(),
        &fixture.path,
        &["stack", "adopt", candidate_id, "--trunk-branch", &trunk],
    );
    assert_eq!(adopt_exit, 0, "{adopted}");
    assert_success(&adopted, "stack.adopt", "adopt");
    assert_eq!(adopted["result"]["data"]["id"], candidate_id);
}

fn create_remote_commit(
    fixture: &common::Fixture,
    remote_ref: &str,
    parent_oid: git2::Oid,
    message: &str,
) -> git2::Oid {
    let parent = fixture.repo.find_commit(parent_oid).unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let tip =
        fixture.repo.commit(None, &signature, &signature, message, &tree, &[&parent]).unwrap();
    fixture.repo.reference(remote_ref, tip, true, message).unwrap();
    tip
}

fn remote_candidate_pr(
    number: i32,
    head: &str,
    base: &str,
    head_oid: git2::Oid,
    repository_id: &store::RecordId,
) -> store::PullRequestRecord {
    store::PullRequestRecord {
        id: store::RecordId::generate().unwrap(),
        provider_repository_id: repository_id.clone(),
        remote_pull_request_id: format!("remote-{number}"),
        number,
        title: format!("change {number}"),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(&head_oid.to_string()).unwrap(),
        fetched_at: 0,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: store::PullRequestFacts {
            head_ref_name: Some(head.to_owned()),
            base_ref_name: Some(base.to_owned()),
            ..Default::default()
        },
        display: Default::default(),
    }
}

fn remote_candidate_fixture() -> (common::Fixture, tempfile::TempDir, String, git2::Oid, git2::Oid)
{
    use providers::contract::identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
    };
    use providers::transport::origin::InstanceOrigin;

    let fixture = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    let trunk_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    fixture
        .repo
        .remote(
            REMOTE_CANDIDATE_REMOTE,
            &format!("https://{REMOTE_CANDIDATE_HOST}/{REMOTE_CANDIDATE_FULL_PATH}.git"),
        )
        .unwrap();
    let branch_a_ref =
        format!("refs/remotes/{REMOTE_CANDIDATE_REMOTE}/{REMOTE_CANDIDATE_BRANCH_A}");
    let branch_b_ref =
        format!("refs/remotes/{REMOTE_CANDIDATE_REMOTE}/{REMOTE_CANDIDATE_BRANCH_B}");
    let feature_a = create_remote_commit(&fixture, &branch_a_ref, fixture.head, "feature a");
    let feature_b = create_remote_commit(&fixture, &branch_b_ref, feature_a, "feature b");
    let mirror_path = fixture.temp.path().join(REMOTE_CANDIDATE_MIRROR_DIRECTORY);
    git2::Repository::init_bare(&mirror_path).unwrap();
    let mut mirror_remote = fixture.repo.remote_anonymous(mirror_path.to_str().unwrap()).unwrap();
    mirror_remote
        .push(
            &[
                format!("{branch_a_ref}:{LOCAL_BRANCH_REF_PREFIX}{REMOTE_CANDIDATE_BRANCH_A}"),
                format!("{branch_b_ref}:{LOCAL_BRANCH_REF_PREFIX}{REMOTE_CANDIDATE_BRANCH_B}"),
            ],
            None,
        )
        .unwrap();
    drop(mirror_remote);
    fixture
        .repo
        .config()
        .unwrap()
        .set_str(
            &format!(
                "{REMOTE_CANDIDATE_REWRITE_KEY_PREFIX}{}{REMOTE_CANDIDATE_REWRITE_KEY_SUFFIX}",
                mirror_path.to_str().unwrap()
            ),
            &format!("https://{REMOTE_CANDIDATE_HOST}/{REMOTE_CANDIDATE_FULL_PATH}.git"),
        )
        .unwrap();

    let store = store::open_peer_sql_store(data_dir.path()).unwrap();
    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").unwrap(),
        InstanceOrigin::parse(&format!("https://{REMOTE_CANDIDATE_HOST}")).unwrap(),
    );
    let scope = AccountScope::new(instance, AccountId::new("1").unwrap());
    let reference = providers::contract::credential_owner::CredentialOwner::for_api(&scope)
        .reference()
        .unwrap();
    let registration = store::PullRequestCacheRegistration {
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse(REMOTE_CANDIDATE_HOST).unwrap(),
        origin: format!("https://{REMOTE_CANDIDATE_HOST}:443"),
        remote_account_id: "1".to_owned(),
        credential_reference: store::CredentialReference::parse(&reference).unwrap(),
        login: Some("fixture".to_owned()),
        remote_repository_id: "42".to_owned(),
        display_name: REMOTE_CANDIDATE_FULL_PATH.to_owned(),
        full_path: REMOTE_CANDIDATE_FULL_PATH.to_owned(),
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let registered = runtime.block_on(store.register_pull_request_cache(registration)).unwrap();
    let pr_a = remote_candidate_pr(
        REMOTE_CANDIDATE_PR_A,
        REMOTE_CANDIDATE_BRANCH_A,
        &trunk_branch,
        feature_a,
        &registered.repository.id,
    );
    let pr_b = remote_candidate_pr(
        REMOTE_CANDIDATE_PR_B,
        REMOTE_CANDIDATE_BRANCH_B,
        REMOTE_CANDIDATE_BRANCH_A,
        feature_b,
        &registered.repository.id,
    );
    runtime.block_on(store.upsert_pull_request(pr_a)).unwrap();
    runtime.block_on(store.upsert_pull_request(pr_b)).unwrap();
    drop(store);

    (fixture, data_dir, trunk_branch, feature_a, feature_b)
}

#[test]
fn remote_only_candidate_lists_and_adopts_through_the_shared_core_path() {
    let (fixture, data_dir, trunk_branch, feature_a, feature_b) = remote_candidate_fixture();

    let (list_exit, listed) = json_data(data_dir.path(), &fixture.path, &["stack", "candidates"]);
    assert_eq!(list_exit, 0, "{listed}");
    assert_success(&listed, "stack.candidates", "candidates");
    assert_eq!(listed["result"]["data"]["remoteName"], REMOTE_CANDIDATE_REMOTE);
    let stacks = listed["result"]["data"]["stacks"].as_array().unwrap();
    assert_eq!(stacks.len(), 1, "{listed}");
    assert_eq!(stacks[0]["trunkBranch"], trunk_branch);
    let branches = stacks[0]["branches"].as_array().unwrap();
    assert_eq!(branches.len(), 2, "{listed}");
    assert_eq!(branches[0]["branchName"], REMOTE_CANDIDATE_BRANCH_A);
    assert_eq!(branches[0]["number"], REMOTE_CANDIDATE_PR_A);
    assert_eq!(branches[1]["branchName"], REMOTE_CANDIDATE_BRANCH_B);
    assert_eq!(branches[1]["number"], REMOTE_CANDIDATE_PR_B);

    let (adopt_exit, adopted) = json_data(
        data_dir.path(),
        &fixture.path,
        &[
            "stack",
            "adopt-remote",
            "--branch",
            REMOTE_CANDIDATE_BRANCH_A,
            "--branch",
            REMOTE_CANDIDATE_BRANCH_B,
        ],
    );
    assert_eq!(adopt_exit, 0, "{adopted}");
    assert_success(&adopted, "stack.adopt-remote", "adopt");
    let nodes = adopted["result"]["data"]["nodes"].as_array().unwrap();
    let branch_names: Vec<&str> =
        nodes.iter().map(|node| node["branchName"].as_str().unwrap()).collect();
    assert_eq!(branch_names, vec![REMOTE_CANDIDATE_BRANCH_A, REMOTE_CANDIDATE_BRANCH_B]);
    assert_eq!(
        fixture.repo.refname_to_id(&format!("refs/heads/{REMOTE_CANDIDATE_BRANCH_A}")).unwrap(),
        feature_a
    );
    assert_eq!(
        fixture.repo.refname_to_id(&format!("refs/heads/{REMOTE_CANDIDATE_BRANCH_B}")).unwrap(),
        feature_b
    );
}

#[test]
fn adopt_remote_without_a_branch_argument_is_refused() {
    let (fixture, data_dir, ..) = remote_candidate_fixture();
    let (exit, reply) = json_data(data_dir.path(), &fixture.path, &["stack", "adopt-remote"]);
    assert_eq!(exit, 2, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
}
