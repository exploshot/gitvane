#![cfg(unix)]

use crate::common::{self, assert_success, create_contained_branch};
use git2::BranchType;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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
const STALE_CHECKOUT: &str = "stale-checkout";
const JSON_DECODE_CHECK: &str = "cleanup record JSON decoding";
const UNSUPPORTED_JOURNAL_VERSION: u8 = u8::MAX;
const JOURNAL_VERSION_CHECK: &str = "record version matches the cleanup schema";

const VANISHED_BRANCH: &str = "vanished-quarantine";
const VANISHED_CHECKOUT: &str = "vanished-checkout";
const RECOVERY_DIRECTORY: &str = "recovery";
const FINDER_METADATA: &str = ".DS_Store";
const RECORDED_FINDER_BYTES: &[u8] = b"recorded finder metadata";
const REWRITTEN_FINDER_BYTES: &[u8] = b"finder rewrote this metadata file after the snapshot";
const SUBMODULE_BRANCH: &str = "submodule-topic";
const DIRTY_REASON: &str = "contains modified or untracked files";
const UNPUSHED_BRANCH: &str = "unpushed-work";
const NESTED_WORKTREE: &str = "submodule-worktree";
const SUBMODULE_PATH: &str = "vendor-sub";
const SUBMODULE_ORIGIN: &str = "submodule-origin";
const GIT_IDENTITY: [&str; 4] = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
const ALLOW_FILE_PROTOCOL: [&str; 2] = ["-c", "protocol.file.allow=always"];
const EXCLUDE_FILE: &str = "info/exclude";
const IGNORED_PATTERN: &[u8] = b"*.secret\n";
const IGNORED_FILE: &str = "token.secret";
const IGNORED_BYTES: &[u8] = b"ignored";
const VANISHED_QUARANTINE: &str = "gitvane-staged-prune-0123456789abcdef0123456789abcdef";
const SNAPSHOT_DIRECTORY: &str = "gitvane-merge-cleanup-Ab12Cd";
const ADMIN_COPY: &str = "admin";
const ADMIN_DIRECTORY: &str = "worktrees";
const DIVERGED_FILE: &str = "diverged";

const FOREIGN_BYTES: &[u8] = b"user data";

const RECOVERY_COMMAND_LABEL: &str = "Recovery command";
const COMPLETED_LABEL: &str = "Completed merge cleanup";
const ATTENTION_LABEL: &str = "Merge cleanup requires attention";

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
fn branch_hygiene_cleanup_protects_corrupt_pointer_checkout_and_removes_unrelated_candidate() {
    hygiene_cleanup_skips_affected_first_candidate(true, false);
}

struct VanishedQuarantine {
    staging: PathBuf,
    recovery: PathBuf,
    journal: PathBuf,
}

fn vanished_quarantine(fixture: &common::Fixture) -> VanishedQuarantine {
    use git_engine::staged_directory_removal::{SnapshotEntry, SnapshotKind};
    use std::os::unix::fs::MetadataExt;

    let checkout = fixture.temp.path().join(VANISHED_CHECKOUT);
    std::fs::create_dir(&checkout).unwrap();
    std::fs::write(checkout.join(common::TRACKED), b"tracked").unwrap();
    std::fs::write(checkout.join(FINDER_METADATA), RECORDED_FINDER_BYTES).unwrap();
    let staged = git_engine::stage_merge_cleanup_worktree_with(
        &fixture.repo,
        checkout.to_str().unwrap(),
        VANISHED_BRANCH,
        &format!("refs/heads/{VANISHED_BRANCH}"),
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
    let staged = std::fs::metadata(&recovery).unwrap();
    let mut record: Value = serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    record["snapshot"] = serde_json::to_value(&entries).unwrap();
    record["quarantine"] = serde_json::json!({
        "path": staging.join(VANISHED_QUARANTINE),
        "staged": (staged.dev(), staged.ino()),
        "quarantine": (staged.dev(), u64::MAX),
    });
    std::fs::write(&journal, serde_json::to_vec(&record).unwrap()).unwrap();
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
    let origin = fixture.temp.path().canonicalize().unwrap().join(SUBMODULE_ORIGIN);
    let remote = common::repository();
    std::fs::rename(&remote.path, &origin).unwrap();
    git_in(&fixture.path, &["submodule", "add", origin.to_str().unwrap(), SUBMODULE_PATH]);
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
fn worktree_remove_takes_the_initialised_submodule_and_its_git_directory_along() {
    let fixture = common::repository();
    let worktree = submodule_worktree(&fixture);
    let modules = fixture.repo.path().join(ADMIN_DIRECTORY).join(SUBMODULE_BRANCH).join("modules");
    assert!(modules.join(SUBMODULE_PATH).is_dir());
    let reply = json(&fixture, &fixture.path, &["worktree", "remove", worktree.to_str().unwrap()]);
    assert_success(&reply, "worktree.remove", "removeWorktree");
    assert!(!worktree.exists());
    assert!(!modules.exists());
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 0);
    assert!(fixture.repo.find_branch(SUBMODULE_BRANCH, BranchType::Local).is_ok());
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
fn branch_hygiene_cleanup_trusts_a_relative_submodule_origin_that_holds_the_commits() {
    let fixture = common::repository();
    let worktree = submodule_worktree(&fixture);
    let relative = format!("../../{SUBMODULE_ORIGIN}");
    git_in(&worktree.join(SUBMODULE_PATH), &["remote", "set-url", "origin", &relative]);
    let reply = hygiene_cleanup(&fixture);
    assert_eq!(reply["status"], "success");
    assert!(!worktree.exists(), "{reply}");
    assert!(fixture.repo.find_branch(SUBMODULE_BRANCH, BranchType::Local).is_err());
}

#[test]
fn branch_hygiene_cleanup_keeps_a_worktree_whose_submodule_holds_an_unpushed_branch() {
    assert_cleanup_keeps_submodule_work(|submodule| {
        git_in(submodule, &["switch", "-c", UNPUSHED_BRANCH]);
        git_in(submodule, &["commit", "--allow-empty", "-m", "unpushed"]);
        git_in(submodule, &["switch", "--detach", "HEAD~1"]);
    });
}

#[test]
fn branch_hygiene_cleanup_keeps_a_worktree_whose_submodule_holds_a_stash() {
    assert_cleanup_keeps_submodule_work(|submodule| {
        std::fs::write(submodule.join(IGNORED_FILE), IGNORED_BYTES).unwrap();
        git_in(submodule, &["stash", "push", "--include-untracked"]);
        assert!(!submodule.join(IGNORED_FILE).exists());
    });
}

#[test]
fn branch_hygiene_cleanup_keeps_a_worktree_whose_submodule_worktree_holds_a_detached_commit() {
    assert_cleanup_keeps_submodule_work(|submodule| {
        let nested = submodule.ancestors().nth(2).unwrap().join(NESTED_WORKTREE);
        git_in(submodule, &["worktree", "add", "--detach", nested.to_str().unwrap()]);
        git_in(&nested, &["commit", "--allow-empty", "-m", "unpushed"]);
    });
}

#[test]
fn branch_hygiene_cleanup_keeps_a_worktree_whose_submodule_origin_no_longer_exists() {
    assert_cleanup_keeps_submodule_work(|submodule| {
        let missing = submodule.join(NESTED_WORKTREE);
        git_in(submodule, &["remote", "set-url", "origin", missing.to_str().unwrap()]);
    });
}

fn assert_cleanup_keeps_submodule_work(leave_work: fn(&Path)) {
    let fixture = common::repository();
    let worktree = submodule_worktree(&fixture);
    leave_work(&worktree.join(SUBMODULE_PATH));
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
    assert!(!stale.journal.exists());
    assert!(std::fs::read_dir(fixture.repo.path()).unwrap().count() > 0);
    let leftovers = std::fs::read_dir(fixture.repo.path())
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("gitvane-merge-cleanup-")
        })
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn worktree_prune_suggested_abandonment_keeps_recovery_and_unblocks_unrelated_branch() {
    let fixture = common::repository();
    create_contained_branch(&fixture, VANISHED_BRANCH);
    let stale = vanished_quarantine(&fixture);
    std::fs::write(stale.recovery.join("foreign-file"), FOREIGN_BYTES).unwrap();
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
    assert_eq!(std::fs::read(stale.recovery.join("foreign-file")).unwrap(), FOREIGN_BYTES);
    fixture.repo.find_branch(VANISHED_BRANCH, BranchType::Local).unwrap().delete().unwrap();
    create_contained_branch(&fixture, LANDED_BRANCH);
    let cleanup = hygiene_cleanup(&fixture);
    assert_eq!(cleanup["result"]["counts"]["removed"], 1, "{cleanup}");
    assert!(fixture.repo.find_branch(LANDED_BRANCH, BranchType::Local).is_err());
}
