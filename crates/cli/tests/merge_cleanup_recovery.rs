#![cfg(unix)]

use crate::common::{self, assert_success, create_contained_branch};
use git2::BranchType;
use serde_json::Value;
use shared_types::{MergeCleanupRecoveryOutcome, StagedPathStatus};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const STALE_POINTER: &str =
    "gitvane-merge-cleanup-journal-gitvane-merge-cleanup-48b2905503abdf737cbb1eeec3b8085e.json";
const INVALID_POINTER: &str = "{";
const RECOVERY_CODE: &str = "merge_cleanup_recovery";
const DATA_DIRECTORY: &str = "cleanup-data";
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const LANDED_BRANCH: &str = "landed-topic";
const SECOND_LANDED_BRANCH: &str = "landed-second";
const LAGGING_BRANCH: &str = "lagging-caller";
const REMOTE_BASE_REF: &str = "refs/remotes/origin/integration-base";
const AFFECTED_BRANCH: &str = "a-affected-topic";
const UNRELATED_BRANCH: &str = "z-unrelated-topic";
const JOURNAL_POINTER_PREFIX: &str = "gitvane-merge-cleanup-journal-";
const STAGING_INTENT_PREFIX: &str = "gitvane-merge-cleanup-intent-";
const STALE_CHECKOUT: &str = "stale-checkout";
const STAGED_CHECKOUT: &str = "checkout";
const JSON_DECODE_CHECK: &str = "cleanup record JSON decoding";
const UNSUPPORTED_JOURNAL_VERSION: u8 = u8::MAX;
const JOURNAL_VERSION_CHECK: &str = "record version matches the cleanup schema";
const VANISHED_BRANCH: &str = "vanished-quarantine";
const VANISHED_CHECKOUT: &str = "vanished-checkout";
const RECOVERY_DIRECTORY: &str = "recovery";
const FINDER_METADATA: &str = ".DS_Store";
const APPLEDOUBLE_METADATA: &str = "._notes";
const RECORDED_FINDER_BYTES: &[u8] = b"recorded finder metadata";
const REWRITTEN_FINDER_BYTES: &[u8] = b"finder rewrote this metadata file after the snapshot";
const SUBMODULE_BRANCH: &str = "submodule-topic";
const DIRTY_REASON: &str = "contains modified or untracked files";
const UNPUSHED_BRANCH: &str = "unpushed-work";
const SUBMODULE_PATH: &str = "vendor-sub";
const GIT_IDENTITY: [&str; 4] = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
const ALLOW_FILE_PROTOCOL: [&str; 2] = ["-c", "protocol.file.allow=always"];
const EXCLUDE_FILE: &str = "info/exclude";
const IGNORED_PATTERN: &[u8] = b"*.secret\n";
const IGNORED_FILE: &str = "token.secret";
const IGNORED_BYTES: &[u8] = b"ignored";
const SNAPSHOT_DIRECTORY: &str = "gitvane-merge-cleanup-Ab12Cd";
const ADMIN_COPY: &str = "admin";
const ADMIN_DIRECTORY: &str = "worktrees";
const DIVERGED_FILE: &str = "diverged";
const OPERATION_ACTIVE_TEXT: &str = "operation in progress";
const CLEANUP_PREFIX: &str = "gitvane-merge-cleanup-";
const FOREIGN_FILE: &str = "foreign-file";
const FOREIGN_BYTES: &[u8] = b"user data";
const RECOVERY_COMMAND_LABEL: &str = "Recovery command";
const COMPLETED_LABEL: &str = "Completed merge cleanup";
const ATTENTION_LABEL: &str = "Merge cleanup requires attention";
const SCRIPT_SHIM: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../git-engine/tests/fixtures/body-shim.sh");

fn run(fixture: &common::Fixture, repository: &Path, arguments: &[&str]) -> Output {
    let data_dir = fixture.temp.path().join(DATA_DIRECTORY);
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .unwrap();
    Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(repository)
        .args(arguments)
        .env("GITVANE_DATA_DIR", data_dir)
        .output()
        .unwrap()
}

fn json(fixture: &common::Fixture, repository: &Path, arguments: &[&str]) -> Value {
    let mut arguments = arguments.to_vec();
    arguments.push("--json");
    let output = run(fixture, repository, &arguments);
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn add_worktree(fixture: &common::Fixture, branch: &str) -> PathBuf {
    let path = fixture.temp.path().canonicalize().unwrap().join(branch);
    let result = json(
        fixture,
        &fixture.path,
        &["worktree", "add", path.to_str().unwrap(), "--branch", branch],
    );
    assert_success(&result, "worktree.add", "addWorktree");
    path
}

fn stale_pointer(fixture: &common::Fixture) -> PathBuf {
    create_contained_branch(fixture, STALE_CHECKOUT);
    let checkout = add_worktree(fixture, STALE_CHECKOUT);
    let staged = git_engine::stage_merge_cleanup_worktree_with(
        &fixture.repo,
        checkout.to_str().unwrap(),
        STALE_CHECKOUT,
        &format!("refs/heads/{STALE_CHECKOUT}"),
        |_, _| Ok(()),
    )
    .unwrap();
    let journal = git_engine::merge_cleanup_journal_path(staged.parent().unwrap()).unwrap();
    let pointer = fixture.repo.path().join(format!(
        "{JOURNAL_POINTER_PREFIX}{}",
        journal.file_name().unwrap().to_str().unwrap()
    ));
    let record: Value = serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    assert_eq!(record["checkout"], checkout.to_str().unwrap());
    assert_eq!(record["branch_ref"], format!("refs/heads/{STALE_CHECKOUT}"));
    assert!(staged.join(common::TRACKED).is_file());
    std::fs::write(&pointer, INVALID_POINTER).unwrap();
    pointer
}

fn assert_stale_checkout_reserved(fixture: &common::Fixture, pointer: &Path) {
    let registration = fixture.repo.find_worktree(STALE_CHECKOUT).unwrap();
    assert!(!registration.path().exists());
    let branch = fixture.repo.find_branch(STALE_CHECKOUT, BranchType::Local).unwrap();
    let suffix = pointer
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .strip_prefix(JOURNAL_POINTER_PREFIX)
        .unwrap();
    let intent = fixture.repo.path().join(format!("{STAGING_INTENT_PREFIX}{suffix}"));
    let record: Value = serde_json::from_slice(&std::fs::read(intent).unwrap()).unwrap();
    let staged = Path::new(record["staging"].as_str().unwrap()).join(STAGED_CHECKOUT);
    assert!(staged.join(common::TRACKED).is_file());
    let linked = git2::Repository::open(staged).unwrap();
    assert_eq!(linked.head().unwrap().target(), branch.get().target());
    assert_eq!(linked.head().unwrap().name().unwrap(), branch.get().name().unwrap());
}

fn unknown_scope_pointer(fixture: &common::Fixture) -> PathBuf {
    let path = fixture.repo.path().join(STALE_POINTER);
    let suffix = STALE_POINTER.strip_prefix(JOURNAL_POINTER_PREFIX).unwrap();
    let intent = fixture.repo.path().join(format!("{STAGING_INTENT_PREFIX}{suffix}"));
    assert!(!intent.exists());
    std::fs::write(&path, INVALID_POINTER).unwrap();
    let population = std::fs::read_dir(fixture.repo.path())
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_name() == STALE_POINTER)
        .count();
    assert!(population >= 1);
    path
}

fn assert_recovery_error(result: &Value, pointer: &Path, cause: &str) {
    let recoveries = result["cleanupRecovery"].as_array().unwrap();
    assert!(!recoveries.is_empty());
    let matching: Vec<_> = recoveries
        .iter()
        .filter(|recovery| recovery["path"] == pointer.to_str().unwrap())
        .collect();
    assert_eq!(matching.len(), 1);
    let recovery = matching[0];
    assert_eq!(recovery["status"], "requiresAttention");
    assert_eq!(recovery["errorCode"], RECOVERY_CODE);
    let detail = recovery["detail"].as_str().unwrap();
    assert!(detail.contains(pointer.to_str().unwrap()), "{detail}");
    assert!(detail.contains(cause), "{detail}");
    let repository = git2::Repository::open(pointer.parent().unwrap().parent().unwrap()).unwrap();
    let repository = repository.workdir().unwrap().to_str().unwrap();
    assert_eq!(
        recovery["recoveryCommand"],
        serde_json::json!(["gv", "--repo", repository, "worktree", "prune"])
    );
}

fn assert_recovery(result: &Value, pointer: &Path) {
    assert_recovery_error(result, pointer, JSON_DECODE_CHECK);
    assert!(result["cleanupRecovery"][0]["detail"].as_str().unwrap().contains("EOF while parsing"));
    assert_eq!(std::fs::read_to_string(pointer).unwrap(), INVALID_POINTER);
}

fn assert_human_recovery_without_command(output: Output, pointer: &Path) {
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains(pointer.to_str().unwrap()), "{text}");
    assert!(text.contains(RECOVERY_CODE), "{text}");
    assert!(text.contains(JSON_DECODE_CHECK), "{text}");
    assert!(!text.contains(RECOVERY_COMMAND_LABEL), "{text}");
}

fn assert_human_recovery(output: Output, pointer: &Path) {
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("Merge cleanup requires attention"), "{text}");
    assert!(text.contains(pointer.to_str().unwrap()), "{text}");
    assert!(text.contains(RECOVERY_CODE), "{text}");
    assert!(text.contains("EOF while parsing"), "{text}");
    assert!(text.contains(JSON_DECODE_CHECK), "{text}");
    let repository = git2::Repository::open(pointer.parent().unwrap().parent().unwrap()).unwrap();
    let repository = repository.workdir().unwrap().to_str().unwrap();
    assert!(
        text.contains(&format!(
            "Recovery command: 'gv' '--repo' '{repository}' 'worktree' 'prune'"
        )),
        "{text}"
    );
}

#[test]
fn worktree_remove_reports_stale_cleanup_without_blocking_either_removal_mode() {
    let mut removed = 0;
    for with_branch in [false, true] {
        let fixture = common::repository();
        create_contained_branch(&fixture, LANDED_BRANCH);
        let worktree = add_worktree(&fixture, LANDED_BRANCH);
        let pointer = stale_pointer(&fixture);
        let population = fixture.repo.worktrees().unwrap().len();
        assert!(population >= 1);
        let mut arguments = vec!["worktree", "remove", worktree.to_str().unwrap()];
        if with_branch {
            arguments.push("--with-branch");
        }
        let reply = json(&fixture, &fixture.path, &arguments);
        let operation = if with_branch { "removeWorktreeWithBranch" } else { "removeWorktree" };
        assert_success(&reply, "worktree.remove", operation);
        assert_recovery(&reply["result"]["data"], &pointer);
        assert!(!worktree.exists());
        assert_eq!(fixture.repo.worktrees().unwrap().len(), population - 1);
        assert_eq!(
            fixture.repo.find_branch(LANDED_BRANCH, BranchType::Local).is_ok(),
            !with_branch
        );
        assert_stale_checkout_reserved(&fixture, &pointer);
        removed += 1;
    }
    assert_eq!(removed, 2);
}

#[test]
fn worktree_remove_human_output_preserves_stale_cleanup_retry_command() {
    let fixture = common::repository();
    create_contained_branch(&fixture, LANDED_BRANCH);
    let worktree = add_worktree(&fixture, LANDED_BRANCH);
    let pointer = stale_pointer(&fixture);
    let population = fixture.repo.worktrees().unwrap().len();
    assert!(population >= 1);
    let output = run(
        &fixture,
        &fixture.path,
        &["worktree", "remove", worktree.to_str().unwrap(), "--with-branch"],
    );
    assert_human_recovery(output, &pointer);
    assert!(!worktree.exists());
    assert_eq!(fixture.repo.worktrees().unwrap().len(), population - 1);
    assert_stale_checkout_reserved(&fixture, &pointer);
}

#[test]
fn branch_hygiene_cleanup_deduplicates_stale_outcomes_and_removes_unrelated_worktrees() {
    let fixture = common::repository();
    let branches = [LANDED_BRANCH, SECOND_LANDED_BRANCH];
    for branch in branches {
        create_contained_branch(&fixture, branch);
        add_worktree(&fixture, branch);
    }
    let pointer = stale_pointer(&fixture);
    let worktree_population = fixture.repo.worktrees().unwrap().len();
    assert!(worktree_population >= 3);
    let unrelated_population = worktree_population - 1;
    assert!(unrelated_population >= 2);
    let reply =
        json(&fixture, &fixture.path, &["branch", "hygiene", "--cleanup", "--fresh-grace", "0s"]);
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "branch.hygiene");
    let result = &reply["result"];
    assert_recovery(result, &pointer);
    let removed = result["removed"].as_array().unwrap();
    assert!(removed.len() >= unrelated_population);
    assert_eq!(removed.len(), unrelated_population * 2);
    for branch in branches {
        assert!(
            removed
                .iter()
                .any(|change| change["kind"] == "branch" && change["branchName"] == branch)
        );
        assert!(fixture.repo.find_branch(branch, BranchType::Local).is_err());
    }
    assert_eq!(fixture.repo.worktrees().unwrap().len(), worktree_population - unrelated_population);
    let skipped = result["skipped"].as_array().unwrap();
    assert!(!skipped.is_empty());
    let reserved = skipped.iter().find(|skip| skip["branchName"] == STALE_CHECKOUT).unwrap();
    assert_eq!(reserved["code"], "refused");
    assert_stale_checkout_reserved(&fixture, &pointer);
}

#[test]
fn branch_hygiene_cleanup_human_output_preserves_stale_cleanup_retry_command() {
    let fixture = common::repository();
    create_contained_branch(&fixture, LANDED_BRANCH);
    let worktree = add_worktree(&fixture, LANDED_BRANCH);
    let pointer = stale_pointer(&fixture);
    let population = fixture.repo.worktrees().unwrap().len();
    assert!(population >= 1);
    let output =
        run(&fixture, &fixture.path, &["branch", "hygiene", "--cleanup", "--fresh-grace", "0s"]);
    assert_human_recovery(output, &pointer);
    assert!(!worktree.exists());
    assert_eq!(fixture.repo.worktrees().unwrap().len(), population - 1);
    assert_stale_checkout_reserved(&fixture, &pointer);
}

#[test]
fn worktree_prune_surfaces_stale_cleanup_as_an_independent_outcome() {
    let fixture = common::repository();
    let pointer = stale_pointer(&fixture);
    let reply = json(&fixture, &fixture.path, &["worktree", "prune"]);
    assert_success(&reply, "worktree.prune", "pruneWorktrees");
    assert_recovery(&reply["result"]["data"], &pointer);
    assert_human_recovery_without_command(
        run(&fixture, &fixture.path, &["worktree", "prune"]),
        &pointer,
    );
    assert_stale_checkout_reserved(&fixture, &pointer);
}

#[test]
fn worktree_remove_with_branch_accepts_a_remote_branch_from_lagging_checkout() {
    let fixture = common::repository();
    let initial = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(LAGGING_BRANCH, &initial, false).unwrap();
    let lagging = add_worktree(&fixture, LAGGING_BRANCH);
    create_contained_branch(&fixture, LANDED_BRANCH);
    let integrated = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.reference(REMOTE_BASE_REF, integrated.id(), false, "remote base").unwrap();
    let worktree = add_worktree(&fixture, LANDED_BRANCH);
    let population = fixture.repo.worktrees().unwrap().len();
    assert!(population >= 2);
    let branch_tip =
        fixture.repo.find_branch(LANDED_BRANCH, BranchType::Local).unwrap().get().target().unwrap();
    assert!(!fixture.repo.graph_descendant_of(fixture.head, branch_tip).unwrap());
    assert!(fixture.repo.graph_descendant_of(integrated.id(), branch_tip).unwrap());
    let reply = json(
        &fixture,
        &lagging,
        &["worktree", "remove", worktree.to_str().unwrap(), "--with-branch"],
    );
    assert_success(&reply, "worktree.remove", "removeWorktreeWithBranch");
    assert!(!worktree.exists());
    assert!(lagging.exists());
    assert!(fixture.repo.find_branch(LANDED_BRANCH, BranchType::Local).is_err());
    assert_eq!(fixture.repo.worktrees().unwrap().len(), population - 1);
}

#[test]
fn recovery_output_sanitizes_details_and_quotes_command_arguments() {
    let pointer = PathBuf::from("/tmp/pointer\nforged");
    let outcomes = vec![MergeCleanupRecoveryOutcome {
        path: pointer.to_str().unwrap().to_owned(),
        status: StagedPathStatus::RequiresAttention,
        error_code: Some(RECOVERY_CODE.to_owned()),
        detail: Some("cause\nforged".to_owned()),
        recovery_command: vec![
            "gv".to_owned(),
            "--repo".to_owned(),
            "/tmp/repo's checkout".to_owned(),
            "worktree".to_owned(),
            "prune".to_owned(),
        ],
    }];
    let text = gitvane_cli::views::merge_cleanup_recovery(&outcomes);
    let rendered_population = text.lines().count();
    assert!(rendered_population >= 2);
    assert_eq!(rendered_population, outcomes.len() * 2);
    assert!(text.contains("/tmp/pointer\\nforged"));
    assert!(text.contains("cause\\nforged"));
    assert!(text.contains("'/tmp/repo'\"'\"'s checkout'"));
}

fn hygiene_cleanup_skips_affected_first_candidate(corrupt_pointer: bool, detached: bool) {
    let fixture = common::repository();
    create_contained_branch(&fixture, AFFECTED_BRANCH);
    let affected = add_worktree(&fixture, AFFECTED_BRANCH);
    create_contained_branch(&fixture, UNRELATED_BRANCH);
    let unrelated = add_worktree(&fixture, UNRELATED_BRANCH);
    create_contained_branch(&fixture, SECOND_LANDED_BRANCH);
    let base = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.branch(STALE_CHECKOUT, &base, false).unwrap();
    let missing = add_worktree(&fixture, STALE_CHECKOUT);
    std::fs::remove_dir_all(&missing).unwrap();
    let worktree_population = fixture.repo.worktrees().unwrap().len();
    assert!(worktree_population >= 3);
    let report = json(&fixture, &fixture.path, &["branch", "hygiene"]);
    let entries = report["result"]["entries"].as_array().unwrap();
    assert!(entries.len() >= worktree_population);
    let affected_position =
        entries.iter().position(|entry| entry["branchName"] == AFFECTED_BRANCH).unwrap();
    let unrelated_position =
        entries.iter().position(|entry| entry["branchName"] == UNRELATED_BRANCH).unwrap();
    let stale = entries.iter().find(|entry| entry["branchName"] == STALE_CHECKOUT).unwrap();
    assert_eq!(stale["verdict"]["kind"], "fresh");
    assert_eq!(entries[affected_position]["verdict"]["kind"], "landed");
    assert_eq!(entries[unrelated_position]["verdict"]["kind"], "landed");
    assert!(entries.iter().any(|entry| {
        entry["branchName"] == SECOND_LANDED_BRANCH && entry["verdict"]["kind"] == "landed"
    }));
    assert!(affected_position < unrelated_position);
    let tracked_content = std::fs::read(affected.join(common::TRACKED)).unwrap();
    let staged = git_engine::stage_merge_cleanup_worktree_with(
        &fixture.repo,
        affected.to_str().unwrap(),
        AFFECTED_BRANCH,
        &format!("refs/heads/{AFFECTED_BRANCH}"),
        |_, _| Ok(()),
    )
    .unwrap();
    let staging = staged.parent().unwrap();
    let journal = git_engine::merge_cleanup_journal_path(staging).unwrap();
    let pointer = fixture.repo.path().join(format!(
        "{JOURNAL_POINTER_PREFIX}{}",
        journal.file_name().unwrap().to_str().unwrap()
    ));
    assert!(pointer.is_file());
    std::fs::rename(&staged, &affected).unwrap();
    if detached {
        let linked = git2::Repository::open(&affected).unwrap();
        let tip = linked.head().unwrap().peel_to_commit().unwrap().id();
        linked.set_head_detached(tip).unwrap();
    }
    let mut record: Value = serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    assert_eq!(record["checkout"], affected.to_str().unwrap());
    assert_eq!(record["branch_ref"], format!("refs/heads/{AFFECTED_BRANCH}"));
    let (expected_check, failure_path) = if corrupt_pointer {
        std::fs::write(&pointer, INVALID_POINTER).unwrap();
        (JSON_DECODE_CHECK, &pointer)
    } else {
        record["version"] = Value::from(UNSUPPORTED_JOURNAL_VERSION);
        std::fs::write(&journal, serde_json::to_vec(&record).unwrap()).unwrap();
        (JOURNAL_VERSION_CHECK, &journal)
    };
    let journal_bytes = std::fs::read(&journal).unwrap();
    let pointer_bytes = std::fs::read(&pointer).unwrap();

    let reply =
        json(&fixture, &fixture.path, &["branch", "hygiene", "--cleanup", "--fresh-grace", "0s"]);

    assert_eq!(reply["status"], "success");
    let result = &reply["result"];
    assert_recovery_error(result, &pointer, expected_check);
    let skipped = result["skipped"].as_array().unwrap();
    assert!(!skipped.is_empty());
    let affected_skip = skipped.iter().find(|skip| skip["branchName"] == AFFECTED_BRANCH).unwrap();
    assert_eq!(affected_skip["code"], "refused");
    assert!(affected_skip["reason"].as_str().unwrap().contains(failure_path.to_str().unwrap()));
    let removed = result["removed"].as_array().unwrap();
    assert!(!removed.is_empty());
    assert_eq!(removed.len(), 3);
    assert!(
        removed.iter().any(|change| {
            change["kind"] == "branch" && change["branchName"] == UNRELATED_BRANCH
        })
    );
    assert!(removed.iter().any(|change| {
        change["kind"] == "worktree" && change["worktreePath"] == unrelated.to_str().unwrap()
    }));
    assert!(removed.iter().any(|change| {
        change["kind"] == "branch" && change["branchName"] == SECOND_LANDED_BRANCH
    }));
    assert_eq!(std::fs::read(affected.join(common::TRACKED)).unwrap(), tracked_content);
    assert_eq!(std::fs::read(&journal).unwrap(), journal_bytes);
    assert_eq!(std::fs::read(&pointer).unwrap(), pointer_bytes);
    assert!(pointer.is_file());
    assert!(fixture.repo.find_branch(AFFECTED_BRANCH, BranchType::Local).is_ok());
    assert!(fixture.repo.find_branch(UNRELATED_BRANCH, BranchType::Local).is_err());
    assert!(fixture.repo.find_branch(SECOND_LANDED_BRANCH, BranchType::Local).is_err());
    assert!(fixture.repo.find_branch(STALE_CHECKOUT, BranchType::Local).is_ok());
    assert!(!unrelated.exists());
    assert_eq!(fixture.repo.worktrees().unwrap().len(), worktree_population - 1);
    assert!(fixture.repo.find_worktree(STALE_CHECKOUT).is_ok());
}

#[test]
fn branch_hygiene_cleanup_skips_affected_first_candidate_and_removes_unrelated_candidate() {
    hygiene_cleanup_skips_affected_first_candidate(false, false);
}

#[test]
fn branch_hygiene_cleanup_protects_corrupt_pointer_checkout_and_removes_unrelated_candidate() {
    hygiene_cleanup_skips_affected_first_candidate(true, false);
}

#[test]
fn branch_hygiene_cleanup_removes_unrelated_branch_only_candidate_with_detached_pending_cleanup() {
    hygiene_cleanup_skips_affected_first_candidate(false, true);
}

#[test]
fn unknown_cleanup_scope_reports_recovery_and_allows_both_worktree_removal_modes() {
    let mut removed = 0;
    for with_branch in [false, true] {
        let fixture = common::repository();
        create_contained_branch(&fixture, LANDED_BRANCH);
        let worktree = add_worktree(&fixture, LANDED_BRANCH);
        create_contained_branch(&fixture, STALE_CHECKOUT);
        let missing = add_worktree(&fixture, STALE_CHECKOUT);
        std::fs::remove_dir_all(&missing).unwrap();
        let pointer = unknown_scope_pointer(&fixture);
        let registrations = fixture.repo.worktrees().unwrap().len();
        assert!(registrations >= 2);
        let mut arguments = vec!["worktree", "remove", worktree.to_str().unwrap()];
        if with_branch {
            arguments.push("--with-branch");
        }
        let reply = json(&fixture, &fixture.path, &arguments);
        let operation = if with_branch { "removeWorktreeWithBranch" } else { "removeWorktree" };
        assert_success(&reply, "worktree.remove", operation);
        assert_recovery(&reply["result"]["data"], &pointer);
        assert!(!worktree.exists());
        assert_eq!(fixture.repo.worktrees().unwrap().len(), registrations - 1);
        assert_eq!(
            fixture.repo.find_branch(LANDED_BRANCH, BranchType::Local).is_ok(),
            !with_branch
        );
        assert!(fixture.repo.find_worktree(STALE_CHECKOUT).is_ok());
        assert!(fixture.repo.find_branch(STALE_CHECKOUT, BranchType::Local).is_ok());
        removed += 1;
    }
    assert_eq!(removed, 2);
}

#[test]
fn unknown_cleanup_scope_reports_recovery_and_reserves_unbound_branch_only_candidate() {
    const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
    let fixture = common::repository();
    create_contained_branch(&fixture, LANDED_BRANCH);
    let worktree = add_worktree(&fixture, LANDED_BRANCH);
    create_contained_branch(&fixture, SECOND_LANDED_BRANCH);
    create_contained_branch(&fixture, STALE_CHECKOUT);
    let missing = add_worktree(&fixture, STALE_CHECKOUT);
    std::fs::remove_dir_all(&missing).unwrap();
    let pointer = unknown_scope_pointer(&fixture);
    let registrations = fixture.repo.worktrees().unwrap().len();
    assert!(registrations >= 2);
    let branches = [LANDED_BRANCH, SECOND_LANDED_BRANCH];
    let report = json(&fixture, &fixture.path, &["branch", "hygiene"]);
    let base_ref = report["result"]["baseRefName"].as_str().unwrap();
    let base_branch = base_ref.strip_prefix(LOCAL_BRANCH_REF_PREFIX).unwrap();
    let base_tip = fixture.repo.find_reference(base_ref).unwrap().target().unwrap();
    assert_eq!(fixture.repo.head().unwrap().name().unwrap(), base_ref);
    assert_eq!(report["result"]["baseTipOid"], base_tip.to_string());
    let candidates = report["result"]["entries"].as_array().unwrap();
    assert!(candidates.len() >= 2);
    for branch in branches {
        assert!(candidates.iter().any(|candidate| candidate["branchName"] == branch));
    }

    let reply =
        json(&fixture, &fixture.path, &["branch", "hygiene", "--cleanup", "--fresh-grace", "0s"]);

    assert_eq!(reply["status"], "success");
    let result = &reply["result"];
    assert_recovery(result, &pointer);
    let removed = result["removed"].as_array().unwrap();
    assert_eq!(removed.len(), 2);
    assert!(
        removed
            .iter()
            .any(|change| { change["kind"] == "branch" && change["branchName"] == LANDED_BRANCH })
    );
    assert!(removed.iter().any(|change| {
        change["kind"] == "worktree" && change["worktreePath"] == worktree.to_str().unwrap()
    }));
    assert!(fixture.repo.find_branch(LANDED_BRANCH, BranchType::Local).is_err());
    assert!(fixture.repo.find_branch(SECOND_LANDED_BRANCH, BranchType::Local).is_ok());
    let skipped = result["skipped"].as_array().unwrap();
    assert!(skipped.len() >= 3);
    assert!(skipped.iter().any(|skip| {
        skip["branchName"] == base_branch
            && skip["code"] == "base"
            && skip["reason"] == "base"
            && skip["skipReason"] == "base"
    }));
    assert!(skipped.iter().any(|skip| skip["branchName"] == STALE_CHECKOUT));
    assert!(
        skipped.iter().any(|skip| {
            skip["branchName"] == SECOND_LANDED_BRANCH && skip["code"] == "refused"
        })
    );
    assert!(!skipped.iter().any(|skip| skip["branchName"] == LANDED_BRANCH), "{reply}");
    assert_eq!(result["report"]["baseRefName"], base_ref);
    assert_eq!(result["report"]["baseTipOid"], base_tip.to_string());
    assert_eq!(fixture.repo.find_reference(base_ref).unwrap().target(), Some(base_tip));
    assert_eq!(fixture.repo.head().unwrap().name().unwrap(), base_ref);
    assert!(fixture.path.join(common::TRACKED).is_file());
    assert!(!worktree.exists());
    assert_eq!(fixture.repo.worktrees().unwrap().len(), registrations - 1);
    assert!(fixture.repo.find_worktree(STALE_CHECKOUT).is_ok());
    assert!(fixture.repo.find_branch(STALE_CHECKOUT, BranchType::Local).is_ok());
}

struct VanishedQuarantine {
    staging: PathBuf,
    recovery: PathBuf,
    journal: PathBuf,
}

fn vanished_quarantine(fixture: &common::Fixture) -> VanishedQuarantine {
    use git_engine::staged_directory_removal::{SnapshotEntry, SnapshotKind, SnapshotRemovalPhase};

    let checkout = fixture.temp.path().join(VANISHED_CHECKOUT);
    std::fs::create_dir(&checkout).unwrap();
    std::fs::write(checkout.join(common::TRACKED), b"tracked").unwrap();
    std::fs::write(checkout.join(FINDER_METADATA), RECORDED_FINDER_BYTES).unwrap();
    let staged = git_engine::stage_merge_cleanup_worktree_with(
        &fixture.repo,
        checkout.to_str().unwrap(),
        VANISHED_BRANCH,
        &format!("refs/heads/{VANISHED_BRANCH}"),
        |_, _| Ok(()),
    )
    .unwrap();
    let staging = staged.parent().unwrap().to_path_buf();
    let recovery = staging.join(RECOVERY_DIRECTORY);
    std::fs::rename(&staged, &recovery).unwrap();
    let mut entries = vec![
        SnapshotEntry::new(common::TRACKED.into(), SnapshotKind::File),
        SnapshotEntry::new(FINDER_METADATA.into(), SnapshotKind::File),
    ];
    for entry in &mut entries {
        entry.record(&recovery).unwrap();
    }
    let journal = git_engine::merge_cleanup_journal_path(&staging).unwrap();
    let mut quarantine = None;
    let interrupted =
        git_engine::remove_merge_cleanup_snapshot_with(&recovery, None, &entries, |phase, path| {
            if matches!(phase, SnapshotRemovalPhase::Recorded) {
                quarantine = Some(path.to_path_buf());
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });
    assert!(interrupted.is_err());
    std::fs::remove_dir(quarantine.unwrap()).unwrap();
    std::fs::write(recovery.join(FINDER_METADATA), REWRITTEN_FINDER_BYTES).unwrap();
    std::fs::write(staging.join(FINDER_METADATA), REWRITTEN_FINDER_BYTES).unwrap();
    assert!(journal.is_file());
    VanishedQuarantine { staging, recovery, journal }
}

#[test]
fn worktree_prune_completes_recovery_of_an_already_removed_quarantine() {
    let fixture = common::repository();
    let stale = vanished_quarantine(&fixture);
    let output = run(&fixture, &fixture.path, &["worktree", "prune"]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains(COMPLETED_LABEL), "{text}");
    assert!(!text.contains(RECOVERY_COMMAND_LABEL), "{text}");
    assert!(!text.contains(ATTENTION_LABEL), "{text}");
    assert!(!stale.journal.exists());
    assert!(!stale.recovery.exists());
    assert!(!stale.staging.exists());
    let second = run(&fixture, &fixture.path, &["worktree", "prune"]);
    assert!(second.status.success(), "{second:?}");
    let second_text = String::from_utf8(second.stdout).unwrap();
    assert!(!second_text.contains(COMPLETED_LABEL), "{second_text}");
    assert!(!second_text.contains(ATTENTION_LABEL), "{second_text}");
}

#[test]
fn worktree_prune_blocked_recovery_names_the_entry_without_repeating_itself() {
    let fixture = common::repository();
    let stale = vanished_quarantine(&fixture);
    let foreign = stale.recovery.join(FOREIGN_FILE);
    std::fs::write(&foreign, FOREIGN_BYTES).unwrap();
    let output = run(&fixture, &fixture.path, &["worktree", "prune"]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains(ATTENTION_LABEL), "{text}");
    assert!(text.contains(foreign.to_str().unwrap()), "{text}");
    assert!(!text.contains(RECOVERY_COMMAND_LABEL), "{text}");
    assert_eq!(std::fs::read(&foreign).unwrap(), FOREIGN_BYTES);
    assert!(stale.journal.is_file());
    let pending = json(&fixture, &fixture.path, &["worktree", "prune"]);
    let outcomes = pending["result"]["data"]["cleanupRecovery"].as_array().unwrap();
    assert_eq!(outcomes.len(), 1, "{pending}");
    assert_eq!(
        outcomes[0]["recoveryCommand"],
        serde_json::json!(["gv", "--repo", fixture.repo.workdir().unwrap(), "worktree", "prune"])
    );
    std::fs::remove_file(&foreign).unwrap();
    let retried = run(&fixture, &fixture.path, &["worktree", "prune"]);
    assert!(retried.status.success(), "{retried:?}");
    let text = String::from_utf8(retried.stdout).unwrap();
    assert!(text.contains(COMPLETED_LABEL), "{text}");
    assert!(!text.contains(ATTENTION_LABEL), "{text}");
    assert!(!stale.journal.exists());
}

fn git_in(directory: &Path, arguments: &[&str]) {
    let output = Command::new("git")
        .args(ALLOW_FILE_PROTOCOL)
        .args(GIT_IDENTITY)
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

fn submodule_worktree(fixture: &common::Fixture) -> PathBuf {
    let remote = common::repository();
    git_in(&fixture.path, &["submodule", "add", remote.path.to_str().unwrap(), SUBMODULE_PATH]);
    git_in(&fixture.path, &["commit", "-m", "record submodule"]);
    create_contained_branch(fixture, SUBMODULE_BRANCH);
    let worktree = add_worktree(fixture, SUBMODULE_BRANCH);
    git_in(&worktree, &["submodule", "update", "--init"]);
    let gitfile = std::fs::read_to_string(worktree.join(SUBMODULE_PATH).join(".git")).unwrap();
    assert!(gitfile.starts_with("gitdir: ../"), "{gitfile}");
    worktree
}

fn hygiene_cleanup(fixture: &common::Fixture) -> Value {
    json(fixture, &fixture.path, &["branch", "hygiene", "--cleanup", "--fresh-grace", "0s"])
}

#[test]
fn branch_hygiene_cleanup_removes_a_worktree_with_a_relative_submodule_gitdir() {
    let fixture = common::repository();
    let worktree = submodule_worktree(&fixture);
    let population = fixture.repo.worktrees().unwrap().len();
    assert!(population >= 1);
    let reply = hygiene_cleanup(&fixture);
    assert_eq!(reply["status"], "success");
    assert!(reply["result"]["failures"].as_array().is_none_or(Vec::is_empty), "{reply}");
    assert!(!worktree.exists());
    assert!(fixture.repo.find_branch(SUBMODULE_BRANCH, BranchType::Local).is_err());
    assert_eq!(fixture.repo.worktrees().unwrap().len(), population - 1);
}

#[test]
fn branch_hygiene_cleanup_keeps_a_worktree_whose_submodule_holds_an_unpushed_branch() {
    let fixture = common::repository();
    let worktree = submodule_worktree(&fixture);
    let submodule = worktree.join(SUBMODULE_PATH);
    git_in(&submodule, &["switch", "-c", UNPUSHED_BRANCH]);
    git_in(&submodule, &["commit", "--allow-empty", "-m", "unpushed"]);
    git_in(&submodule, &["switch", "--detach", "HEAD~1"]);
    let population = fixture.repo.worktrees().unwrap().len();
    let reply = hygiene_cleanup(&fixture);
    let refused: Vec<_> = reply["result"]["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|skip| skip["branchName"] == SUBMODULE_BRANCH)
        .collect();
    assert_eq!(refused.len(), 1, "{reply}");
    assert_eq!(refused[0]["code"], "refused", "{reply}");
    assert!(refused[0]["reason"].as_str().unwrap().contains(DIRTY_REASON), "{reply}");
    assert!(worktree.exists());
    assert!(fixture.repo.find_branch(SUBMODULE_BRANCH, BranchType::Local).is_ok());
    assert_eq!(fixture.repo.worktrees().unwrap().len(), population);
}

#[test]
fn unrelated_vanished_cleanup_record_does_not_block_landed_branch_removal() {
    let fixture = common::repository();
    let stale = vanished_quarantine(&fixture);
    create_contained_branch(&fixture, LANDED_BRANCH);
    let worktree = add_worktree(&fixture, LANDED_BRANCH);
    assert!(stale.journal.is_file());
    let reply = hygiene_cleanup(&fixture);
    assert_eq!(reply["status"], "success");
    let failures = reply["result"]["failures"].as_array().map_or(0, Vec::len);
    assert_eq!(failures, 0, "{reply}");
    assert!(!worktree.exists());
    assert!(fixture.repo.find_branch(LANDED_BRANCH, BranchType::Local).is_err());
}

#[test]
fn branch_hygiene_dry_run_and_real_run_agree_for_a_worktree_with_ignored_files() {
    let fixture = common::repository();
    create_contained_branch(&fixture, LANDED_BRANCH);
    let worktree = add_worktree(&fixture, LANDED_BRANCH);
    let exclude = fixture.repo.path().join(EXCLUDE_FILE);
    std::fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    std::fs::write(exclude, IGNORED_PATTERN).unwrap();
    std::fs::write(worktree.join(IGNORED_FILE), IGNORED_BYTES).unwrap();
    assert!(worktree.join(IGNORED_FILE).is_file());
    let dry = json(
        &fixture,
        &fixture.path,
        &["branch", "hygiene", "--cleanup", "--dry-run", "--fresh-grace", "0s"],
    );
    let dry_skipped = dry["result"]["skipped"].as_array().unwrap();
    assert!(dry_skipped.iter().any(|skip| skip["branchName"] == LANDED_BRANCH), "{dry}");
    let real = hygiene_cleanup(&fixture);
    let real_skipped = real["result"]["skipped"].as_array().unwrap();
    assert!(real_skipped.iter().any(|skip| skip["branchName"] == LANDED_BRANCH), "{real}");
    let failures = real["result"]["failures"].as_array().map_or(0, Vec::len);
    assert_eq!(failures, 0, "{real}");
    assert!(worktree.join(IGNORED_FILE).is_file());
    assert!(fixture.repo.find_branch(LANDED_BRANCH, BranchType::Local).is_ok());
}

fn copy_directory(source: &Path, target: &Path) {
    std::fs::create_dir_all(target).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let destination = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_directory(&entry.path(), &destination);
        } else {
            std::fs::copy(entry.path(), destination).unwrap();
        }
    }
}

fn leftover_snapshot(fixture: &common::Fixture) -> PathBuf {
    create_contained_branch(fixture, LANDED_BRANCH);
    add_worktree(fixture, LANDED_BRANCH);
    let admin_root = fixture.repo.path().join(ADMIN_DIRECTORY);
    let admins = std::fs::read_dir(&admin_root).unwrap().count();
    assert!(admins >= 1);
    let admin = std::fs::read_dir(&admin_root).unwrap().next().unwrap().unwrap().path();
    let snapshot = fixture.repo.path().join(SNAPSHOT_DIRECTORY);
    copy_directory(&admin, &snapshot.join(ADMIN_COPY));
    snapshot
}

#[test]
fn worktree_prune_sweeps_a_leftover_snapshot_whose_admin_directory_is_restored() {
    let fixture = common::repository();
    let snapshot = leftover_snapshot(&fixture);
    let output = run(&fixture, &fixture.path, &["worktree", "prune"]);
    assert!(output.status.success(), "{output:?}");
    assert!(!snapshot.exists());
}

#[test]
fn worktree_prune_keeps_and_reports_a_leftover_snapshot_without_a_matching_admin_directory() {
    let fixture = common::repository();
    let snapshot = leftover_snapshot(&fixture);
    std::fs::write(snapshot.join(ADMIN_COPY).join(DIVERGED_FILE), FOREIGN_BYTES).unwrap();
    let output = run(&fixture, &fixture.path, &["worktree", "prune"]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains(ATTENTION_LABEL), "{text}");
    assert!(snapshot.join(ADMIN_COPY).join(DIVERGED_FILE).is_file());
}

#[test]
fn worktree_prune_discards_a_cleanup_record_whose_checkout_registration_and_staging_are_gone() {
    let fixture = common::repository();
    let stale = vanished_quarantine(&fixture);
    std::fs::remove_dir_all(&stale.recovery).unwrap();
    let output = run(&fixture, &fixture.path, &["worktree", "prune"]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains(ATTENTION_LABEL), "{text}");
    assert!(!text.contains(OPERATION_ACTIVE_TEXT), "{text}");
    assert!(!stale.journal.exists());
    let leftovers = std::fs::read_dir(fixture.repo.path())
        .unwrap()
        .filter(|entry| {
            entry.as_ref().unwrap().file_name().to_string_lossy().starts_with(CLEANUP_PREFIX)
        })
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn worktree_prune_suggested_abandonment_keeps_recovery_and_unblocks_unrelated_branch() {
    let fixture = common::repository();
    create_contained_branch(&fixture, VANISHED_BRANCH);
    let stale = vanished_quarantine(&fixture);
    std::fs::write(stale.recovery.join(FOREIGN_FILE), FOREIGN_BYTES).unwrap();
    let pending = json(&fixture, &fixture.path, &["worktree", "prune"]);
    let outcomes = pending["result"]["data"]["cleanupRecovery"].as_array().unwrap();
    assert_eq!(outcomes.len(), 1, "{pending}");
    let command = outcomes[0]["recoveryCommand"].as_array().unwrap();
    assert_eq!(command.len(), 7);
    assert_eq!(command[5], "--abandon-cleanup");
    let pointer = command[6].as_str().unwrap();
    let reply = json(&fixture, &fixture.path, &["worktree", "prune", "--abandon-cleanup", pointer]);
    assert_success(&reply, "worktree.prune", "pruneWorktrees");
    assert!(!stale.journal.exists());
    assert!(!Path::new(pointer).exists());
    assert_eq!(std::fs::read(stale.recovery.join(FOREIGN_FILE)).unwrap(), FOREIGN_BYTES);
    fixture.repo.find_branch(VANISHED_BRANCH, BranchType::Local).unwrap().delete().unwrap();
    create_contained_branch(&fixture, LANDED_BRANCH);
    let cleanup = hygiene_cleanup(&fixture);
    assert_eq!(cleanup["result"]["counts"]["removed"], 1, "{cleanup}");
    assert!(fixture.repo.find_branch(LANDED_BRANCH, BranchType::Local).is_err());
}

#[test]
fn branch_hygiene_partial_failure_prints_report_once_with_real_newlines() {
    let fixture = common::repository();
    create_contained_branch(&fixture, LANDED_BRANCH);
    let hook = fixture.repo.path().join("hooks/reference-transaction");
    std::fs::write(hook.with_extension("body"), "[ \"$1\" != prepared ] || exit 1\n").unwrap();
    std::os::unix::fs::symlink(SCRIPT_SHIM, &hook).unwrap();
    let output =
        run(&fixture, &fixture.path, &["branch", "hygiene", "--cleanup", "--fresh-grace", "0s"]);
    assert!(!output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stdout.lines().count() > 1, "{stdout}");
    assert_eq!(stdout.matches("Removed 0, skipped").count(), 1, "{stdout}");
    assert!(!stderr.contains("applied actions:"), "{stderr}");
    assert!(!stderr.contains("\\nRemoved "), "{stderr}");
    assert_eq!(stderr.matches("Removed 0, skipped").count(), 0, "{stderr}");
}

#[test]
fn worktree_prune_names_and_preserves_metadata_in_recovery_and_staging() {
    let mut cases = 0;
    for in_recovery in [true, false] {
        let fixture = common::repository();
        let stale = vanished_quarantine(&fixture);
        let parent = if in_recovery {
            stale.recovery.as_path()
        } else {
            stale.staging.parent().expect("staging root")
        };
        let metadata = parent.join(APPLEDOUBLE_METADATA);
        std::fs::write(&metadata, REWRITTEN_FINDER_BYTES).unwrap();
        let output = run(&fixture, &fixture.path, &["worktree", "prune"]);
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        if !in_recovery {
            assert!(text.contains(COMPLETED_LABEL), "{text}");
            assert!(!text.contains(ATTENTION_LABEL), "{text}");
            assert_eq!(std::fs::read(&metadata).unwrap(), REWRITTEN_FINDER_BYTES);
            assert!(!stale.journal.exists());
            let retry = json(&fixture, &fixture.path, &["worktree", "prune"]);
            assert_success(&retry, "worktree.prune", "pruneWorktrees");
            let data = retry["result"]["data"].as_object().expect("prune result object");
            assert!(!data.contains_key("cleanupRecovery"), "{retry}");
            cases += 1;
            continue;
        }
        assert!(text.contains(ATTENTION_LABEL), "{text}");
        assert!(text.contains(metadata.to_str().unwrap()), "{text}");
        assert!(text.contains("remove it manually"), "{text}");
        assert_eq!(std::fs::read(&metadata).unwrap(), REWRITTEN_FINDER_BYTES);
        assert!(stale.journal.is_file());
        let pending = json(&fixture, &fixture.path, &["worktree", "prune"]);
        let outcomes = pending["result"]["data"]["cleanupRecovery"].as_array().unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(
            outcomes[0]["recoveryCommand"],
            serde_json::json!([
                "gv",
                "--repo",
                fixture.repo.workdir().unwrap(),
                "worktree",
                "prune"
            ])
        );
        std::fs::remove_file(&metadata).unwrap();
        let retry = json(&fixture, &fixture.path, &["worktree", "prune"]);
        let outcomes = retry["result"]["data"]["cleanupRecovery"].as_array().unwrap();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0]["status"], "completed");
        assert!(!stale.journal.exists());
        cases += 1;
    }
    assert_eq!(cases, 2);
}
