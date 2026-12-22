use crate::common;

use clap::Parser;
use common::{assert_failure, assert_success, create_contained_branch, gv_in, json_in};
use git2::BranchType;
use gitvane_cli::commands::branch::{BranchCommand, HygieneCommand};
use gitvane_cli::{Cli, Command as CliCommand};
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
fn branch_fast_forward_explicit_target_and_no_op() {
    let (fixture, advanced) = fast_forward_fixture();
    let (exit, reply) = json_in(
        &fixture.path,
        ["branch", "fast-forward", FAST_FORWARD_BRANCH, FAST_FORWARD_TARGET],
    );
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.fast-forward", "fastForwardBranch");
    let (exit, reply) = json_in(
        &fixture.path,
        ["branch", "fast-forward", FAST_FORWARD_BRANCH, FAST_FORWARD_TARGET],
    );
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.fast-forward", "fastForwardBranch");
    assert_eq!(reply["result"]["data"]["upToDate"], true);
    assert_eq!(
        fixture.repo.find_branch(FAST_FORWARD_BRANCH, BranchType::Local).unwrap().get().target(),
        Some(advanced)
    );
}

#[test]
fn branch_fast_forward_without_target_or_upstream_is_typed_failure() {
    let (fixture, _) = fast_forward_fixture();
    let (exit, reply) = json_in(&fixture.path, ["branch", "fast-forward", FAST_FORWARD_BRANCH]);
    assert_eq!(exit, 4);
    assert_failure(&reply, "branch_fast_forward_refused", "refused");
}

fn upstream_matches_git(target: &str, remote_target: bool) {
    let stock = common::repository();
    let gv = common::repository();
    for fixture in [&stock, &gv] {
        let commit = fixture.repo.find_commit(fixture.head).unwrap();
        fixture.repo.branch("base", &commit, false).unwrap();
        fixture.repo.branch("tracked", &commit, false).unwrap();
        if remote_target {
            fixture.repo.remote("origin", "https://example.invalid/origin.git").unwrap();
            fixture
                .repo
                .reference("refs/remotes/origin/main", fixture.head, false, "fixture")
                .unwrap();
        }
    }
    let stock_head = stock.repo.head().unwrap().target();
    let gv_head = gv.repo.head().unwrap().target();
    let stock_result = Command::new("git")
        .arg("branch")
        .arg(format!("--set-upstream-to={target}"))
        .arg("tracked")
        .current_dir(&stock.path)
        .output()
        .unwrap();
    let (gv_exit, reply) = json_in(&gv.path, ["branch", "upstream", "tracked", target]);
    assert_eq!(gv_exit, stock_result.status.code().unwrap());
    assert_success(&reply, "branch.upstream", "setBranchUpstream");
    let stock_branch = stock.repo.find_branch("tracked", BranchType::Local).unwrap();
    let gv_branch = gv.repo.find_branch("tracked", BranchType::Local).unwrap();
    assert_eq!(
        gv_branch.upstream().unwrap().get().name().unwrap(),
        stock_branch.upstream().unwrap().get().name().unwrap()
    );
    let stock_config = stock.repo.config().unwrap();
    let gv_config = gv.repo.config().unwrap();
    assert_eq!(
        gv_config.get_string("branch.tracked.remote").unwrap(),
        stock_config.get_string("branch.tracked.remote").unwrap()
    );
    assert_eq!(
        gv_config.get_string("branch.tracked.merge").unwrap(),
        stock_config.get_string("branch.tracked.merge").unwrap()
    );
    assert_eq!(stock.repo.head().unwrap().target(), stock_head);
    assert_eq!(gv.repo.head().unwrap().target(), gv_head);
}

#[test]
fn branch_upstream_local_target_matches_git() {
    upstream_matches_git("base", false);
}

#[test]
fn branch_upstream_short_remote_target_matches_git() {
    upstream_matches_git("origin/main", true);
}

#[test]
fn branch_list_reports_a_population_of_local_branches() {
    let fixture = common::repository();
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("second", &head_commit, false).unwrap();
    let expected_population = fixture.repo.branches(Some(BranchType::Local)).unwrap().count();
    assert!(expected_population >= 2);
    let (exit, reply) = json_in(&fixture.path, ["branch", "list"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.list", "branches");
    let branches = reply["result"]["data"].as_array().unwrap();
    assert_eq!(branches.len(), expected_population);
    assert!(branches.iter().any(|branch| branch["name"] == "second"));
}

#[test]
fn branch_create_without_start_uses_head() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["branch", "create", "feature"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.create", "createBranch");
    let repo = git2::Repository::open(&fixture.path).unwrap();
    let branch = repo.find_branch("feature", BranchType::Local).unwrap();
    assert_eq!(branch.get().target(), Some(fixture.head));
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
fn branch_create_with_start_resolves_an_existing_branch_name() {
    let fixture = common::repository();
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("base", &head_commit, false).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["branch", "create", "derived", "--start", "base"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.create", "createBranch");
    let repo = git2::Repository::open(&fixture.path).unwrap();
    let branch = repo.find_branch("derived", BranchType::Local).unwrap();
    assert_eq!(branch.get().target(), Some(fixture.head));
}

#[test]
fn branch_create_with_a_literal_oid_start_point_is_accepted() {
    let fixture = common::repository();
    let start = fixture.head.to_string();
    let (exit, reply) = json_in(&fixture.path, ["branch", "create", "from-oid", "--start", &start]);
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.create", "createBranch");
    let repo = git2::Repository::open(&fixture.path).unwrap();
    let branch = repo.find_branch("from-oid", BranchType::Local).unwrap();
    assert_eq!(branch.get().target(), Some(fixture.head));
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
fn branch_create_checkout_failure_reports_the_created_branch_as_partial_action() {
    let fixture = common::repository();
    let original_branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    std::fs::write(fixture.path.join(common::TRACKED), "committed change\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(std::path::Path::new(common::TRACKED)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "advance", &tree, &[&parent])
        .unwrap();
    std::fs::write(fixture.path.join(common::TRACKED), "modified\n").unwrap();
    let start = fixture.head.to_string();
    let (exit, reply) =
        json_in(&fixture.path, ["branch", "create", "partial", "--start", &start, "--checkout"]);
    assert_ne!(exit, 0);
    assert_eq!(reply["status"], "failure");
    assert!(
        reply["message"].as_str().unwrap().contains("created branch; checkout did not complete")
    );
    let repo = git2::Repository::open(&fixture.path).unwrap();
    assert!(repo.find_branch("partial", BranchType::Local).is_ok());
    assert_eq!(repo.head().unwrap().shorthand().unwrap(), original_branch);
}

#[test]
fn branch_merged_reports_ancestry_and_exit_status() {
    let fixture = common::repository();
    create_contained_branch(&fixture, "landed");
    let ahead = common::commit_on(&fixture.repo, "refs/heads/ahead", &[fixture.head], "ahead");
    let (exit, reply) =
        json_in(&fixture.path, ["branch", "merged", "--into", "HEAD", "landed", "ahead"]);
    assert_eq!(exit, 1, "{reply}");
    let rows = reply["result"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["branchName"], "landed");
    assert_eq!(rows[0]["merged"], true);
    assert_eq!(rows[1]["branchName"], "ahead");
    assert_eq!(rows[1]["merged"], false);
    let (exit, reply) =
        json_in(&fixture.path, ["branch", "merged", "--into", &ahead.to_string(), "ahead"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"][0]["merged"], true);
    let (exit, reply) = json_in(&fixture.path, ["branch", "merged", "--into", "HEAD"]);
    assert_eq!(exit, 1, "{reply}");
    let population = fixture.repo.branches(Some(BranchType::Local)).unwrap().count();
    assert!(population >= 3);
    assert_eq!(reply["result"].as_array().unwrap().len(), population);
    let (exit, _) =
        json_in(&fixture.path, ["branch", "merged", "--into", "HEAD", "missing-branch"]);
    assert_ne!(exit, 0);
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

#[test]
fn branch_delete_of_an_unknown_branch_is_not_found() {
    let fixture = common::repository();
    let stock_result = Command::new("git")
        .args(["branch", "-d", "does-not-exist"])
        .current_dir(&fixture.path)
        .output()
        .unwrap();
    assert!(!stock_result.status.success());
    let (exit, reply) = json_in(&fixture.path, ["branch", "delete", "does-not-exist"]);
    assert_eq!(exit, 3);
    assert_failure(&reply, "git_ref_not_found", "not_found");
    assert!(reply["message"].as_str().unwrap().contains("does-not-exist"));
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
fn branch_hygiene_parses_cleanup_opt_in_and_removal_subcommand() {
    let cleanup =
        Cli::try_parse_from(["gv", "branch", "hygiene", "--cleanup", "--include-ignored"]).unwrap();
    assert!(matches!(
        cleanup.command,
        CliCommand::Branch {
            command: BranchCommand::Hygiene {
                command: None,
                cleanup: true,
                include_ignored: true,
                ..
            }
        }
    ));

    let removal =
        Cli::try_parse_from(["gv", "branch", "hygiene", "remove", "HEAD", "{}", "--yes"]).unwrap();
    assert!(matches!(
        removal.command,
        CliCommand::Branch {
            command: BranchCommand::Hygiene {
                command: Some(HygieneCommand::Remove { yes: true, .. }),
                cleanup: false,
                include_ignored: false,
                ..
            }
        }
    ));
}

#[test]
fn branch_hygiene_cleanup_defaults_to_head() {
    let fixture = common::repository();
    create_contained_branch(&fixture, "landed-without-base");
    let (exit, report) =
        hygiene_json_in(&fixture.path, ["branch", "hygiene", "--cleanup", "--dry-run"]);
    assert_eq!(exit, 0, "{report}");
    assert_eq!(report["result"]["report"]["baseRef"], "HEAD");
    let planned = report["result"]["planned"].as_array().unwrap();
    assert!(!planned.is_empty());
    assert!(planned.iter().any(|change| change["branchName"] == "landed-without-base"));
    assert!(fixture.repo.find_branch("landed-without-base", BranchType::Local).is_ok());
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
    let cause = format!("{padding}{CLEANUP_HOOK_CAUSE}{padding}");
    let hook_stdout = format!("{padding}{CLEANUP_HOOK_STDOUT}{padding}");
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
        assert!(detail.contains(&cause), "{detail}");
        assert!(detail.contains(&hook_stdout), "{detail}");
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
        assert!(stdout.contains(&cause), "{stdout}");
        assert!(stdout.contains(&hook_stdout), "{stdout}");
        assert!(stdout.contains("Removed branch landed-second"), "{stdout}");
        assert!(stdout.contains("Removed branch landed-third"), "{stdout}");
        assert_eq!(stdout.lines().filter(|line| line.contains("branch landed-")).count(), 3);
    }
    assert!(fixture.repo.find_branch("landed-first", BranchType::Local).is_ok());
    assert!(fixture.repo.find_branch("landed-second", BranchType::Local).is_err());
    assert!(fixture.repo.find_branch("landed-third", BranchType::Local).is_err());
}

#[test]
fn branch_hygiene_plain_lists_each_json_entry_with_its_verdict_and_newline() {
    let fixture = common::repository();
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("landed-topic", &head_commit, false).unwrap();
    create_unmerged_branch(&fixture, "diverged-topic");
    let base = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let local_count = fixture.repo.branches(Some(BranchType::Local)).unwrap().count();
    assert!(local_count >= 3);
    assert_eq!(local_count, 3);

    let (json_exit, reply) = json_in(&fixture.path, ["branch", "hygiene", "--base", &base]);
    assert_eq!(json_exit, 0, "{reply}");
    let entries = reply["result"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), local_count - 1);

    let output = gv_in(&fixture.path, ["branch", "hygiene", "--base", &base]);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.ends_with('\n'));
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), entries.len() + 2);
    assert_eq!(lines[0], "Branch hygiene");
    assert!(lines[1].contains("BRANCH"));
    assert!(lines[1].contains("VERDICT"));
    assert!(lines[1].contains("SINCE FORK"));
    assert!(lines[1].contains("WORKTREE"));
    assert!(lines[1].contains("DIRTY"));
    for (line, entry) in lines[2..].iter().zip(entries) {
        let branch = entry["branchName"].as_str().unwrap();
        let verdict = entry["verdict"]["kind"].as_str().unwrap();
        let columns = line.split_whitespace().collect::<Vec<_>>();
        assert_eq!(columns[0], branch);
        assert_eq!(columns[1], verdict);
        assert!(entry.get("worktreePath").is_some());
        assert!(entry.get("worktreeDirty").is_some());
    }
    assert_eq!(entries[0]["branchName"], "diverged-topic");
    assert_eq!(entries[0]["verdict"]["kind"], "diverged");
    assert_eq!(entries[1]["branchName"], "landed-topic");
    assert_eq!(entries[1]["verdict"]["kind"], "landed");
    assert!(entries[1]["commitsSinceFork"].is_null());
    assert!(lines[3].contains('—'));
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
fn branch_hygiene_cleanup_reports_unavailable_bytes_for_missing_worktree() {
    let fixture = common::repository();
    create_contained_branch(&fixture, "landed-missing");
    let worktree = fixture.temp.path().join("landed-missing-worktree");
    let worktree_text = worktree.to_str().unwrap();
    let (add_exit, add_reply) =
        json_in(&fixture.path, ["worktree", "add", worktree_text, "--branch", "landed-missing"]);
    assert_eq!(add_exit, 0, "{add_reply}");
    std::fs::remove_dir_all(&worktree).unwrap();
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 1);

    let (exit, reply) =
        hygiene_json_in(&fixture.path, ["branch", "hygiene", "--cleanup", "--base", "HEAD"]);

    assert_eq!(exit, 0, "{reply}");
    let removed = reply["result"]["removed"].as_array().unwrap();
    assert!(removed.len() >= 2);
    assert!(removed.iter().any(|change| change["kind"] == "worktree"
        && change["worktreePath"] == worktree_text
        && change.get("logicalBytesEstimate") == Some(&serde_json::Value::Null)));
    assert!(
        removed
            .iter()
            .any(|change| change["kind"] == "branch" && change["branchName"] == "landed-missing")
    );
    assert!(fixture.repo.find_branch("landed-missing", BranchType::Local).is_err());
}

#[test]
fn branch_hygiene_cleanup_plain_text_reports_unavailable_bytes_for_missing_worktree() {
    let fixture = common::repository();
    create_contained_branch(&fixture, "landed-missing");
    let worktree = fixture.temp.path().join("landed-missing-worktree");
    let worktree_text = worktree.to_str().unwrap();
    let (add_exit, add_reply) =
        json_in(&fixture.path, ["worktree", "add", worktree_text, "--branch", "landed-missing"]);
    assert_eq!(add_exit, 0, "{add_reply}");
    std::fs::remove_dir_all(&worktree).unwrap();
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 1);

    let output = hygiene_gv_in(&fixture.path, ["branch", "hygiene", "--cleanup", "--base", "HEAD"]);

    assert_eq!(output.status.code(), Some(0));
    let human = String::from_utf8(output.stdout).unwrap();
    assert!(
        human.contains(&format!("Removed worktree {worktree_text} (logical bytes unavailable)"))
    );
}

#[test]
fn branch_hygiene_cleanup_json_reports_planned_removed_skipped_and_current_state() {
    let fixture = common::repository();
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("landed-clean", &head_commit, false).unwrap();
    create_contained_branch(&fixture, "landed-dirty");
    let dirty_path = fixture.temp.path().join("dirty-worktree");
    let dirty_path_text = dirty_path.to_str().unwrap();
    let (add_exit, add_reply) =
        json_in(&fixture.path, ["worktree", "add", dirty_path_text, "--branch", "landed-dirty"]);
    assert_eq!(add_exit, 0, "{add_reply}");
    std::fs::write(dirty_path.join("untracked.txt"), "dirty\n").unwrap();
    let branch_population = fixture.repo.branches(Some(BranchType::Local)).unwrap().count();
    assert!(branch_population >= 3);

    let (dry_exit, dry_reply) = hygiene_json_in(
        &fixture.path,
        ["branch", "hygiene", "--cleanup", "--base", "HEAD", "--dry-run"],
    );
    assert_eq!(dry_exit, 0, "{dry_reply}");
    let dry = &dry_reply["result"];
    let planned = dry["planned"].as_array().unwrap();
    assert!(!planned.is_empty());
    assert!(
        planned
            .iter()
            .any(|change| change["kind"] == "branch" && change["branchName"] == "landed-clean")
    );
    assert!(dry["removed"].as_array().unwrap().is_empty());
    assert!(
        dry["report"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["branchName"] == "landed-clean")
    );

    let (exit, reply) =
        hygiene_json_in(&fixture.path, ["branch", "hygiene", "--cleanup", "--base", "HEAD"]);
    assert_eq!(exit, 0, "{reply}");
    let result = &reply["result"];
    let removed = result["removed"].as_array().unwrap();
    let skipped = result["skipped"].as_array().unwrap();
    let report = result["report"]["entries"].as_array().unwrap();
    assert!(!removed.is_empty());
    assert!(!skipped.is_empty());
    assert!(!report.is_empty());
    assert!(
        removed
            .iter()
            .any(|change| change["kind"] == "branch" && change["branchName"] == "landed-clean")
    );
    assert!(
        skipped
            .iter()
            .any(|skip| skip["branchName"] == "landed-dirty" && skip["reason"] == "dirty")
    );
    assert!(result["planned"].as_array().unwrap().is_empty());
    assert!(!report.iter().any(|entry| entry["branchName"] == "landed-clean"));
    assert!(report.iter().any(|entry| entry["branchName"] == "landed-dirty"));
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
fn human_table_lists_branches() {
    let fixture = common::repository();
    let human = gv_in(&fixture.path, ["branch", "list"]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.starts_with("Branches\nKIND"));
}

#[test]
fn human_branch_list_reports_ahead_and_behind_counts() {
    let fixture = common::repository();
    let repo = &fixture.repo;
    repo.remote("origin", "https://example.invalid/origin.git").unwrap();
    repo.reference("refs/remotes/origin/main", fixture.head, false, "test remote branch").unwrap();
    let base = repo.find_commit(fixture.head).unwrap();
    let tree = base.tree().unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    let mut branch = repo.branch("ab-repro", &base, false).unwrap();
    branch.set_upstream(Some("origin/main")).unwrap();
    let first = repo
        .commit(Some("refs/heads/ab-repro"), &signature, &signature, "local one", &tree, &[&base])
        .unwrap();
    let first = repo.find_commit(first).unwrap();
    repo.commit(Some("refs/heads/ab-repro"), &signature, &signature, "local two", &tree, &[&first])
        .unwrap();
    repo.commit(
        Some("refs/remotes/origin/main"),
        &signature,
        &signature,
        "remote one",
        &tree,
        &[&base],
    )
    .unwrap();

    let expected_population = repo.branches(None).unwrap().count();
    assert!(expected_population >= 3);
    let (exit, reply) = json_in(&fixture.path, ["branch", "list"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "branch.list", "branches");
    let branches = reply["result"]["data"].as_array().unwrap();
    assert_eq!(branches.len(), expected_population);
    let tracked = branches.iter().find(|branch| branch["name"] == "ab-repro").unwrap();
    assert_eq!(tracked["ahead"], 2);
    assert_eq!(tracked["behind"], 1);

    let human = gv_in(&fixture.path, ["branch", "list"]);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8(human.stdout).unwrap();
    let headers: Vec<_> = text.lines().nth(1).unwrap().split_whitespace().collect();
    assert_eq!(headers, ["KIND", "NAME", "TARGET", "UPSTREAM", "AHEAD", "BEHIND"]);
    let rows: Vec<_> =
        text.lines().skip(2).map(|line| line.split_whitespace().collect::<Vec<_>>()).collect();
    assert_eq!(rows.len(), expected_population);
    assert!(rows.iter().all(|row| row.len() == headers.len()));
    let tracked_row = rows.iter().find(|row| row[1] == "ab-repro").unwrap();
    assert_eq!(tracked_row[3], "origin/main");
    assert_eq!(tracked_row[4], tracked["ahead"].as_u64().unwrap().to_string());
    assert_eq!(tracked_row[5], tracked["behind"].as_u64().unwrap().to_string());
}

#[test]
fn branch_create_accepts_unique_abbreviated_oid() {
    const ABBREVIATION_LENGTH: usize = 8;
    let fixture = common::repository();
    let start = fixture.head.to_string();
    let abbreviation = &start[..ABBREVIATION_LENGTH];
    let (exit, reply) =
        json_in(&fixture.path, ["branch", "create", "from-short", "--start", abbreviation]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "branch.create", "createBranch");
    let branch = fixture.repo.find_branch("from-short", BranchType::Local).unwrap();
    assert_eq!(branch.get().target(), Some(fixture.head));
}

#[test]
fn branch_create_refuses_ambiguous_abbreviated_oid() {
    use std::collections::HashMap;
    const ABBREVIATION_LENGTH: usize = 4;
    const MAX_BLOBS: usize = 20_000;
    let fixture = common::repository();
    let mut prefixes = HashMap::new();
    let mut ambiguous = None;
    for number in 0..MAX_BLOBS {
        let oid = fixture.repo.blob(number.to_string().as_bytes()).unwrap();
        let full = oid.to_string();
        let prefix = full[..ABBREVIATION_LENGTH].to_owned();
        if let Some(previous) = prefixes.insert(prefix.clone(), oid)
            && previous != oid
        {
            ambiguous = Some(prefix);
            break;
        }
    }
    assert!(prefixes.len() >= 2);
    let abbreviation = ambiguous.expect("test fixture must contain an ambiguous abbreviation");
    assert_eq!(
        fixture.repo.revparse_single(&abbreviation).unwrap_err().code(),
        git2::ErrorCode::Ambiguous
    );
    let (exit, reply) =
        json_in(&fixture.path, ["branch", "create", "ambiguous", "--start", &abbreviation]);
    assert_eq!(exit, 2, "{reply}");
    assert_failure(&reply, "revision_ambiguous", "invalid_input");
    assert!(fixture.repo.find_branch("ambiguous", BranchType::Local).is_err());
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
