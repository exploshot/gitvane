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
const CONFIGURED_BASE: &str = "integration-base";
const PHASE4_BASE: &str = "phase4";
const BASE_CONFIG_KEY: &str = "gitvane.integrationBase";
const AFFECTED_BRANCH: &str = "a-affected-topic";
const UNRELATED_BRANCH: &str = "z-unrelated-topic";
const JOURNAL_POINTER_PREFIX: &str = "gitvane-merge-cleanup-journal-";
const UNSUPPORTED_JOURNAL_VERSION: u8 = u8::MAX;
const JOURNAL_VERSION_CHECK: &str = "record version matches the cleanup schema";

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
    let path = fixture.repo.path().join(STALE_POINTER);
    std::fs::write(&path, INVALID_POINTER).unwrap();
    let population = std::fs::read_dir(fixture.repo.path())
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_name() == STALE_POINTER)
        .count();
    assert!(population >= 1);
    path
}

fn assert_recovery_error(result: &Value, pointer: &Path, repository: &Path, cause: &str) {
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
    let command = recovery["recoveryCommand"].as_array().unwrap();
    assert!(!command.is_empty());
    let [executable, repository_flag, repository_path, worktree_command, prune_command] =
        command.as_slice()
    else {
        panic!("unexpected recovery command: {command:?}");
    };
    assert_eq!(executable, "gv");
    assert_eq!(repository_flag, "--repo");
    assert_eq!(Path::new(repository_path.as_str().unwrap()), repository);
    assert_eq!(worktree_command, "worktree");
    assert_eq!(prune_command, "prune");
}

fn assert_recovery(result: &Value, pointer: &Path, repository: &Path) {
    assert_recovery_error(result, pointer, repository, "EOF while parsing");
    assert_eq!(std::fs::read_to_string(pointer).unwrap(), INVALID_POINTER);
}

fn assert_human_recovery(output: Output, pointer: &Path) {
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("Merge cleanup requires attention"), "{text}");
    assert!(text.contains(pointer.to_str().unwrap()), "{text}");
    assert!(text.contains(RECOVERY_CODE), "{text}");
    assert!(text.contains("EOF while parsing"), "{text}");
    assert!(text.contains("Recovery command: 'gv' '--repo'"), "{text}");
    assert!(text.contains("'worktree' 'prune'"), "{text}");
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
        assert_recovery(&reply["result"]["data"], &pointer, &fixture.path);
        assert!(!worktree.exists());
        assert_eq!(fixture.repo.worktrees().unwrap().len(), population - 1);
        assert_eq!(
            fixture.repo.find_branch(LANDED_BRANCH, BranchType::Local).is_ok(),
            !with_branch
        );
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
    assert!(worktree_population >= 2);
    let reply =
        json(&fixture, &fixture.path, &["branch", "hygiene", "--cleanup", "--fresh-grace", "0s"]);
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "branch.hygiene");
    let result = &reply["result"];
    assert_recovery(result, &pointer, &fixture.path);
    let removed = result["removed"].as_array().unwrap();
    assert!(removed.len() >= worktree_population);
    assert_eq!(removed.len(), worktree_population * 2);
    for branch in branches {
        assert!(
            removed
                .iter()
                .any(|change| change["kind"] == "branch" && change["branchName"] == branch)
        );
        assert!(fixture.repo.find_branch(branch, BranchType::Local).is_err());
    }
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 0);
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
}

#[test]
fn worktree_prune_surfaces_stale_cleanup_as_an_independent_outcome() {
    let fixture = common::repository();
    let pointer = stale_pointer(&fixture);
    let reply = json(&fixture, &fixture.path, &["worktree", "prune"]);
    assert_success(&reply, "worktree.prune", "pruneWorktrees");
    assert_recovery(&reply["result"]["data"], &pointer, &fixture.path);
    assert_human_recovery(run(&fixture, &fixture.path, &["worktree", "prune"]), &pointer);
}

fn remove_against_integration_base(base: &str, configured: bool) {
    let fixture = common::repository();
    let initial = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(LAGGING_BRANCH, &initial, false).unwrap();
    let lagging = add_worktree(&fixture, LAGGING_BRANCH);
    create_contained_branch(&fixture, LANDED_BRANCH);
    let integrated = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.branch(base, &integrated, false).unwrap();
    if configured {
        fixture.repo.config().unwrap().set_str(BASE_CONFIG_KEY, base).unwrap();
        fixture.repo.branch(PHASE4_BASE, &initial, false).unwrap();
    }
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
fn worktree_remove_with_branch_uses_configured_integration_base_from_lagging_checkout() {
    remove_against_integration_base(CONFIGURED_BASE, true);
}

#[test]
fn worktree_remove_with_branch_uses_phase4_integration_base_from_lagging_checkout() {
    remove_against_integration_base(PHASE4_BASE, false);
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

#[test]
fn branch_hygiene_cleanup_skips_affected_first_candidate_and_removes_unrelated_candidate() {
    let fixture = common::repository();
    create_contained_branch(&fixture, AFFECTED_BRANCH);
    let affected = add_worktree(&fixture, AFFECTED_BRANCH);
    create_contained_branch(&fixture, UNRELATED_BRANCH);
    let unrelated = add_worktree(&fixture, UNRELATED_BRANCH);
    let worktree_population = fixture.repo.worktrees().unwrap().len();
    assert!(worktree_population >= 2);
    let report = json(&fixture, &fixture.path, &["branch", "hygiene"]);
    let entries = report["result"]["entries"].as_array().unwrap();
    assert!(entries.len() >= worktree_population);
    let affected_position =
        entries.iter().position(|entry| entry["branchName"] == AFFECTED_BRANCH).unwrap();
    let unrelated_position =
        entries.iter().position(|entry| entry["branchName"] == UNRELATED_BRANCH).unwrap();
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
    let mut record: Value = serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    assert_eq!(record["checkout"], affected.to_str().unwrap());
    assert_eq!(record["branch_ref"], format!("refs/heads/{AFFECTED_BRANCH}"));
    record["version"] = Value::from(UNSUPPORTED_JOURNAL_VERSION);
    let invalid_journal = serde_json::to_vec(&record).unwrap();
    std::fs::write(&journal, &invalid_journal).unwrap();

    let reply =
        json(&fixture, &fixture.path, &["branch", "hygiene", "--cleanup", "--fresh-grace", "0s"]);

    assert_eq!(reply["status"], "success");
    let result = &reply["result"];
    assert_recovery_error(result, &pointer, &fixture.path, JOURNAL_VERSION_CHECK);
    let skipped = result["skipped"].as_array().unwrap();
    assert!(!skipped.is_empty());
    let affected_skip = skipped.iter().find(|skip| skip["branchName"] == AFFECTED_BRANCH).unwrap();
    assert_eq!(affected_skip["code"], "refused");
    assert!(affected_skip["reason"].as_str().unwrap().contains(journal.to_str().unwrap()));
    let removed = result["removed"].as_array().unwrap();
    assert!(!removed.is_empty());
    assert_eq!(removed.len(), 2);
    assert!(
        removed.iter().any(|change| {
            change["kind"] == "branch" && change["branchName"] == UNRELATED_BRANCH
        })
    );
    assert!(removed.iter().any(|change| {
        change["kind"] == "worktree" && change["worktreePath"] == unrelated.to_str().unwrap()
    }));
    assert_eq!(std::fs::read(affected.join(common::TRACKED)).unwrap(), tracked_content);
    assert_eq!(std::fs::read(&journal).unwrap(), invalid_journal);
    assert!(pointer.is_file());
    assert!(fixture.repo.find_branch(AFFECTED_BRANCH, BranchType::Local).is_ok());
    assert!(fixture.repo.find_branch(UNRELATED_BRANCH, BranchType::Local).is_err());
    assert!(!unrelated.exists());
    assert_eq!(fixture.repo.worktrees().unwrap().len(), worktree_population - 1);
}
