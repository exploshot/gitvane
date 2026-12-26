use crate::common;
use providers::transport::SpendCaller;
use test_support::commit_child_tree;

use clap::CommandFactory;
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
const STACK_RECOVERY_MUTATIONS: [&str; 6] =
    ["dropped", "import", "reparent", "refresh-restore", "restore-backup", "land-forget"];
const STACK_PROVIDER_MUTATIONS: [&str; 5] =
    ["submit", "submit-recover", "land", "land-recover", "bind-provider"];
const LEASE_OWNER: &str = "ada";
const LEASE_TASK: &str = "proj-476";
const UNKNOWN_OPERATION: &str = "op-unknown";
const BUSY_EXIT: i32 = 6;
const CONFIRMATION_VERSION: u32 = 1;
const BIND_OPEN_PR_NUMBER: u64 = 17;
const BIND_SECOND_PR_NUMBER: u64 = 18;
const ADOPTION_UPPER_BRANCH: &str = "feature-top";
const BIND_FORK_REPOSITORY_ID: u64 = 99;
const LOCAL_CHAIN_BRANCHES: [&str; 3] = ["feature/z", "feature/a", "feature/m"];
const UNRELATED_LOCAL_BRANCH: &str = "other";
const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
const REMOTE_CANDIDATE_REMOTE: &str = "origin";
const REMOTE_CANDIDATE_HOST: &str = "github.com";
const REMOTE_CANDIDATE_FULL_PATH: &str = "group/project";
const REMOTE_CANDIDATE_BRANCH_A: &str = "feature-a";
const REMOTE_CANDIDATE_BRANCH_B: &str = "feature-b";
const REMOTE_CANDIDATE_PR_A: i32 = 101;
const REMOTE_CANDIDATE_PR_B: i32 = 102;

#[cfg(unix)]
fn assert_no_gui_owner(data_dir: &Path) {
    assert!(common::gui_owner_lock_is_free(data_dir));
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
    common::json_data(data_dir, repository, arguments)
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

impl StackedFixture {
    fn json(&self, arguments: &[&str]) -> (i32, Value) {
        json_data(self.data_dir.path(), &self.fixture.path, arguments)
    }

    fn human(&self, arguments: &[&str]) -> String {
        human_data(self.data_dir.path(), &self.fixture.path, arguments)
    }
}

fn advance_trunk(fixture: &common::Fixture, trunk_branch: &str) -> git2::Oid {
    test_support::write_and_stage(&fixture.repo, common::TRACKED, "two\n");
    let new_tip = test_support::commit_staged_to(
        &fixture.repo,
        Some("HEAD"),
        &[fixture.head],
        "advance trunk",
        &common::signature(),
    );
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
    let signature = crate::common::signature();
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

    let node_ref = format!("refs/heads/{node_branch}");
    let feature_tip = commit_child_tree(
        &fixture.repo,
        Some(&node_ref),
        fixture.head,
        &[(path, content)],
        "feature work",
        &common::signature(),
    );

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
fn create_then_list_returns_exactly_one_stack() {
    let stacked = stacked_fixture();
    let (exit, reply) = stacked.json(&["stack", "list"]);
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
fn stack_update_preserves_a_concurrently_renamed_title_in_cli_views() {
    const DISPLAY_NAME: &str = "Phase 4 delivery";
    const STALE_DISPLAY_NAME: &str = "Stale title";

    let stacked = stacked_fixture();
    let (exit, renamed) =
        stacked.json(&["stack", "rename", stacked.stack_id.as_str(), "--name", DISPLAY_NAME]);
    assert_eq!(exit, 0, "{renamed}");
    assert_success(&renamed, "stack.rename", "rename");
    let mut payload: Value = serde_json::from_str(&stacked.payload).expect("stack payload");
    payload["displayName"] = Value::String(STALE_DISPLAY_NAME.to_string());
    let payload = serde_json::to_string(&payload).expect("named stack payload");
    let (exit, reply) = stacked.json(&[
        "stack",
        "update",
        stacked.stack_id.as_str(),
        "--payload",
        payload.as_str(),
    ]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.update", "update");
    assert_eq!(reply["result"]["data"]["displayName"], DISPLAY_NAME);

    let (exit, reply) = stacked.json(&["stack", "list"]);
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
fn show_keeps_the_stored_tip_and_marks_a_deleted_branch_ref_missing() {
    let stacked = stacked_fixture();
    let node_ref = format!("refs/heads/{}", stacked.node_branch);
    let stored_tip = stacked.fixture.repo.refname_to_id(&node_ref).unwrap();
    stacked.fixture.repo.find_reference(&node_ref).unwrap().delete().unwrap();
    let (exit, reply) = stacked.json(&["stack", "show", stacked.stack_id.as_str()]);
    assert_eq!(exit, 0, "{reply}");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "expected one stack node: {reply}");
    assert_eq!(nodes[0]["tipOid"], stored_tip.to_string());
    let text = stacked.human(&["stack", "show", stacked.stack_id.as_str()]);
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
    let (exit, reply) = stacked.json(&["stack", "sync", stacked.stack_id.as_str()]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.sync", "sync");
    let nodes = reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "expected one synchronized node: {reply}");
    assert_eq!(nodes[0]["tipOid"], new_tip.to_string());
}

#[tokio::test]
async fn sync_refuses_a_stack_changed_after_its_snapshot_was_loaded() {
    let stacked = stacked_fixture();
    let (exit, show_reply) = stacked.json(&["stack", "show", stacked.stack_id.as_str()]);
    assert_eq!(exit, 0, "{show_reply}");
    let stale: Stack = serde_json::from_value(show_reply["result"]["data"].clone()).unwrap();
    let mut updated_payload: Value = serde_json::from_str(&stacked.payload).unwrap();
    updated_payload["frozenBranches"] = serde_json::json!([stacked.node_branch.clone()]);
    let updated_payload = updated_payload.to_string();
    let (exit, update_reply) = stacked.json(&[
        "stack",
        "update",
        stacked.stack_id.as_str(),
        "--payload",
        &updated_payload,
    ]);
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
        sync_stack_impl(&STACK_SERVICES, store, repo_path, stale, &[], canonical)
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
    let (exit, persisted) = stacked.json(&["stack", "show", stacked.stack_id.as_str()]);
    assert_eq!(exit, 0, "{persisted}");
    let nodes = persisted["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "expected one stored node: {persisted}");
    let text = stacked.human(&["stack", "show", stacked.stack_id.as_str()]);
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
    let (exit, reply) = stacked.json(&["stack", "sync", stacked.stack_id.as_str()]);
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
fn delete_removes_the_stack_from_subsequent_listings() {
    let stacked = stacked_fixture();
    let (exit, reply) = stacked.json(&["stack", "delete", stacked.stack_id.as_str()]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "stack.delete", "delete");

    let (exit, list_reply) = stacked.json(&["stack", "list"]);
    assert_eq!(exit, 0, "{list_reply}");
    let stacks = list_reply["result"]["data"]["stacks"].as_array().unwrap();
    assert_eq!(stacks.len(), 0, "expected 0 stacks after delete, found {}", stacks.len());
}

#[test]
fn preview_and_restack_move_the_stacked_branch_onto_the_advanced_trunk() {
    let stacked = stacked_fixture();
    let node_ref = format!("refs/heads/{}", stacked.node_branch);
    let original_node_tip = stacked.fixture.repo.refname_to_id(&node_ref).unwrap();
    let new_trunk_tip = advance_trunk(&stacked.fixture, &stacked.trunk_branch);

    let (exit, preview_reply) = stacked.json(&["stack", "preview", stacked.stack_id.as_str()]);
    assert_eq!(exit, 0, "{preview_reply}");
    assert_success(&preview_reply, "stack.preview", "preview");
    let after_edges = preview_reply["result"]["data"]["afterEdges"].as_array().unwrap();
    assert_eq!(after_edges.len(), 1, "expected exactly 1 edge, found {}", after_edges.len());
    assert_eq!(after_edges[0]["parentBranch"], stacked.trunk_branch);
    assert_eq!(after_edges[0]["childBranch"], stacked.node_branch);

    let (exit, restack_reply) = stacked.json(&["stack", "restack", stacked.stack_id.as_str()]);
    assert_eq!(exit, 0, "{restack_reply}");
    assert_success(&restack_reply, "stack.restack", "restack");

    let new_node_tip = stacked.fixture.repo.refname_to_id(&node_ref).unwrap();
    let node_commit = stacked.fixture.repo.find_commit(new_node_tip).unwrap();
    assert_eq!(node_commit.parent_count(), 1, "restacked node should keep exactly one parent");
    assert_eq!(node_commit.parent_id(0).unwrap(), new_trunk_tip);

    let (exit, points_reply) =
        stacked.json(&["stack", "restore-points", stacked.stack_id.as_str()]);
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
    let (restore_preview_exit, restore_preview_reply) =
        stacked.json(&["stack", "restore-backup", operation_id]);
    assert_eq!(restore_preview_exit, 0, "{restore_preview_reply}");
    let token = restore_preview_reply["result"]["data"]["confirmationToken"].as_str().unwrap();
    let (restore_exit, restore_reply) =
        stacked.json(&["stack", "restore-backup", operation_id, "--confirm", token]);
    assert_eq!(restore_exit, 0, "{restore_reply}");
    assert_success(&restore_reply, "stack.restore-backup", "restoreBackup");
    assert_eq!(stacked.fixture.repo.refname_to_id(&node_ref).unwrap(), original_node_tip);
}

#[tokio::test]
async fn abort_from_a_real_conflict_pause_preserves_the_original_branch() {
    let stacked = stacked_fixture_with_node_edit(common::TRACKED, "node edit\n");
    let original_tip = stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap();
    advance_trunk(&stacked.fixture, &stacked.trunk_branch);
    let (restack_exit, restack_reply) =
        stacked.json(&["stack", "restack", stacked.stack_id.as_str()]);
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
    let (abort_exit, abort_reply) = stacked.json(&["stack", "abort", operations[0].id.as_str()]);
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
    let (restack_exit, restack_reply) =
        stacked.json(&["stack", "restack", stacked.stack_id.as_str()]);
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
    let (skip_exit, skip_reply) =
        stacked.json(&["stack", "skip", operations[0].id.as_str(), stacked.node_branch.as_str()]);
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
    let (restack_exit, restack_reply) =
        stacked.json(&["stack", "restack", stacked.stack_id.as_str()]);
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

    let (continue_exit, continue_reply) = stacked.json(&[
        "stack",
        "continue",
        operations[0].id.as_str(),
        stacked.node_branch.as_str(),
    ]);
    assert_eq!(continue_exit, 0, "{continue_reply}");
    assert_success(&continue_reply, "stack.continue", "continue");
    assert_eq!(continue_reply["result"]["data"]["state"]["kind"], "completed");

    let actual_tip = stacked.fixture.repo.refname_to_id("refs/heads/feature").unwrap();
    assert_ne!(actual_tip, original_tip);
    let resolved_commit = stacked.fixture.repo.find_commit(actual_tip).unwrap();
    assert_eq!(resolved_commit.parent_id(0).unwrap(), new_trunk_tip);

    let (show_exit, show_reply) = stacked.json(&["stack", "show", stacked.stack_id.as_str()]);
    assert_eq!(show_exit, 0, "{show_reply}");
    assert_success(&show_reply, "stack.show", "show");
    let shown_nodes = show_reply["result"]["data"]["nodes"].as_array().unwrap();
    assert_eq!(shown_nodes.len(), 1, "expected one stack node: {shown_nodes:?}");
    assert_eq!(shown_nodes[0]["tipOid"], actual_tip.to_string());
    let shown_edges = show_reply["result"]["data"]["edges"].as_array().unwrap();
    assert_eq!(shown_edges.len(), 1, "expected one stack edge: {shown_edges:?}");
    assert_eq!(shown_edges[0]["forkOid"], new_trunk_tip.to_string());

    let (list_exit, list_reply) = stacked.json(&["stack", "list"]);
    assert_eq!(list_exit, 0, "{list_reply}");
    assert_success(&list_reply, "stack.list", "list");
    let listed_stacks = list_reply["result"]["data"]["stacks"].as_array().unwrap();
    assert_eq!(listed_stacks.len(), 1, "expected one stack: {listed_stacks:?}");
    let listed_nodes = listed_stacks[0]["nodes"].as_array().unwrap();
    assert_eq!(listed_nodes.len(), 1, "expected one listed node: {listed_nodes:?}");
    assert_eq!(listed_nodes[0]["tipOid"], actual_tip.to_string());
}

fn land_confirmation_token(stack_id: &str) -> String {
    let approval = gitvane_core::stack_land::StackLandApproval {
        preview: gitvane_core::stack_land::StackLandPreview {
            stack_id: shared_types::StackId::new(stack_id.to_owned()),
            repository_identity: "repository".to_owned(),
            remote_name: "origin".to_owned(),
            trunk_branch: "main".to_owned(),
            trunk_tip_oid: String::new(),
            store_revision: Some(1),
            merge_queue: true,
            requests_bottom_to_top: Vec::new(),
        },
        writes: vec![gitvane_core::stack_land::StackLandWrite {
            branch_name: "feature".to_owned(),
            change_request_number: 1,
            action: gitvane_core::stack_land::StackLandAction::Enqueue,
            later: true,
        }],
        queued: Some(1),
    };
    base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        serde_json::to_vec(
            &serde_json::json!({"version": CONFIRMATION_VERSION, "preview": approval}),
        )
        .unwrap(),
    )
}

#[test]
fn land_reads_back_the_confirmation_token_of_a_land_preview() {
    let stacked = stacked_fixture();
    let token = land_confirmation_token(&stacked.stack_id);
    let (exit, reply) =
        stacked.json(&["stack", "land", stacked.stack_id.as_str(), "--confirm", &token]);
    assert_ne!(exit, 0, "{reply}");
    assert!(!reply["message"].as_str().unwrap().contains("confirmation token"), "{reply}");
}

#[test]
fn land_refuses_a_confirmation_token_for_another_stack() {
    let stacked = stacked_fixture();
    let token = land_confirmation_token("another-stack");
    let (exit, reply) =
        stacked.json(&["stack", "land", stacked.stack_id.as_str(), "--confirm", &token]);
    assert_ne!(exit, 0, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains("another stack"), "{reply}");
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
        vec!["adopt", "--branch", node],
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
    covered.dedup();
    assert!(!expected.is_empty());
    assert_eq!(covered, expected);

    let held = spawn_take(&stacked.fixture.path, LEASE_OWNER, LEASE_TASK);
    assert_success(&held.reply, "lease.take", "lease");
    let mut refused = 0;
    for arguments in &mutations {
        let mut full = vec![STACK_SUBCOMMAND];
        full.extend(arguments.iter().copied());
        let (exit, reply) = stacked.json(&full);
        assert_eq!(exit, BUSY_EXIT, "{arguments:?}: {reply}");
        assert_failure(&reply, "worktree_occupied_by_agent", "busy");
        refused += 1;
    }
    assert_eq!(refused, mutations.len());
    let (exit, listed) = stacked.json(&[STACK_SUBCOMMAND, "list"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["result"]["data"]["stacks"].as_array().unwrap().len(), 1);
    assert_success(&close_and_wait(held), "lease.release", "lease");

    let (exit, deleted) = stacked.json(&[STACK_SUBCOMMAND, "delete", stack_id]);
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
    let (exit, reply) =
        stacked.json(&["stack", "submit", &stacked.stack_id, "--confirm", "invalid-token"]);
    assert_eq!(exit, 2, "{reply}");
    assert_failure(&reply, "validation", "invalid_input");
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
        credential_reference: store::CredentialReference::parse(&reference).unwrap(),
        login: Some("fixture".to_owned()),
        ..crate::common::github_cache_registration("1", "42", "group/project")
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

fn submission_preview_error(
    replies: Vec<providers::transport::TransportResult>,
    stacked: &StackedFixture,
) -> (Error, Vec<String>) {
    stacked.fixture.repo.remote("origin", "https://github.com/group/project.git").unwrap();
    let transport = SubmissionTransport::new(replies);
    let (store, provider, canonical, runtime) =
        bind_provider_fixture(stacked, Arc::clone(&transport));
    let _runtime_guard = runtime.enter();
    let error = gitvane_core::stack_submission::preview_stack_submission_impl(
        &store,
        &provider,
        &gitvane_core::stack_submission_session::SingleSourceCredentials(Arc::new(
            NoSubmissionCredentials,
        )),
        &canonical,
        shared_types::StackSubmissionPreviewRequest {
            repo_path: stacked.fixture.path.to_str().unwrap().to_owned(),
            stack_id: shared_types::StackId::new(stacked.stack_id.clone()),
            root_branch: None,
        },
    )
    .unwrap_err();
    let paths = transport
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|request| request.url().path().to_owned())
        .collect();
    (error, paths)
}

#[test]
fn submission_preview_links_an_unbound_branch_to_its_open_pull_request() {
    let stacked = stacked_fixture();
    let head: Value = serde_json::from_str(&stacked.payload).unwrap();
    let tip = head["nodes"][0]["tipOid"].as_str().unwrap();
    let list = submission_list_response(
        &stacked.node_branch,
        &stacked.trunk_branch,
        tip,
        BIND_OPEN_PR_NUMBER,
    );
    let moved = submission_response("renamed", &stacked.trunk_branch, tip, BIND_OPEN_PR_NUMBER);
    let (error, paths) =
        submission_preview_error(vec![submission_repository_response(), list, moved], &stacked);
    assert!(
        matches!(
            error,
            Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } }
        ),
        "{error:?}"
    );
    assert!(paths.last().unwrap().ends_with(&format!("/pulls/{BIND_OPEN_PR_NUMBER}")), "{paths:?}");
}

#[test]
fn submission_preview_refuses_a_branch_with_two_open_pull_requests() {
    let stacked = stacked_fixture();
    let head: Value = serde_json::from_str(&stacked.payload).unwrap();
    let tip = head["nodes"][0]["tipOid"].as_str().unwrap();
    let list = submission_stack_list_response(&[
        (&stacked.node_branch, &stacked.trunk_branch, tip, BIND_OPEN_PR_NUMBER),
        (&stacked.node_branch, "release", tip, BIND_SECOND_PR_NUMBER),
    ]);
    let (error, _) =
        submission_preview_error(vec![submission_repository_response(), list], &stacked);
    assert!(
        matches!(
            &error,
            Error::Stack {
                reason: StackRejection::StackSubmissionAmbiguousChangeRequest { branch_name }
            } if *branch_name == stacked.node_branch
        ),
        "{error:?}"
    );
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
fn uncertain_pull_request_write_stops_submission() {
    use gitvane_core::stack_submission::{
        ActionExecutionContext, ActionResult, BoundRepositories, BoundRepository,
        submission_run_action,
    };
    let stacked = stacked_fixture();
    let repo_path = stacked.fixture.path.to_str().unwrap().to_owned();
    let transport = SubmissionTransport::new(vec![
        submission_repository_response(),
        Err(providers::transport::TransportFault::new(
            providers::transport::diagnostics::ConnectionFailure::Timeout,
        )),
    ]);
    let (adapter, identity) = submission_adapter(Arc::clone(&transport));
    let action = create_action(&stacked.node_branch, &stacked.trunk_branch);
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
                    lfs_allowed: &[],
                    repo_path: &repo_path,
                    remote_name: "origin",
                    preview: &preview,
                    repositories: &repositories,
                    credentials: &NoSubmissionCredentials,
                    report_warning: &|_| {},
                    record_created_binding: &|_, _| panic!("uncertain write cannot bind"),
                    layer_title: &|branch| Ok(branch.to_string()),
                    draft: false,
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
        credential_reference: store::CredentialReference::parse(&reference).unwrap(),
        login: Some("tester".to_owned()),
        ..crate::common::github_cache_registration("1", "42", "group/project")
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

fn create_remote_commit(
    fixture: &common::Fixture,
    remote_ref: &str,
    parent_oid: git2::Oid,
    message: &str,
) -> git2::Oid {
    let parent = fixture.repo.find_commit(parent_oid).unwrap();
    let tree = parent.tree().unwrap();
    let signature = crate::common::signature();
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
        credential_reference: store::CredentialReference::parse(&reference).unwrap(),
        login: Some("fixture".to_owned()),
        ..crate::common::github_cache_registration("1", "42", REMOTE_CANDIDATE_FULL_PATH)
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
fn remote_only_candidate_lists_and_is_adopted_from_the_linked_remote() {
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

    let mirror_dir = tempfile::tempdir().unwrap();
    let mirror = git2::Repository::init_bare(mirror_dir.path()).unwrap();
    mirror
        .remote_anonymous(fixture.path.to_str().unwrap())
        .unwrap()
        .fetch(&["+refs/remotes/origin/*:refs/heads/*"], None, None)
        .unwrap();
    let configured_url =
        format!("https://{REMOTE_CANDIDATE_HOST}/{REMOTE_CANDIDATE_FULL_PATH}.git");
    let rewrite = format!("url.{}.insteadOf", mirror_dir.path().to_str().unwrap());
    fixture.repo.config().unwrap().set_str(&rewrite, &configured_url).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["stack", "adopt", "--branch", REMOTE_CANDIDATE_BRANCH_A])
        .args(["--branch", REMOTE_CANDIDATE_BRANCH_B, "--json", "--repo"])
        .arg(&fixture.path)
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir.path())
        .output()
        .unwrap();
    let adopted: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(0), "{adopted}");
    assert_success(&adopted, "stack.adopt", "adopt");
    let nodes = adopted["result"]["data"]["nodes"].as_array().unwrap();
    let names: Vec<&str> = nodes.iter().filter_map(|node| node["branchName"].as_str()).collect();
    for (branch, tip) in
        [(REMOTE_CANDIDATE_BRANCH_A, feature_a), (REMOTE_CANDIDATE_BRANCH_B, feature_b)]
    {
        assert!(names.contains(&branch), "{adopted}");
        assert_eq!(
            fixture.repo.refname_to_id(&format!("{LOCAL_BRANCH_REF_PREFIX}{branch}")).unwrap(),
            tip
        );
    }
}

#[test]
fn land_preview_says_that_it_moves_bases_and_merges_through_the_queue() {
    let preview = gitvane_core::stack_land::StackLandPreview {
        stack_id: shared_types::StackId::new("queued".to_owned()),
        repository_identity: "repository".to_owned(),
        remote_name: "origin".to_owned(),
        trunk_branch: "main".to_owned(),
        trunk_tip_oid: String::new(),
        store_revision: None,
        merge_queue: true,
        requests_bottom_to_top: Vec::new(),
    };
    let mut approval =
        gitvane_core::stack_land::StackLandApproval { preview, writes: Vec::new(), queued: None };
    let shown = |approval: &_| gitvane_cli::views::stack::land_preview(approval, None, "token");
    assert!(shown(&approval).contains("merge queue"));
    approval.preview.merge_queue = false;
    assert!(!shown(&approval).contains("merge queue"));
}
