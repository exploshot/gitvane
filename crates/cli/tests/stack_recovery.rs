use super::common;
use super::common::{assert_failure, assert_success};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_types::{
    NewDroppedEntityChange, OverlapTruncated, OverlapUnavailable, OverlapUnavailableReason,
    WorktreeOverlapReport,
};
use std::path::Path;
use std::process::Command;

const STACK_ID: &str = "recovery-stack";
const FEATURE_BRANCH: &str = "feature";
const DROPPED_TEXT: &str = "dropped body";
const DROPPED_OPERATION: &str = "dropped-operation";
const DROP_RECORDED_AT: i64 = 1_000;
const IMPORT_PR_NUMBER: u64 = 7;
const LARGE_IMPORT_STACKS: usize = 700;
const PREVIOUS_TOKEN_MAX_BYTES: usize = 262_144;
const BOUNDED_IMPORT_TOKEN_BYTES: usize = 256;
const PROVIDER_CONNECTION_ID: &str = "github|https://api.github.com:443|1";
const MERGED_TRUNK_REFLOG: &str = "fixture merged feature into trunk";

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
    let store = store::open_app_sql_store(data_dir.path()).unwrap();
    common::close_gui_owner(&store, data_dir.path());
    drop(store);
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
fn branches_human_output_names_missing_refs_instead_of_zero_counts() {
    let missing_branch = fixture();
    missing_branch
        .repository
        .repo
        .find_branch(FEATURE_BRANCH, git2::BranchType::Local)
        .unwrap()
        .delete()
        .unwrap();
    let branch_text = human(
        missing_branch.data_dir.path(),
        &missing_branch.repository.path,
        &["stack", "branches", STACK_ID],
    );
    assert!(branch_text.contains("MissingBranch"));
    assert!(!branch_text.contains("feature  0"));
    let (exit, branch_json) = invoke(
        missing_branch.data_dir.path(),
        &missing_branch.repository.path,
        &["stack", "branches", STACK_ID],
    );
    assert_eq!(exit, 0, "{branch_json}");
    assert_eq!(branch_json["result"]["data"][0]["unavailable"], "missingBranch");

    let missing_parent = fixture();
    missing_parent.repository.repo.set_head("refs/heads/feature").unwrap();
    missing_parent
        .repository
        .repo
        .find_branch(&missing_parent.trunk, git2::BranchType::Local)
        .unwrap()
        .delete()
        .unwrap();
    let parent_text = human(
        missing_parent.data_dir.path(),
        &missing_parent.repository.path,
        &["stack", "branches", STACK_ID],
    );
    assert!(parent_text.contains("MissingParent"));
}

#[test]
fn overlap_human_output_names_unavailable_and_truncated_worktrees() {
    let report = WorktreeOverlapReport {
        generation: "fixture".to_owned(),
        overlaps: Vec::new(),
        unavailable: vec![OverlapUnavailable {
            owner: "missing-worktree".to_owned(),
            reason: OverlapUnavailableReason::Missing,
        }],
        truncated: vec![OverlapTruncated {
            owner: "large-worktree".to_owned(),
            files: true,
            paths: vec!["src/main.rs".to_owned()],
        }],
    };
    let rendered = gitvane_cli::views::stack::overlaps(&report);
    assert!(rendered.contains("Unavailable worktrees"));
    assert!(rendered.contains("missing-worktree"));
    assert!(rendered.contains("Missing"));
    assert!(rendered.contains("Truncated worktrees"));
    assert!(rendered.contains("large-worktree"));
    assert!(rendered.contains("src/main.rs"));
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
    runtime.block_on(store.close()).unwrap();
    #[cfg(unix)]
    assert!(common::gui_owner_lock_is_free(data));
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
    fixture
        .repository
        .repo
        .head()
        .unwrap()
        .set_target(fixture.feature_tip, MERGED_TRUNK_REFLOG)
        .unwrap();
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force();
    fixture.repository.repo.checkout_head(Some(&mut checkout)).unwrap();
    let merged_tip = fixture.feature_tip.to_string();
    let (exit, detection) =
        invoke(data, repo, &["stack", "detect-merge", &merged_tip, &parent, &merged_tip]);
    assert_eq!(exit, 0, "{detection}");
    assert_success(&detection, "stack.detect-merge", "detectMerge");
    assert_eq!(detection["result"]["data"]["kind"], "merged");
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
        &merged_tip,
        "--fork-oid",
        &parent,
        "--upstream-tip-oid",
        &merged_tip,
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
            &merged_tip,
            "--fork-oid",
            &parent,
            "--upstream-tip-oid",
            &merged_tip,
            "--confirm",
            token,
        ],
    );
    assert_ne!(exit, 0, "{rejected}");
    assert_failure(&rejected, "validation", "invalid_input");
}

#[test]
fn reparent_preview_refuses_missing_edge_and_upstream_before_issuing_token() {
    let fixture = fixture();
    let data = fixture.data_dir.path();
    let repo = &fixture.repository.path;
    let parent = fixture.repository.head.to_string();
    let missing_edge = json!({
        "childBranch": "missing", "parentBranch": fixture.trunk,
        "forkOid": parent, "primary": true,
    })
    .to_string();
    let (exit, rejected_edge) = invoke(
        data,
        repo,
        &[
            "stack",
            "reparent",
            STACK_ID,
            "--edge",
            &missing_edge,
            "--upstream-branch",
            &fixture.trunk,
            "--recorded-parent-tip-oid",
            &parent,
            "--fork-oid",
            &parent,
            "--upstream-tip-oid",
            &parent,
        ],
    );
    assert_ne!(exit, 0, "{rejected_edge}");
    assert_failure(&rejected_edge, "stack", "refused");
    assert!(rejected_edge["message"].as_str().unwrap().contains("edge"));

    let edge = json!({
        "childBranch": FEATURE_BRANCH, "parentBranch": fixture.trunk,
        "forkOid": parent, "primary": true,
    })
    .to_string();
    let (exit, rejected_upstream) = invoke(
        data,
        repo,
        &[
            "stack",
            "reparent",
            STACK_ID,
            "--edge",
            &edge,
            "--upstream-branch",
            "missing-upstream",
            "--recorded-parent-tip-oid",
            &parent,
            "--fork-oid",
            &parent,
            "--upstream-tip-oid",
            &parent,
        ],
    );
    assert_ne!(exit, 0, "{rejected_upstream}");
    assert_failure(&rejected_upstream, "stack", "refused");
    assert!(rejected_upstream["message"].as_str().unwrap().contains("existing branch"));
}

#[test]
fn reparent_preview_refuses_unmerged_parent_before_issuing_token() {
    let fixture = fixture();
    let data = fixture.data_dir.path();
    let repo = &fixture.repository.path;
    let parent = fixture.repository.repo.find_commit(fixture.repository.head).unwrap();
    fixture.repository.repo.branch("upstream", &parent, false).unwrap();
    let parent_tree = parent.tree().unwrap();
    let blob = fixture.repository.repo.blob(b"upstream is behind\n").unwrap();
    let mut builder = fixture.repository.repo.treebuilder(Some(&parent_tree)).unwrap();
    builder.insert("upstream-gap.txt", blob, 0o100644).unwrap();
    let tree = fixture.repository.repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let advanced = fixture
        .repository
        .repo
        .commit(Some("HEAD"), &signature, &signature, "advance trunk", &tree, &[&parent])
        .unwrap();
    let fork = fixture.repository.head.to_string();
    let parent_tip = advanced.to_string();
    let edge = json!({
        "childBranch": FEATURE_BRANCH, "parentBranch": fixture.trunk,
        "forkOid": fork, "primary": true,
    })
    .to_string();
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
            "upstream",
            "--recorded-parent-tip-oid",
            &parent_tip,
            "--fork-oid",
            &fork,
            "--upstream-tip-oid",
            &fork,
        ],
    );
    assert_ne!(exit, 0, "{rejected}");
    assert_failure(&rejected, "stack", "refused");
    assert!(rejected["message"].as_str().unwrap().contains("Merged detection"));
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
    let store = store::open_app_sql_store(data.path()).unwrap();
    common::close_gui_owner(&store, data.path());
    drop(store);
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
fn import_with_local_path_remote_keeps_unverified_stack() {
    let repository = common::repository();
    let data = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(data.path()).unwrap();
    common::close_gui_owner(&store, data.path());
    drop(store);
    repository.repo.remote("origin", "/local/fixture.git").unwrap();
    let trunk = repository.repo.head().unwrap().shorthand().unwrap().to_owned();
    let parent = repository.repo.find_commit(repository.head).unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    repository
        .repo
        .commit(Some("refs/heads/feature"), &signature, &signature, "feature", &tree, &[&parent])
        .unwrap();
    let document = json!({"schemaVersion": 1, "repository": "octo/fixture", "stacks": [{
        "trunk": {"branch": trunk}, "branches": [{"branch": FEATURE_BRANCH,
            "pullRequest": {"number": IMPORT_PR_NUMBER}}],
    }]});
    std::fs::write(repository.path.join(".git/gh-stack"), serde_json::to_vec(&document).unwrap())
        .unwrap();
    let (exit, preview) =
        invoke(data.path(), &repository.path, &["stack", "import-preview", "gh-stack"]);
    assert_eq!(exit, 0, "{preview}");
    let token = preview["result"]["data"]["confirmationToken"].as_str().unwrap();
    let (exit, imported) =
        invoke(data.path(), &repository.path, &["stack", "import", "--confirm", token]);
    assert_eq!(exit, 0, "{imported}");
    assert_success(&imported, "stack.import", "import");
    assert_eq!(imported["result"]["data"]["importedStacks"].as_array().unwrap().len(), 1);
    let issues = imported["result"]["data"]["verificationIssues"].as_array().unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["reason"], "unsupportedRemote");
}

fn provider_import_fixture(
    linked_account: bool,
    oauth: bool,
) -> (common::Fixture, tempfile::TempDir) {
    use shared_types::provider::{
        ProviderAccount, ProviderDeployment, ProviderKind, ProviderOAuthGrant,
        ProviderOAuthGrantRecord, ProviderProfile, ProviderTokenKind,
    };

    let repository = common::repository();
    repository.repo.remote("origin", "https://github.com/octo/fixture.git").unwrap();
    let parent = repository.repo.find_commit(repository.head).unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    repository
        .repo
        .commit(Some("refs/heads/feature"), &signature, &signature, "feature", &tree, &[&parent])
        .unwrap();
    let trunk = repository.repo.head().unwrap().shorthand().unwrap().to_owned();
    let document = json!({"schemaVersion": 1, "repository": "octo/fixture", "stacks": [{
        "trunk": {"branch": trunk}, "branches": [{"branch": FEATURE_BRANCH,
            "pullRequest": {"number": IMPORT_PR_NUMBER}}],
    }]});
    std::fs::write(repository.path.join(".git/gh-stack"), serde_json::to_vec(&document).unwrap())
        .unwrap();
    let data = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(data.path()).unwrap();
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: PROVIDER_CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "tester".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: if oauth {
            ProviderTokenKind::OAuth
        } else {
            ProviderTokenKind::PersonalAccess
        },
        proxy: None,
        trusted_root_pem: None,
        oauth: oauth.then(|| ProviderOAuthGrantRecord {
            grant: ProviderOAuthGrant::DeviceCode,
            client_id: "fixture-client".to_owned(),
            scopes: vec!["repo".to_owned()],
            expires_at: None,
            refreshable: true,
        }),
    };
    store::put_provider_profile(&sql, &profile).unwrap();
    if linked_account {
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
            display_name: "octo/fixture".to_owned(),
            full_path: "octo/fixture".to_owned(),
        };
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(sql.register_pull_request_cache(registration))
            .unwrap();
    }
    common::close_gui_owner(&sql, data.path());
    drop(sql);
    drop(tree);
    drop(parent);
    (repository, data)
}

fn assert_provider_unavailable_import(repository: &common::Fixture, data: &tempfile::TempDir) {
    let (exit, preview) =
        invoke(data.path(), &repository.path, &["stack", "import-preview", "gh-stack"]);
    assert_eq!(exit, 0, "{preview}");
    let token = preview["result"]["data"]["confirmationToken"].as_str().unwrap();
    let (exit, imported) =
        invoke(data.path(), &repository.path, &["stack", "import", "--confirm", token]);
    assert_eq!(exit, 0, "{imported}");
    assert_success(&imported, "stack.import", "import");
    assert_eq!(imported["result"]["data"]["importedStacks"].as_array().unwrap().len(), 1);
    let issues = imported["result"]["data"]["verificationIssues"].as_array().unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["reason"], "providerUnavailable");
}

#[test]
fn import_with_unlinked_connected_account_reports_provider_unavailable() {
    let (repository, data) = provider_import_fixture(false, false);
    assert_provider_unavailable_import(&repository, &data);
}

#[test]
fn import_with_linked_oauth_account_without_headless_token_reports_provider_unavailable() {
    let (repository, data) = provider_import_fixture(true, true);
    assert_provider_unavailable_import(&repository, &data);
}

#[test]
fn large_import_preview_has_bounded_token_and_can_be_confirmed() {
    let repository = common::repository();
    let data = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(data.path()).unwrap();
    common::close_gui_owner(&store, data.path());
    drop(store);
    let trunk = repository.repo.head().unwrap().shorthand().unwrap().to_owned();
    let commit = repository.repo.find_commit(repository.head).unwrap();
    let mut stacks = Vec::new();
    for index in 0..LARGE_IMPORT_STACKS {
        let branch = format!("feature-{index}");
        repository.repo.branch(&branch, &commit, false).unwrap();
        stacks.push(json!({
            "trunk": {"branch": trunk},
            "branches": [{"branch": branch}],
        }));
    }
    assert_eq!(stacks.len(), LARGE_IMPORT_STACKS);
    let document = json!({"schemaVersion": 1, "stacks": stacks});
    std::fs::write(repository.path.join(".git/gh-stack"), serde_json::to_vec(&document).unwrap())
        .unwrap();
    let (exit, preview) =
        invoke(data.path(), &repository.path, &["stack", "import-preview", "gh-stack"]);
    assert_eq!(exit, 0, "{preview}");
    let payload = &preview["result"]["data"]["preview"];
    assert_eq!(payload["stacks"].as_array().unwrap().len(), LARGE_IMPORT_STACKS);
    assert!(serde_json::to_vec(payload).unwrap().len() > PREVIOUS_TOKEN_MAX_BYTES);
    let token = preview["result"]["data"]["confirmationToken"].as_str().unwrap();
    assert!(token.len() < BOUNDED_IMPORT_TOKEN_BYTES);
    let (exit, imported) =
        invoke(data.path(), &repository.path, &["stack", "import", "--confirm", token]);
    assert_eq!(exit, 0, "{imported}");
    assert_eq!(
        imported["result"]["data"]["importedStacks"].as_array().unwrap().len(),
        LARGE_IMPORT_STACKS
    );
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
