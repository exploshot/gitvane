use crate::common;

use common::{assert_failure, assert_success, create_contained_branch, json_in};
use git2::BranchType;
use std::ffi::OsStr;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

const FAST_FORWARD_BRANCH: &str = "topic";
const FAST_FORWARD_TARGET: &str = "base";
const FAST_FORWARD_MESSAGE: &str = "advance";
const IGNORED_BUILD_BYTES: usize = 37;
const FRESH_BRANCH: &str = "fresh-at-base";
const FRESH_WORKTREE_DIRECTORY: &str = "fresh-at-base-worktree";
const FRESH_IGNORED_DIRECTORY: &str = "build-output";
const FRESH_IGNORED_ARTIFACT: &str = "artifact";
const FRESH_IGNORED_CONTENT: &str = "ignored build output";
const FRESH_ADVANCED_MESSAGE: &str = "advance fresh branch after classification";
const HYGIENE_DATA_DIRECTORY: &str = "hygiene-data";
#[cfg(unix)]
const CLEANUP_HOOK_CAUSE: &str = "full branch deletion cause from hook";
#[cfg(unix)]
const CLEANUP_HOOK_STDOUT: &str = "full branch deletion stdout from hook";
#[cfg(unix)]
const CLEANUP_HOOK_PADDING_CHARS: usize = 8192;
#[cfg(unix)]
const CLEANUP_HOOK_SCRIPT: &str = "#!/bin/sh\nif [ \"$1\" = prepared ]; then\n  while read -r old new ref; do\n    if [ \"$ref\" = refs/heads/landed-first ]; then\n      echo \"full branch deletion cause from hook\" >&2\n      echo \"full branch deletion stdout from hook\"\n      exit 1\n    fi\n  done\nfi\nexit 0\n";
#[cfg(unix)]
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;

fn hygiene_command(repository: &Path) -> Command {
    let data_dir = repository.parent().unwrap().join(HYGIENE_DATA_DIRECTORY);
    std::fs::create_dir_all(&data_dir).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--repo").arg(repository).env("GITVANE_DATA_DIR", data_dir);
    command
}

fn hygiene_gv_in<I, S>(repository: &Path, arguments: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    hygiene_command(repository).args(arguments).output().unwrap()
}

fn hygiene_json_in<I, S>(repository: &Path, arguments: I) -> (i32, serde_json::Value)
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = hygiene_command(repository).arg("--json").args(arguments).output().unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

fn fresh_removal_fixture() -> (common::Fixture, std::path::PathBuf, String) {
    let fixture = common::repository();
    std::fs::write(
        fixture.repo.path().join("info/exclude"),
        format!("{FRESH_IGNORED_DIRECTORY}/\n"),
    )
    .unwrap();
    let worktree_path = fixture.temp.path().join(FRESH_WORKTREE_DIRECTORY);
    let worktree_text = worktree_path.to_str().unwrap();
    let (add_exit, add_reply) =
        json_in(&fixture.path, ["worktree", "add", worktree_text, "-b", FRESH_BRANCH]);
    assert_eq!(add_exit, 0, "{add_reply}");
    let ignored_path = worktree_path.join(FRESH_IGNORED_DIRECTORY);
    std::fs::create_dir(&ignored_path).unwrap();
    std::fs::write(ignored_path.join(FRESH_IGNORED_ARTIFACT), FRESH_IGNORED_CONTENT).unwrap();

    let local_count = fixture.repo.branches(Some(BranchType::Local)).unwrap().count();
    assert!(local_count >= 2);
    let (report_exit, report) = json_in(&fixture.path, ["branch", "hygiene", "--base", "HEAD"]);
    assert_eq!(report_exit, 0, "{report}");
    let entries = report["result"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), local_count - 1);
    let entry = entries.iter().find(|entry| entry["branchName"] == FRESH_BRANCH).unwrap();
    assert_eq!(entry["verdict"]["kind"], "fresh");
    assert_eq!(entry["commitsSinceFork"], 0);
    assert_eq!(entry["tipOid"], fixture.head.to_string());
    let request = serde_json::json!({
        "branchName": FRESH_BRANCH,
        "observedTipOid": entry["tipOid"],
        "observedVerdict": entry["verdict"]
    })
    .to_string();
    (fixture, worktree_path, request)
}

fn fast_forward_fixture() -> (common::Fixture, git2::Oid) {
    let fixture = common::repository();
    fixture
        .repo
        .branch(FAST_FORWARD_BRANCH, &fixture.repo.find_commit(fixture.head).unwrap(), false)
        .unwrap();
    std::fs::write(fixture.path.join(common::TRACKED), FAST_FORWARD_MESSAGE).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(std::path::Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let advanced = fixture
        .repo
        .commit(None, &signature, &signature, FAST_FORWARD_MESSAGE, &tree, &[&parent])
        .unwrap();
    fixture
        .repo
        .branch(FAST_FORWARD_TARGET, &fixture.repo.find_commit(advanced).unwrap(), false)
        .unwrap();
    drop(parent);
    drop(tree);
    drop(index);
    (fixture, advanced)
}

#[test]
fn branch_fast_forward_defaults_to_upstream_with_json_outcome() {
    let (fixture, advanced) = fast_forward_fixture();
    fixture
        .repo
        .find_branch(FAST_FORWARD_BRANCH, BranchType::Local)
        .unwrap()
        .set_upstream(Some(FAST_FORWARD_TARGET))
        .unwrap();
    let (exit, reply) = json_in(&fixture.path, ["branch", "fast-forward", FAST_FORWARD_BRANCH]);
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.fast-forward", "fastForwardBranch");
    assert_eq!(reply["result"]["data"]["targetOid"], advanced.to_string());
    assert_eq!(reply["result"]["data"]["upToDate"], false);
    assert_eq!(
        fixture.repo.find_branch(FAST_FORWARD_BRANCH, BranchType::Local).unwrap().get().target(),
        Some(advanced)
    );
}

#[test]
fn duplicate_branch_creation_is_refused_and_preserves_the_ref_like_git() {
    let stock = common::repository();
    let gv = common::repository();
    for fixture in [&stock, &gv] {
        let commit = fixture.repo.find_commit(fixture.head).unwrap();
        fixture.repo.branch("occupied", &commit, false).unwrap();
    }
    let stock_result =
        Command::new("git").args(["branch", "occupied"]).current_dir(&stock.path).output().unwrap();
    assert!(!stock_result.status.success());
    let (exit, reply) = json_in(&gv.path, ["branch", "create", "occupied"]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "branch_mutation_refused", "refused");
    assert!(String::from_utf8_lossy(&stock_result.stderr).contains("already exists"));
    assert!(reply["message"].as_str().unwrap().contains("already exists"));
    for fixture in [&stock, &gv] {
        assert_eq!(
            fixture.repo.find_branch("occupied", BranchType::Local).unwrap().get().target(),
            Some(fixture.head)
        );
    }
}

#[test]
fn branch_create_with_checkout_switches_head_to_the_new_branch() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["branch", "create", "checked-out", "--checkout"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.create", "createBranch");
    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert_eq!(repo.head().unwrap().shorthand().unwrap(), "checked-out");
}

#[test]
fn branch_delete_on_remote_refuses_an_unmerged_branch_and_reports_each_ref() {
    let fixture = common::repository();
    create_contained_branch(&fixture, "landed");
    common::commit_on(&fixture.repo, "refs/heads/ahead", &[fixture.head], "ahead");
    let bare_path = fixture.temp.path().join("delete-remote.git");
    let bare = git2::Repository::init_bare(&bare_path).unwrap();
    let mut remote = fixture.repo.remote("origin", bare_path.to_str().unwrap()).unwrap();
    remote
        .push(&["refs/heads/landed:refs/heads/landed", "refs/heads/ahead:refs/heads/ahead"], None)
        .unwrap();
    assert!(bare.find_reference("refs/heads/landed").is_ok());
    assert!(bare.find_reference("refs/heads/ahead").is_ok());

    let (exit, reply) =
        json_in(&fixture.path, ["branch", "delete", "--on-remote", "origin", "landed", "ahead"]);

    assert_ne!(exit, 0, "{reply}");
    let rows = reply["result"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["branchName"], "landed");
    assert!(rows[0]["error"].is_null(), "{reply}");
    assert_eq!(rows[1]["branchName"], "ahead");
    assert!(rows[1]["error"]["message"].as_str().unwrap().contains("not merged"), "{reply}");
    assert!(bare.find_reference("refs/heads/landed").is_err());
    assert!(bare.find_reference("refs/heads/ahead").is_ok());

    let (exit, reply) =
        json_in(&fixture.path, ["branch", "delete", "--on-remote", "origin", "--force", "ahead"]);

    assert_eq!(exit, 0, "{reply}");
    assert!(bare.find_reference("refs/heads/ahead").is_err());
}

#[test]
fn branch_merged_reports_ancestry_and_exit_status() {
    let fixture = common::repository();
    create_contained_branch(&fixture, "landed");
    let ahead = common::commit_on(&fixture.repo, "refs/heads/ahead", &[fixture.head], "ahead");
    let merged = |arguments: &[&str]| {
        json_in(&fixture.path, ["branch", "merged", "--into"].iter().chain(arguments))
    };
    let (exit, reply) = merged(&["HEAD", "landed", "ahead"]);
    assert_eq!(exit, 1, "{reply}");
    let rows = reply["result"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["branchName"], "landed");
    assert_eq!(rows[0]["merged"], true);
    assert_eq!(rows[1]["branchName"], "ahead");
    assert_eq!(rows[1]["merged"], false);
    let (exit, reply) = merged(&[&ahead.to_string(), "ahead"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"][0]["merged"], true);
    let (exit, reply) = merged(&["HEAD", "missing-branch"]);
    assert!(exit > 1, "a failed lookup must not read as not merged: {reply}");
}

#[test]
fn branch_delete_removes_a_merged_non_current_branch() {
    let fixture = common::repository();
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("doomed", &head_commit, false).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["branch", "delete", "doomed"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.delete", "deleteBranch");
    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_branch("doomed", BranchType::Local).is_err());
}

#[test]
fn branch_delete_refuses_the_checked_out_branch_like_git() {
    let stock = common::repository();
    let gv = common::repository();
    let current = gv.repo.head().unwrap().shorthand().unwrap().to_string();
    let stock_result = Command::new("git")
        .args(["branch", "-d", &current])
        .current_dir(&stock.path)
        .output()
        .unwrap();
    assert!(!stock_result.status.success());
    let (exit, reply) = json_in(&gv.path, ["branch", "delete", &current]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "branch_mutation_refused", "refused");
    assert!(
        String::from_utf8_lossy(&stock_result.stderr)
            .to_lowercase()
            .contains("cannot delete branch")
    );
    assert!(reply["message"].as_str().unwrap().contains("cannot delete"));
    for fixture in [&stock, &gv] {
        assert_eq!(
            fixture.repo.find_branch(&current, BranchType::Local).unwrap().get().target(),
            Some(fixture.head)
        );
    }
}

#[test]
fn branch_delete_refuses_a_branch_checked_out_in_a_linked_worktree_like_git() {
    let stock = common::repository();
    let gv = common::repository();
    for fixture in [&stock, &gv] {
        let linked = fixture.temp.path().join("linked");
        let added = Command::new("git")
            .args(["worktree", "add", "-b", "occupied"])
            .arg(&linked)
            .arg("HEAD")
            .current_dir(&fixture.path)
            .output()
            .unwrap();
        assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));
        let linked_repo = git2::Repository::open(&linked).unwrap();
        assert_eq!(linked_repo.head().unwrap().shorthand().unwrap(), "occupied");
    }
    let stock_result = Command::new("git")
        .args(["branch", "-D", "occupied"])
        .current_dir(&stock.path)
        .output()
        .unwrap();
    assert!(!stock_result.status.success());
    let (exit, reply) = json_in(&gv.path, ["branch", "delete", "occupied", "--force"]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "branch_mutation_refused", "refused");
    assert!(reply["message"].as_str().unwrap().contains("occupied"));
    for fixture in [&stock, &gv] {
        assert_eq!(
            fixture.repo.find_branch("occupied", BranchType::Local).unwrap().get().target(),
            Some(fixture.head)
        );
    }
}

fn create_unmerged_branch(fixture: &common::Fixture, name: &str) {
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    let mut builder = fixture.repo.treebuilder(Some(&head_commit.tree().unwrap())).unwrap();
    let blob = fixture.repo.blob(b"unmerged\n").unwrap();
    builder.insert("unmerged.txt", blob, 0o100_644).unwrap();
    let tree = fixture.repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let tip = fixture
        .repo
        .commit(None, &signature, &signature, "diverged", &tree, &[&head_commit])
        .unwrap();
    let tip_commit = fixture.repo.find_commit(tip).unwrap();
    fixture.repo.branch(name, &tip_commit, false).unwrap();
}

#[test]
fn branch_hygiene_cleanup_keeps_a_configured_worktree_base() {
    for worktree_config in [false, true] {
        assert_branch_hygiene_cleanup_protects_configured_base(worktree_config);
    }
}

fn assert_branch_hygiene_cleanup_protects_configured_base(worktree_config: bool) {
    let fixture = common::repository();
    create_contained_branch(&fixture, "integration");
    let child = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.branch("dependent", &child, false).unwrap();
    if !worktree_config {
        fixture
            .repo
            .config()
            .unwrap()
            .set_str("branch.dependent.merge", "refs/heads/integration")
            .unwrap();
    }
    let integration_worktree = fixture.temp.path().join("integration-worktree");
    let dependent_worktree = fixture.temp.path().join("dependent-worktree");
    for (path, branch) in
        [(&integration_worktree, "integration"), (&dependent_worktree, "dependent")]
    {
        let (add_exit, add_reply) =
            json_in(&fixture.path, ["worktree", "add", path.to_str().unwrap(), "--branch", branch]);
        assert_eq!(add_exit, 0, "{add_reply}");
    }
    if worktree_config {
        fixture.repo.config().unwrap().set_bool("extensions.worktreeConfig", true).unwrap();
        let dependent_repo = git2::Repository::open(&dependent_worktree).unwrap();
        let config_path = dependent_repo.path().join("config.worktree");
        std::fs::write(&config_path, "").unwrap();
        git2::Config::open(&config_path)
            .unwrap()
            .set_str("branch.dependent.merge", "refs/heads/integration")
            .unwrap();
    }
    let branch_population = fixture.repo.branches(Some(BranchType::Local)).unwrap().count();
    assert!(branch_population >= 3);
    let invoking_worktree = if worktree_config { &fixture.path } else { &dependent_worktree };
    let (exit, report) = hygiene_json_in(invoking_worktree, ["branch", "hygiene"]);
    assert_eq!(exit, 0, "{report}");
    let entries = report["result"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), branch_population - 1);
    let integration = entries.iter().find(|entry| entry["branchName"] == "integration").unwrap();
    assert_eq!(integration["verdict"]["kind"], "landed");
    let worktree_population = fixture.repo.worktrees().unwrap().len();
    assert_eq!(worktree_population, 2);
    for arguments in [
        vec!["branch", "hygiene", "--cleanup", "--dry-run", "--fresh-grace", "0s"],
        vec!["branch", "hygiene", "--cleanup", "--fresh-grace", "0s"],
    ] {
        let output = hygiene_gv_in(invoking_worktree, arguments);
        assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("Skipped branch integration: skipped: base of another worktree"));
        assert!(fixture.repo.find_branch("integration", BranchType::Local).is_ok());
        assert!(integration_worktree.is_dir());
        assert_eq!(fixture.repo.worktrees().unwrap().len(), worktree_population);
    }
}

#[cfg(unix)]
#[test]
fn branch_hygiene_cleanup_reports_failure_state_and_continues() {
    for json in [false, true] {
        assert_branch_hygiene_cleanup_reports_failure_state_and_continues(json);
    }
}

#[cfg(unix)]
fn assert_branch_hygiene_cleanup_reports_failure_state_and_continues(json: bool) {
    let fixture = common::repository();
    for name in ["landed-first", "landed-second", "landed-third"] {
        create_contained_branch(&fixture, name);
    }
    let population = fixture.repo.branches(Some(BranchType::Local)).unwrap().count();
    assert!(population >= 4);
    let hook = fixture.repo.path().join("hooks/reference-transaction");
    let padding = "x".repeat(CLEANUP_HOOK_PADDING_CHARS);
    let cause = format!("{padding}{CLEANUP_HOOK_CAUSE}");
    let hook_stdout = format!("{padding}{CLEANUP_HOOK_STDOUT}");
    let script = CLEANUP_HOOK_SCRIPT
        .replace(CLEANUP_HOOK_CAUSE, &cause)
        .replace(CLEANUP_HOOK_STDOUT, &hook_stdout);
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .unwrap();
    let mut command = hygiene_command(&fixture.path);
    if json {
        command.arg("--json");
    }
    let output =
        command.args(["branch", "hygiene", "--cleanup", "--base", "HEAD"]).output().unwrap();
    assert_ne!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).unwrap();
    if json {
        let reply: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let failures = reply["result"]["failures"].as_array().unwrap();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0]["branchName"], "landed-first");
        assert_eq!(failures[0]["branchPresent"], true);
        let detail = failures[0]["cause"].as_str().unwrap();
        assert!(detail.contains(CLEANUP_HOOK_CAUSE), "{detail}");
        assert!(detail.contains(CLEANUP_HOOK_STDOUT), "{detail}");
        assert!(!detail.contains(&padding), "hook output must stay bounded");
        let removed = reply["result"]["removed"].as_array().unwrap();
        assert_eq!(removed.len(), 2);
        assert_eq!(removed[0]["kind"], "branch");
        assert_eq!(removed[0]["branchName"], "landed-second");
        assert_eq!(removed[1]["kind"], "branch");
        assert_eq!(removed[1]["branchName"], "landed-third");
    } else {
        assert!(stdout.contains("Failed branch landed-first: branch present"), "{stdout}");
        assert!(stdout.contains("worktree location unavailable"), "{stdout}");
        assert!(!stdout.contains("no linked worktree"), "{stdout}");
        assert!(stdout.contains("cause:"), "{stdout}");
        assert!(stdout.contains(CLEANUP_HOOK_CAUSE), "{stdout}");
        assert!(stdout.contains(CLEANUP_HOOK_STDOUT), "{stdout}");
        assert!(!stdout.contains(&padding), "hook output must stay bounded");
        assert!(stdout.contains("Removed branch landed-second"), "{stdout}");
        assert!(stdout.contains("Removed branch landed-third"), "{stdout}");
        assert_eq!(stdout.lines().filter(|line| line.contains("branch landed-")).count(), 3);
    }
    assert!(fixture.repo.find_branch("landed-first", BranchType::Local).is_ok());
    assert!(fixture.repo.find_branch("landed-second", BranchType::Local).is_err());
    assert!(fixture.repo.find_branch("landed-third", BranchType::Local).is_err());
}

#[test]
fn branch_hygiene_cleanup_removes_landed_branch_and_dry_run_preserves_it() {
    let fixture = common::repository();
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("landed-clean", &head_commit, false).unwrap();
    let branch_population = fixture.repo.branches(Some(BranchType::Local)).unwrap().count();
    assert!(branch_population >= 2);

    let (dry_exit, dry_reply) =
        hygiene_json_in(&fixture.path, ["branch", "hygiene", "--cleanup", "--dry-run"]);
    assert_eq!(dry_exit, 0, "{dry_reply}");
    assert!(
        git2::Repository::open(&fixture.path)
            .unwrap()
            .find_branch("landed-clean", BranchType::Local)
            .is_ok()
    );

    let output = hygiene_gv_in(&fixture.path, ["branch", "hygiene", "--cleanup"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8(output.stdout).unwrap().contains("Removed branch landed-clean"));
    assert!(
        git2::Repository::open(&fixture.path)
            .unwrap()
            .find_branch("landed-clean", BranchType::Local)
            .is_err()
    );
}

#[test]
fn branch_hygiene_cleanup_skips_new_worktree_at_base_with_typed_reason() {
    let fixture = common::repository();
    let path = fixture.temp.path().join("fresh-at-base");
    let path_text = path.to_str().unwrap();
    let (add_exit, add_reply) =
        json_in(&fixture.path, ["worktree", "add", path_text, "-b", "fresh-at-base"]);
    assert_eq!(add_exit, 0, "{add_reply}");
    let branch_population = fixture.repo.branches(Some(BranchType::Local)).unwrap().count();
    assert!(branch_population >= 2);

    for args in [
        vec!["branch", "hygiene", "--cleanup", "--base", "HEAD", "--dry-run", "--include-ignored"],
        vec!["branch", "hygiene", "--cleanup", "--base", "HEAD", "--include-ignored"],
    ] {
        let (exit, reply) = hygiene_json_in(&fixture.path, args);
        assert_eq!(exit, 0, "{reply}");
        let skipped = reply["result"]["skipped"].as_array().unwrap();
        assert!(!skipped.is_empty());
        assert!(
            skipped
                .iter()
                .any(|skip| skip["branchName"] == "fresh-at-base" && skip["skipReason"] == "fresh")
        );
        assert!(path.exists());
        assert!(fixture.repo.find_branch("fresh-at-base", BranchType::Local).is_ok());
    }
    let text = hygiene_gv_in(
        &fixture.path,
        ["branch", "hygiene", "--cleanup", "--base", "HEAD", "--dry-run"],
    );
    assert!(String::from_utf8(text.stdout).unwrap().contains("skipped: fresh"));
}

#[test]
fn branch_hygiene_remove_fresh_at_base_removes_ignored_only_worktree_and_keeps_backup() {
    let (fixture, worktree_path, request) = fresh_removal_fixture();
    let (remove_exit, removed) =
        json_in(&fixture.path, ["branch", "hygiene", "remove", "HEAD", &request, "--yes"]);
    assert_eq!(remove_exit, 0, "{removed}");
    assert_eq!(removed["status"], "success");
    assert_eq!(removed["command"], "branch.hygiene.remove");
    assert_eq!(removed["result"]["branchName"], FRESH_BRANCH);
    assert_eq!(removed["result"]["removedWorktreePath"], worktree_path.to_str().unwrap());
    assert!(!worktree_path.exists());
    assert!(fixture.repo.find_branch(FRESH_BRANCH, BranchType::Local).is_err());
    let backup_ref = removed["result"]["backupRef"].as_str().unwrap();
    assert_eq!(fixture.repo.find_reference(backup_ref).unwrap().target(), Some(fixture.head));

    let (undo_exit, undone) =
        json_in(&fixture.path, ["branch", "hygiene", "undo", FRESH_BRANCH, "--yes"]);
    assert_eq!(undo_exit, 0, "{undone}");
    assert_eq!(undone["result"]["restoredTipOid"], fixture.head.to_string());
    assert_eq!(
        fixture.repo.find_branch(FRESH_BRANCH, BranchType::Local).unwrap().get().target(),
        Some(fixture.head)
    );
}

#[test]
fn branch_hygiene_remove_refuses_fresh_report_after_branch_tip_moves() {
    let (fixture, worktree_path, request) = fresh_removal_fixture();
    let linked_repo = git2::Repository::open(&worktree_path).unwrap();
    let parent = linked_repo.head().unwrap().peel_to_commit().unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let moved_tip = linked_repo
        .commit(Some("HEAD"), &signature, &signature, FRESH_ADVANCED_MESSAGE, &tree, &[&parent])
        .unwrap();

    let (remove_exit, refused) =
        json_in(&fixture.path, ["branch", "hygiene", "remove", "HEAD", &request, "--yes"]);
    assert_eq!(remove_exit, 4, "{refused}");
    assert_failure(&refused, "branch_removal", "refused");
    let message = refused["message"].as_str().unwrap();
    assert!(message.contains("was classified at"));
    assert!(message.contains(&fixture.head.to_string()));
    assert!(message.contains(&moved_tip.to_string()));
    assert_eq!(
        fixture.repo.find_branch(FRESH_BRANCH, BranchType::Local).unwrap().get().target(),
        Some(moved_tip)
    );
    assert!(worktree_path.exists());
}

#[test]
fn branch_hygiene_grace_skips_recent_contained_worktree_and_zero_grace_removes_it() {
    let fixture = common::repository();
    create_contained_branch(&fixture, "contained-topic");
    let branch_tip = fixture
        .repo
        .find_branch("contained-topic", BranchType::Local)
        .unwrap()
        .get()
        .target()
        .unwrap();
    let base_tip = fixture.repo.head().unwrap().target().unwrap();
    assert_eq!(fixture.repo.graph_ahead_behind(branch_tip, fixture.head).unwrap(), (1, 0));
    assert!(fixture.repo.graph_descendant_of(base_tip, branch_tip).unwrap());
    let path = fixture.temp.path().join("contained-topic");
    let path_text = path.to_str().unwrap();
    let (add_exit, add_reply) =
        json_in(&fixture.path, ["worktree", "add", path_text, "--branch", "contained-topic"]);
    assert_eq!(add_exit, 0, "{add_reply}");
    let worktree_population = fixture.repo.worktrees().unwrap().len();
    assert!(worktree_population >= 1);

    let (skip_exit, skip_reply) = hygiene_json_in(
        &fixture.path,
        ["branch", "hygiene", "--cleanup", "--base", "HEAD", "--fresh-grace", "10m"],
    );
    assert_eq!(skip_exit, 0, "{skip_reply}");
    let skipped = skip_reply["result"]["skipped"].as_array().unwrap();
    assert!(!skipped.is_empty());
    assert!(
        skipped
            .iter()
            .any(|skip| skip["branchName"] == "contained-topic" && skip["skipReason"] == "fresh")
    );
    assert!(path.exists());

    let (remove_exit, remove_reply) = hygiene_json_in(
        &fixture.path,
        ["branch", "hygiene", "--cleanup", "--base", "HEAD", "--fresh-grace", "0s"],
    );
    assert_eq!(remove_exit, 0, "{remove_reply}");
    let removed = remove_reply["result"]["removed"].as_array().unwrap();
    assert!(removed.len() >= 2);
    assert!(
        removed
            .iter()
            .any(|change| change["kind"] == "branch" && change["branchName"] == "contained-topic")
    );
    assert!(!path.exists());
}

#[test]
fn branch_hygiene_cleanup_requires_ignored_opt_in_and_reports_logical_byte_estimate() {
    let fixture = common::repository();
    std::fs::write(fixture.repo.path().join("info/exclude"), "build-output/\n.env\n").unwrap();
    create_contained_branch(&fixture, "landed-ignored");
    let worktree = fixture.temp.path().join("landed-ignored-worktree");
    let worktree_text = worktree.to_str().unwrap();
    let (add_exit, add_reply) =
        json_in(&fixture.path, ["worktree", "add", worktree_text, "--branch", "landed-ignored"]);
    assert_eq!(add_exit, 0, "{add_reply}");
    let ignored = worktree.join("build-output");
    std::fs::create_dir(&ignored).unwrap();
    std::fs::write(ignored.join("artifact"), vec![b'x'; IGNORED_BUILD_BYTES]).unwrap();
    std::fs::write(worktree.join(".env"), "secret\n").unwrap();
    let worktree_population = fixture.repo.worktrees().unwrap().len();
    assert!(worktree_population >= 1);

    let (skip_exit, skip_reply) =
        hygiene_json_in(&fixture.path, ["branch", "hygiene", "--cleanup", "--base", "HEAD"]);
    assert_eq!(skip_exit, 0, "{skip_reply}");
    let skipped = skip_reply["result"]["skipped"].as_array().unwrap();
    assert!(!skipped.is_empty());
    assert!(skipped.iter().any(|skip| skip["branchName"] == "landed-ignored"
        && skip["code"] == "ignoredContent"
        && skip["ignoredPaths"] == serde_json::json!([".env", "build-output"])));
    let ignored_skip = skipped.iter().find(|skip| skip["branchName"] == "landed-ignored").unwrap();
    assert_eq!(ignored_skip["worktreePath"], worktree_text);
    let output = hygiene_gv_in(&fixture.path, ["branch", "hygiene", "--cleanup", "--base", "HEAD"]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let line =
        text.lines().find(|line| line.starts_with("Skipped branch landed-ignored:")).unwrap();
    assert!(line.contains(worktree_text), "{line}");
    let paths = ignored_skip["ignoredPaths"].as_array().unwrap();
    assert_eq!(paths.len(), 2);
    for path in paths {
        assert!(line.contains(path.as_str().unwrap()), "{line}");
    }
    assert!(!line.contains("artifact"), "{line}");
    assert!(worktree.join(".env").is_file());
    assert_eq!(std::fs::read(ignored.join("artifact")).unwrap(), vec![b'x'; IGNORED_BUILD_BYTES]);
    assert!(fixture.repo.find_branch("landed-ignored", BranchType::Local).is_ok());

    let (exit, reply) = hygiene_json_in(
        &fixture.path,
        [
            "branch",
            "hygiene",
            "--cleanup",
            "--base",
            "HEAD",
            "--include-ignored",
            "--fresh-grace",
            "0s",
        ],
    );
    assert_eq!(exit, 0, "{reply}");
    let removed = reply["result"]["removed"].as_array().unwrap();
    assert!(removed.len() >= 2);
    assert!(removed.iter().any(|change| change["kind"] == "worktree"
        && change["worktreePath"] == worktree_text
        && change["logicalBytesEstimate"].as_u64().unwrap() >= IGNORED_BUILD_BYTES as u64
        && change["bytesReclaimed"].is_null()));
    assert!(
        removed
            .iter()
            .any(|change| change["kind"] == "branch" && change["branchName"] == "landed-ignored")
    );
    assert!(!worktree.exists());
    assert!(fixture.repo.find_branch("landed-ignored", BranchType::Local).is_err());
}

#[test]
fn branch_hygiene_cleanup_reports_dirty_and_locked_worktrees_as_skipped() {
    let fixture = common::repository();
    create_contained_branch(&fixture, "dirty-topic");
    create_contained_branch(&fixture, "locked-topic");
    let dirty_path = fixture.temp.path().join("dirty-topic-worktree");
    let locked_path = fixture.temp.path().join("locked-topic-worktree");
    let dirty_path_text = dirty_path.to_str().unwrap();
    let locked_path_text = locked_path.to_str().unwrap();
    let (dirty_add_exit, dirty_add) =
        json_in(&fixture.path, ["worktree", "add", dirty_path_text, "--branch", "dirty-topic"]);
    assert_eq!(dirty_add_exit, 0, "{dirty_add}");
    let (locked_add_exit, locked_add) =
        json_in(&fixture.path, ["worktree", "add", locked_path_text, "--branch", "locked-topic"]);
    assert_eq!(locked_add_exit, 0, "{locked_add}");
    std::fs::write(dirty_path.join("untracked.txt"), "dirty\n").unwrap();
    let (lock_exit, locked) = json_in(&fixture.path, ["worktree", "lock", locked_path_text]);
    assert_eq!(lock_exit, 0, "{locked}");

    let worktree_population =
        git2::Repository::open(&fixture.path).unwrap().worktrees().unwrap().len();
    assert!(worktree_population >= 2);
    let (dry_exit, dry_reply) = hygiene_json_in(
        &fixture.path,
        ["branch", "hygiene", "--cleanup", "--base", "HEAD", "--dry-run"],
    );
    assert_eq!(dry_exit, 0, "{dry_reply}");
    let dry_text = hygiene_gv_in(
        &fixture.path,
        ["branch", "hygiene", "--cleanup", "--base", "HEAD", "--dry-run"],
    );
    let dry_text = String::from_utf8(dry_text.stdout).unwrap();
    assert!(dry_text.contains("Skipped branch dirty-topic: skipped: dirty"));
    assert!(dry_text.contains("Skipped branch locked-topic: skipped: locked"));

    let output = hygiene_gv_in(&fixture.path, ["branch", "hygiene", "--cleanup", "--base", "HEAD"]);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("Skipped branch dirty-topic: skipped: dirty"));
    assert!(text.contains("Skipped branch locked-topic: skipped: locked"));
    assert!(dirty_path.exists());
    assert!(locked_path.exists());
}

// NGG-597
#[test]
fn branch_delete_force_matches_git_branch_capital_d_for_an_unmerged_branch() {
    let stock = common::repository();
    let gv = common::repository();
    for fixture in [&stock, &gv] {
        create_unmerged_branch(fixture, "doomed");
    }

    let stock_plain = Command::new("git")
        .args(["branch", "-d", "doomed"])
        .current_dir(&stock.path)
        .output()
        .unwrap();
    let (gv_plain_exit, gv_plain_reply) = json_in(&gv.path, ["branch", "delete", "doomed"]);
    assert!(!stock_plain.status.success());
    assert_eq!(gv_plain_exit, 4);
    assert_failure(&gv_plain_reply, "branch_mutation_refused", "refused");
    assert!(gv_plain_reply["message"].as_str().unwrap().contains("not merged"));
    assert!(
        git2::Repository::open(&stock.path)
            .unwrap()
            .find_branch("doomed", BranchType::Local)
            .is_ok()
    );
    assert!(
        git2::Repository::open(&gv.path).unwrap().find_branch("doomed", BranchType::Local).is_ok()
    );

    let stock_forced = Command::new("git")
        .args(["branch", "-D", "doomed"])
        .current_dir(&stock.path)
        .output()
        .unwrap();
    let (gv_forced_exit, gv_forced_reply) =
        json_in(&gv.path, ["branch", "delete", "doomed", "--force"]);
    assert_eq!(gv_forced_exit, stock_forced.status.code().unwrap());
    assert_success(&gv_forced_reply, "branch.delete", "deleteBranch");
    assert!(
        git2::Repository::open(&stock.path)
            .unwrap()
            .find_branch("doomed", BranchType::Local)
            .is_err()
    );
    assert!(
        git2::Repository::open(&gv.path).unwrap().find_branch("doomed", BranchType::Local).is_err()
    );
}

#[test]
fn branch_rename_updates_the_reference_name_and_keeps_the_target() {
    let fixture = common::repository();
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("old-name", &head_commit, false).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["branch", "rename", "old-name", "new-name"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.rename", "renameBranch");
    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_branch("old-name", BranchType::Local).is_err());
    let renamed = repo.find_branch("new-name", BranchType::Local).unwrap();
    assert_eq!(renamed.get().target(), Some(fixture.head));
}

#[test]
fn branch_upstream_sets_the_local_branchs_tracking_reference() {
    let fixture = common::repository();
    fixture.repo.remote("origin", "https://example.invalid/origin.git").unwrap();
    fixture
        .repo
        .reference("refs/remotes/origin/main", fixture.head, false, "test remote branch")
        .unwrap();
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("tracked", &head_commit, false).unwrap();
    let (exit, reply) =
        json_in(&fixture.path, ["branch", "upstream", "tracked", "refs/remotes/origin/main"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.upstream", "setBranchUpstream");
    let repo = git2::Repository::open(&fixture.path).unwrap();
    let branch = repo.find_branch("tracked", BranchType::Local).unwrap();
    let upstream = branch.upstream().unwrap();
    assert_eq!(upstream.name().unwrap(), "origin/main");
}

#[test]
fn branch_list_contains_filters_to_branches_holding_the_revision() {
    let fixture = common::repository();
    let base = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch(FAST_FORWARD_BRANCH, &base, false).unwrap();
    common::commit_file(&fixture, common::TRACKED, "two\n");
    let advanced = fixture.repo.head().unwrap().target().unwrap();
    let population = fixture.repo.branches(Some(BranchType::Local)).unwrap().count();
    assert_eq!(population, 2);
    for (revision, expected) in [(fixture.head, population), (advanced, 1)] {
        let (exit, reply) =
            json_in(&fixture.path, ["branch", "list", "--contains", &revision.to_string()]);
        assert_eq!(exit, 0, "{reply}");
        assert_success(&reply, "branch.list", "branches");
        assert_eq!(reply["result"]["data"].as_array().unwrap().len(), expected);
    }
}
