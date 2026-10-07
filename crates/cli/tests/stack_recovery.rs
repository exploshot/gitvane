mod common;

use common::{assert_failure, assert_success};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_types::NewDroppedEntityChange;
use std::path::Path;
use std::process::Command;

const STACK_ID: &str = "recovery-stack";
const FEATURE_BRANCH: &str = "feature";
const DROPPED_TEXT: &str = "dropped body";
const DROPPED_OPERATION: &str = "dropped-operation";
const DROP_RECORDED_AT: i64 = 1_000;
const IMPORT_PR_NUMBER: u64 = 7;

fn invoke(data_dir: &Path, repository: &Path, arguments: &[&str]) -> (i32, Value) {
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

fn human(data_dir: &Path, repository: &Path, arguments: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .arg("--repo")
        .arg(repository)
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

struct StackFixture {
    repository: common::Fixture,
    data_dir: tempfile::TempDir,
    trunk: String,
    feature_tip: git2::Oid,
}

fn fixture() -> StackFixture {
    let repository = common::repository();
    let data_dir = tempfile::tempdir().unwrap();
    drop(store::open_app_sql_store(data_dir.path()).unwrap());
    let trunk = repository.repo.head().unwrap().shorthand().unwrap().to_owned();
    let parent = repository.repo.find_commit(repository.head).unwrap();
    let head_tree = parent.tree().unwrap();
    let blob = repository.repo.blob(b"feature\n").unwrap();
    let mut builder = repository.repo.treebuilder(Some(&head_tree)).unwrap();
    builder.insert("feature.txt", blob, 0o100644).unwrap();
    let tree = repository.repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let feature_tip = repository
        .repo
        .commit(Some("refs/heads/feature"), &signature, &signature, "feature", &tree, &[&parent])
        .unwrap();
    let identity = git_engine::repository_identity(repository.path.to_str().unwrap()).unwrap();
    let payload = json!({
        "id": STACK_ID,
        "repositoryIdentity": identity.to_str().unwrap(),
        "trunkBranch": trunk,
        "schemaVersion": shared_types::STACK_SCHEMA_VERSION,
        "provenance": {"kind": "native"},
        "nodes": [{"branchName": FEATURE_BRANCH, "tipOid": feature_tip.to_string(), "providerBinding": null}],
        "edges": [{"childBranch": FEATURE_BRANCH, "parentBranch": trunk,
            "forkOid": repository.head.to_string(), "primary": true}],
        "nativeChainOverrides": [],
    }).to_string();
    let (exit, result) =
        invoke(data_dir.path(), &repository.path, &["stack", "create", "--payload", &payload]);
    assert_eq!(exit, 0, "{result}");
    drop(tree);
    drop(builder);
    drop(head_tree);
    drop(parent);
    StackFixture { repository, data_dir, trunk, feature_tip }
}

#[test]
fn recovery_reads_return_typed_json_and_human_summaries() {
    let fixture = fixture();
    let data = fixture.data_dir.path();
    let repo = &fixture.repository.path;
    let commands: [(&[&str], &str); 7] = [
        (&["stack", "overlaps"], "overlaps"),
        (&["stack", "revision"], "revision"),
        (&["stack", "branches", STACK_ID], "branches"),
        (&["stack", "incomplete"], "incomplete"),
        (&["stack", "recoverable"], "recoverable"),
        (&["stack", "projection", STACK_ID], "projection"),
        (&["stack", "navigation", STACK_ID, FEATURE_BRANCH], "navigation"),
    ];
    assert_eq!(commands.len(), 7);
    for (arguments, operation) in commands {
        let (exit, reply) = invoke(data, repo, arguments);
        assert_eq!(exit, 0, "{arguments:?}: {reply}");
        assert_success(&reply, &format!("stack.{operation}"), operation);
        assert!(!human(data, repo, arguments).is_empty());
    }
    let (exit, revision) = invoke(data, repo, &["stack", "revision"]);
    assert_eq!(exit, 0);
    assert!(revision["result"]["data"].as_i64().unwrap() > 0);
    let (exit, overlaps) = invoke(data, repo, &["stack", "overlaps"]);
    assert_eq!(exit, 0);
    assert!(overlaps["result"]["data"]["generation"].is_string());
    assert_eq!(overlaps["result"]["data"]["overlaps"].as_array().unwrap().len(), 0);
    let (exit, branches) = invoke(data, repo, &["stack", "branches", STACK_ID]);
    assert_eq!(exit, 0);
    assert_eq!(branches["result"]["data"].as_array().unwrap().len(), 1);
    assert_eq!(branches["result"]["data"][0]["branchName"], FEATURE_BRANCH);
}

#[test]
fn dropped_changes_can_be_listed_and_reviewed() {
    let fixture = fixture();
    let data = fixture.data_dir.path();
    let repo = &fixture.repository.path;
    let identity = git_engine::repository_identity(repo.to_str().unwrap()).unwrap();
    let identity = identity.to_str().unwrap().to_owned();
    let store = store::open_app_sql_store(data).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let record = NewDroppedEntityChange {
        repository_identity: identity.clone(),
        stack_id: STACK_ID.to_owned(),
        operation_id: DROPPED_OPERATION.to_owned(),
        branch_name: FEATURE_BRANCH.to_owned(),
        entity_kind: "function_item".to_owned(),
        qualified_name: "module::example".to_owned(),
        file_path: "src/lib.rs".to_owned(),
        trunk_commit_oid: fixture.repository.head.to_string(),
        resolved_commit_oid: fixture.feature_tip.to_string(),
        content_sha256: format!("{:x}", Sha256::digest(DROPPED_TEXT.as_bytes())),
        dropped_text: DROPPED_TEXT.to_owned(),
        recorded_at_unix_ms: DROP_RECORDED_AT,
    };
    runtime.block_on(async {
        store.insert_dropped_entity_changes(vec![record]).await.unwrap();
        store
            .commit_dropped_entity_changes_for_operation(identity, DROPPED_OPERATION.to_owned())
            .await
            .unwrap();
    });
    drop(store);
    let (exit, listed) = invoke(data, repo, &["stack", "dropped", "list", STACK_ID]);
    assert_eq!(exit, 0, "{listed}");
    assert_success(&listed, "stack.dropped.list", "droppedList");
    let changes = listed["result"]["data"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    let id = changes[0]["id"].as_i64().unwrap().to_string();
    let (exit, reviewed) = invoke(data, repo, &["stack", "dropped", "reviewed", STACK_ID, &id]);
    assert_eq!(exit, 0, "{reviewed}");
    assert_success(&reviewed, "stack.dropped.reviewed", "droppedReviewed");
    assert_eq!(reviewed["result"]["data"], true);
    let (exit, updated) = invoke(data, repo, &["stack", "dropped", "list", STACK_ID]);
    assert_eq!(exit, 0);
    assert!(updated["result"]["data"][0]["reviewedAtUnixMs"].is_number());
}

#[test]
fn merge_detection_and_reparent_require_a_fresh_confirmation() {
    let fixture = fixture();
    let data = fixture.data_dir.path();
    let repo = &fixture.repository.path;
    let parent = fixture.repository.head.to_string();
    let feature = fixture.feature_tip.to_string();
    let (exit, detection) =
        invoke(data, repo, &["stack", "detect-merge", &feature, &parent, &parent]);
    assert_eq!(exit, 0, "{detection}");
    assert_success(&detection, "stack.detect-merge", "detectMerge");
    let edge = json!({
        "childBranch": FEATURE_BRANCH, "parentBranch": fixture.trunk,
        "forkOid": parent, "primary": true,
    })
    .to_string();
    let args = [
        "stack",
        "reparent",
        STACK_ID,
        "--edge",
        &edge,
        "--upstream-branch",
        &fixture.trunk,
        "--recorded-parent-tip-oid",
        &parent,
        "--fork-oid",
        &parent,
        "--upstream-tip-oid",
        &parent,
    ];
    let (exit, preview) = invoke(data, repo, &args);
    assert_eq!(exit, 0, "{preview}");
    assert_eq!(preview["result"]["operation"], "reparentPreview");
    let token = preview["result"]["data"]["confirmationToken"].as_str().unwrap();
    let (exit, current) = invoke(data, repo, &["stack", "show", STACK_ID]);
    assert_eq!(exit, 0, "{current}");
    let payload = current["result"]["data"].to_string();
    let (exit, updated) = invoke(data, repo, &["stack", "update", STACK_ID, "--payload", &payload]);
    assert_eq!(exit, 0, "{updated}");
    let (exit, rejected) = invoke(
        data,
        repo,
        &[
            "stack",
            "reparent",
            STACK_ID,
            "--edge",
            &edge,
            "--upstream-branch",
            &fixture.trunk,
            "--recorded-parent-tip-oid",
            &parent,
            "--fork-oid",
            &parent,
            "--upstream-tip-oid",
            &parent,
            "--confirm",
            token,
        ],
    );
    assert_ne!(exit, 0, "{rejected}");
    assert_failure(&rejected, "validation", "invalid_input");
}

#[test]
fn merged_upstream_can_be_confirmed_as_a_new_parent() {
    let fixture = fixture();
    let data = fixture.data_dir.path();
    let repo = &fixture.repository.path;
    let git = &fixture.repository.repo;
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let feature = git.find_commit(fixture.feature_tip).unwrap();
    let feature_tree = feature.tree().unwrap();
    let blob = git.blob(b"child\n").unwrap();
    let mut builder = git.treebuilder(Some(&feature_tree)).unwrap();
    builder.insert("child.txt", blob, 0o100644).unwrap();
    let child_tree = git.find_tree(builder.write().unwrap()).unwrap();
    let child_tip = git
        .commit(Some("refs/heads/child"), &signature, &signature, "child", &child_tree, &[&feature])
        .unwrap();
    let (exit, current) = invoke(data, repo, &["stack", "show", STACK_ID]);
    assert_eq!(exit, 0, "{current}");
    let mut payload = current["result"]["data"].clone();
    payload["nodes"].as_array_mut().unwrap().push(json!({
        "branchName": "child", "tipOid": child_tip.to_string(), "providerBinding": null,
    }));
    let child_edge = json!({
        "childBranch": "child", "parentBranch": FEATURE_BRANCH,
        "forkOid": fixture.feature_tip.to_string(), "primary": true,
    });
    payload["edges"].as_array_mut().unwrap().push(child_edge.clone());
    let payload = payload.to_string();
    let (exit, updated) = invoke(data, repo, &["stack", "update", STACK_ID, "--payload", &payload]);
    assert_eq!(exit, 0, "{updated}");
    let trunk = git.find_commit(fixture.repository.head).unwrap();
    let merged = git
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "merge feature",
            &feature_tree,
            &[&trunk, &feature],
        )
        .unwrap();
    let edge = child_edge.to_string();
    let parent_tip = fixture.feature_tip.to_string();
    let fork = fixture.repository.head.to_string();
    let upstream = merged.to_string();
    let args = [
        "stack",
        "reparent",
        STACK_ID,
        "--edge",
        &edge,
        "--upstream-branch",
        &fixture.trunk,
        "--recorded-parent-tip-oid",
        &parent_tip,
        "--fork-oid",
        &fork,
        "--upstream-tip-oid",
        &upstream,
    ];
    let (exit, preview) = invoke(data, repo, &args);
    assert_eq!(exit, 0, "{preview}");
    assert_eq!(preview["result"]["data"]["detection"]["kind"], "merged");
    let token = preview["result"]["data"]["confirmationToken"].as_str().unwrap();
    let (exit, reparented) = invoke(
        data,
        repo,
        &[
            "stack",
            "reparent",
            STACK_ID,
            "--edge",
            &edge,
            "--upstream-branch",
            &fixture.trunk,
            "--recorded-parent-tip-oid",
            &parent_tip,
            "--fork-oid",
            &fork,
            "--upstream-tip-oid",
            &upstream,
            "--confirm",
            token,
        ],
    );
    assert_eq!(exit, 0, "{reparented}");
    assert_success(&reparented, "stack.reparent", "reparent");
    let edges = reparented["result"]["data"]["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 2);
    assert!(
        edges
            .iter()
            .any(|edge| edge["childBranch"] == "child" && edge["parentBranch"] == fixture.trunk)
    );
}

#[test]
fn import_preview_confirmation_and_stale_snapshot_are_enforced() {
    let repository = common::repository();
    let data = tempfile::tempdir().unwrap();
    drop(store::open_app_sql_store(data.path()).unwrap());
    let trunk = repository.repo.head().unwrap().shorthand().unwrap().to_owned();
    let parent = repository.repo.find_commit(repository.head).unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    repository
        .repo
        .commit(Some("refs/heads/feature"), &signature, &signature, "feature", &tree, &[&parent])
        .unwrap();
    let metadata = repository.path.join(".git/gh-stack");
    let document = json!({"schemaVersion": 1, "repository": "octo/fixture", "stacks": [{
        "trunk": {"branch": trunk}, "branches": [{"branch": FEATURE_BRANCH,
            "pullRequest": {"number": IMPORT_PR_NUMBER,
                "url": "https://example.test/7", "merged": false}}],
    }]});
    std::fs::write(&metadata, serde_json::to_vec(&document).unwrap()).unwrap();
    let (exit, preview) =
        invoke(data.path(), &repository.path, &["stack", "import-preview", "gh-stack"]);
    assert_eq!(exit, 0, "{preview}");
    assert_success(&preview, "stack.import-preview", "importPreview");
    assert!(preview["result"]["data"]["preview"].is_object());
    let token = preview["result"]["data"]["confirmationToken"].as_str().unwrap();
    let (exit, imported) =
        invoke(data.path(), &repository.path, &["stack", "import", "--confirm", token]);
    assert_eq!(exit, 0, "{imported}");
    assert_success(&imported, "stack.import", "import");
    assert_eq!(imported["result"]["data"]["importedStacks"].as_array().unwrap().len(), 1);
    let issues = imported["result"]["data"]["verificationIssues"].as_array().unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["reason"], "noRemote");
    let (exit, stale) =
        invoke(data.path(), &repository.path, &["stack", "import", "--confirm", token]);
    assert_ne!(exit, 0, "{stale}");
    assert_failure(&stale, "stack", "refused");
}

#[test]
fn operation_recovery_and_backup_restore_use_the_same_journal() {
    let fixture = fixture();
    let data = fixture.data_dir.path();
    let repo = &fixture.repository.path;
    std::fs::write(repo.join(common::TRACKED), "advanced\n").unwrap();
    let mut index = fixture.repository.repo.index().unwrap();
    index.add_path(Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repository.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let parent = fixture.repository.repo.find_commit(fixture.repository.head).unwrap();
    fixture
        .repository
        .repo
        .commit(Some("HEAD"), &signature, &signature, "advance trunk", &tree, &[&parent])
        .unwrap();
    let (exit, restack) = invoke(data, repo, &["stack", "restack", STACK_ID]);
    assert_eq!(exit, 0, "{restack}");
    let operation_id = restack["result"]["data"]["id"].as_str().unwrap();
    let (exit, operation) = invoke(data, repo, &["stack", "operation", operation_id]);
    assert_eq!(exit, 0, "{operation}");
    assert_success(&operation, "stack.operation", "operation");
    let (exit, incomplete) = invoke(data, repo, &["stack", "incomplete"]);
    assert_eq!(exit, 0, "{incomplete}");
    assert_eq!(incomplete["result"]["data"].as_array().unwrap().len(), 0);
    let (exit, recoverable) = invoke(data, repo, &["stack", "recoverable"]);
    assert_eq!(exit, 0, "{recoverable}");
    assert!(recoverable["result"]["data"].is_array());
    let (exit, preview) = invoke(data, repo, &["stack", "restore-backup", operation_id]);
    assert_eq!(exit, 0, "{preview}");
    assert_eq!(preview["result"]["operation"], "restoreBackupPreview");
    let token = preview["result"]["data"]["confirmationToken"].as_str().unwrap();
    let (exit, restored) =
        invoke(data, repo, &["stack", "restore-backup", operation_id, "--confirm", token]);
    assert_eq!(exit, 0, "{restored}");
    assert_success(&restored, "stack.restore-backup", "restoreBackup");
    let (exit, replay) =
        invoke(data, repo, &["stack", "restore-backup", operation_id, "--confirm", token]);
    assert_ne!(exit, 0, "{replay}");
    let (exit, refresh) = invoke(data, repo, &["stack", "refresh-restore", operation_id]);
    assert_ne!(exit, 0, "{refresh}");
    assert_failure(&refresh, "stack", "refused");
}
