use crate::common;

use common::{TRACKED, gv_in, json_in, repository};
use gitvane_cli::commands::stage::retry_stale_selection;
use serde_json::Value;
use shared_errors::Error;
use shared_types::{
    DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin, HunkLineSelection, HunkSelection,
};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use workspace_runtime::hunk_id::{list_hunks, resolve_refreshed_selection, resolve_selection};
use workspace_runtime::mutations::MutationResult;

const OUTSIDE_REPO_PATH: &str = "../outside.txt";
const NEW_FILE: &str = "new.txt";
const UNMATCHED_FILE: &str = "absent.txt";
const ROOT_README: &str = "README.md";
const JOINED_SEGMENT_LENGTH: usize = 130;
const SEPARATE_ARGUMENTS_HINT: &str = "pass each path as its own argument";
const GIT_PATHSPEC_EXIT: i32 = 128;
const EMBEDDED_PATH: &str = "scratch/deep/checkout";
const EMBEDDED_SIBLING: &str = "scratch/deep/sibling.txt";
const EMBEDDED_INDEX_POPULATION: usize = 3;

fn add_embedded_repository(path: &Path) -> git2::Oid {
    let nested = path.join(EMBEDDED_PATH);
    fs::create_dir_all(&nested).unwrap();
    let repo = git2::Repository::init(&nested).unwrap();
    fs::write(nested.join("inner.txt"), "inner\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("inner.txt")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "embedded", &tree, &[]).unwrap()
}

fn add_unborn_embedded_repository(path: &Path) {
    let nested = path.join(EMBEDDED_PATH);
    fs::create_dir_all(&nested).unwrap();
    git2::Repository::init(&nested).unwrap();
    fs::write(nested.join("inner.txt"), "inner\n").unwrap();
}

fn json_stage_from(directory: &Path, pathspec: &str) -> (i32, Value) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(directory)
        .args(["stage", pathspec, "--json"])
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

#[test]
fn hunk_mutations_reject_a_different_successful_mutation_result() {
    assert!(
        gitvane_cli::commands::stage::validate_hunk_result(&MutationResult::StageHunk(()), true)
            .is_err()
    );
    assert!(
        gitvane_cli::commands::stage::validate_hunk_result(&MutationResult::UnstageHunk(()), false)
            .is_err()
    );
}

fn assert_stage_success(reply: &Value, command: &str, expected_paths: &[&str]) {
    assert_eq!(reply["status"], "success", "{reply}");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["command"], command);
    let paths: Vec<&str> =
        reply["result"]["paths"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(paths, expected_paths);
}

fn indexed_paths(repo: &git2::Repository) -> Vec<String> {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index.iter().map(|entry| String::from_utf8(entry.path).unwrap()).collect()
}

#[test]
fn stage_rejects_missing_paths_argument() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["stage"]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn stage_rejects_empty_path() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["stage", ""]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn stage_rejects_path_outside_repository() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["stage", OUTSIDE_REPO_PATH]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[test]
fn stage_hints_when_a_whitespace_joined_path_exceeds_the_file_name_limit() {
    let fixture = repository();
    let directory = "a".repeat(JOINED_SEGMENT_LENGTH);
    fs::create_dir(fixture.path.join(&directory)).unwrap();
    let file = "f".repeat(JOINED_SEGMENT_LENGTH);
    let other_directory = "b".repeat(JOINED_SEGMENT_LENGTH);
    let joined = format!("{directory}/{file}.txt {other_directory}/g.txt");
    let (exit, reply) = json_in(&fixture.path, ["stage", joined.as_str()]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains(SEPARATE_ARGUMENTS_HINT), "{reply}");
}

#[test]
fn stage_adds_new_and_modified_paths_to_index() {
    let fixture = repository();
    fs::write(fixture.path.join(NEW_FILE), "new\n").unwrap();
    fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["stage", TRACKED, NEW_FILE]);
    assert_eq!(exit, 0);
    assert_stage_success(&reply, "stage", &[NEW_FILE, TRACKED]);
    let staged = indexed_paths(&fixture.repo);
    assert!(staged.iter().any(|path| path == TRACKED), "{staged:?}");
    assert!(staged.iter().any(|path| path == NEW_FILE), "{staged:?}");
}

#[test]
fn stage_resolves_paths_from_the_invocation_directory() {
    let fixture = repository();
    let nested = fixture.path.join("docs");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join(NEW_FILE), "new\n").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(&nested)
        .args(["stage", NEW_FILE, "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_stage_success(&reply, "stage", &["docs/new.txt"]);
    let staged = indexed_paths(&fixture.repo);
    let expected_population = fixture.repo.head().unwrap().peel_to_tree().unwrap().len() + 1;
    assert_eq!(staged.len(), expected_population);
    assert!(staged.iter().any(|path| path == "docs/new.txt"));
    assert!(staged.iter().any(|path| path == TRACKED));
}

#[test]
fn explicit_repository_resolves_paths_from_its_root_outside_the_repository() {
    let fixture = repository();
    let outside = tempfile::tempdir().unwrap();
    fs::write(fixture.path.join(NEW_FILE), "new\n").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(outside.path())
        .args(["--repo", fixture.path.to_str().unwrap(), "stage", NEW_FILE, "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_stage_success(&reply, "stage", &[NEW_FILE]);
    let staged = indexed_paths(&fixture.repo);
    let expected_population = fixture.repo.head().unwrap().peel_to_tree().unwrap().len() + 1;
    assert_eq!(staged.len(), expected_population);
    assert!(staged.iter().any(|path| path == NEW_FILE));
}

#[test]
fn explicit_nested_repository_directory_resolves_paths_from_that_directory() {
    let fixture = repository();
    let outside = tempfile::tempdir().unwrap();
    let nested = fixture.path.join("docs");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join(NEW_FILE), "new\n").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(outside.path())
        .arg("--repo")
        .arg(&nested)
        .args(["stage", NEW_FILE, "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_stage_success(&reply, "stage", &["docs/new.txt"]);
    let staged = indexed_paths(&fixture.repo);
    let expected_population = fixture.repo.head().unwrap().peel_to_tree().unwrap().len() + 1;
    assert_eq!(staged.len(), expected_population);
    assert!(staged.iter().any(|path| path == "docs/new.txt"));
}

#[test]
fn explicit_repository_uses_its_root_from_a_nested_invocation() {
    let fixture = repository();
    let nested = fixture.path.join("docs");
    fs::create_dir_all(&nested).unwrap();
    fs::write(fixture.path.join(ROOT_README), "root\n").unwrap();
    fs::write(nested.join(ROOT_README), "nested\n").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(&nested)
        .arg("--repo")
        .arg(&fixture.path)
        .args(["stage", ROOT_README, "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_stage_success(&reply, "stage", &[ROOT_README]);
    let staged = indexed_paths(&fixture.repo);
    let tracked_population = fixture.repo.head().unwrap().peel_to_tree().unwrap().len();
    assert!(tracked_population > 0);
    assert_eq!(staged.len(), tracked_population + 1);
    assert!(staged.iter().any(|path| path == ROOT_README));
    assert!(!staged.iter().any(|path| path == "docs/README.md"));
}

#[test]
fn stage_rejects_a_pathspec_matching_nothing() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["stage", NEW_FILE]);
    assert_eq!(exit, GIT_PATHSPEC_EXIT);
    common::assert_failure(&reply, "stage_pathspec_unmatched", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains("did not match any files"));
    let staged = indexed_paths(&fixture.repo);
    let expected_population = fixture.repo.head().unwrap().peel_to_tree().unwrap().len();
    assert!(expected_population > 0);
    assert_eq!(staged.len(), expected_population);
}

#[test]
fn stage_path_beneath_regular_file_reports_unmatched_pathspec() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["stage", "tracked.txt/child"]);
    assert_eq!(exit, GIT_PATHSPEC_EXIT, "{reply}");
    common::assert_failure(&reply, "stage_pathspec_unmatched", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains("did not match any files"));
}

#[cfg(unix)]
#[test]
fn stage_inaccessible_path_reports_unmatched_pathspec_like_stock_git() {
    let fixture = repository();
    let blocked = fixture.path.join("blocked");
    fs::create_dir(&blocked).unwrap();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["stage", "blocked/child"]);
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(exit, GIT_PATHSPEC_EXIT, "{reply}");
    common::assert_failure(&reply, "stage_pathspec_unmatched", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains("did not match any files"));
}

#[cfg(unix)]
#[test]
fn absolute_stage_path_accepts_a_symlinked_repository_prefix() {
    let fixture = repository();
    let alias = fixture.temp.path().join("repository-alias");
    std::os::unix::fs::symlink(&fixture.path, &alias).unwrap();
    fs::write(fixture.path.join(NEW_FILE), "new\n").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("stage")
        .arg(alias.join(NEW_FILE))
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_stage_success(&reply, "stage", &[NEW_FILE]);
    let staged = indexed_paths(&fixture.repo);
    let tracked_population = fixture.repo.head().unwrap().peel_to_tree().unwrap().len();
    assert!(tracked_population > 0);
    assert_eq!(staged.len(), tracked_population + 1);
}

#[cfg(unix)]
#[test]
fn stage_resolves_symlink_before_parent_component() {
    let fixture = repository();
    let target = fixture.path.join("subdir");
    fs::create_dir_all(target.join("inner")).unwrap();
    fs::write(fixture.path.join("file.txt"), "wrong\n").unwrap();
    fs::write(target.join("file.txt"), "right\n").unwrap();
    std::os::unix::fs::symlink(target.join("inner"), fixture.path.join("link")).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["stage", "link/../file.txt"]);
    assert_eq!(exit, 0, "{reply}");
    assert_stage_success(&reply, "stage", &["subdir/file.txt"]);
    let staged = indexed_paths(&fixture.repo);
    let tracked_population = fixture.repo.head().unwrap().peel_to_tree().unwrap().len();
    assert!(tracked_population > 0);
    assert_eq!(staged.len(), tracked_population + 1);
    assert!(staged.iter().any(|path| path == "subdir/file.txt"));
    assert!(!staged.iter().any(|path| path == "file.txt"));
}

#[cfg(unix)]
#[test]
fn stage_rejects_symlink_parent_component_outside_repository() {
    let fixture = repository();
    let outside = fixture.temp.path().join("outside");
    fs::create_dir_all(outside.join("inner")).unwrap();
    fs::write(outside.join("file.txt"), "outside\n").unwrap();
    fs::write(fixture.path.join("file.txt"), "wrong\n").unwrap();
    std::os::unix::fs::symlink(outside.join("inner"), fixture.path.join("link")).unwrap();

    let (exit, reply) = json_in(&fixture.path, ["stage", "link/../file.txt"]);
    assert_eq!(exit, 2, "{reply}");
    common::assert_failure(&reply, "validation", "invalid_input");
    let staged = indexed_paths(&fixture.repo);
    let tracked_population = fixture.repo.head().unwrap().peel_to_tree().unwrap().len();
    assert!(tracked_population > 0);
    assert_eq!(staged.len(), tracked_population);
    assert!(!staged.iter().any(|path| path == "file.txt"));
}

#[cfg(unix)]
#[test]
fn stage_preserves_a_symlink_file_inside_the_repository() {
    let fixture = repository();
    let link = fixture.path.join("link");
    std::os::unix::fs::symlink(TRACKED, &link).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["stage", "link"]);
    assert_eq!(exit, 0, "{reply}");
    assert_stage_success(&reply, "stage", &["link"]);
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    let expected_population = fixture.repo.head().unwrap().peel_to_tree().unwrap().len() + 1;
    assert_eq!(index.len(), expected_population);
    let entry = index.get_path(Path::new("link"), 0).unwrap();
    assert_eq!(entry.mode, 0o120000);
    assert_eq!(fixture.repo.find_blob(entry.id).unwrap().content(), TRACKED.as_bytes());
    drop(index);
    let (exit, reply) = json_in(&fixture.path, ["unstage", "link"]);
    assert_eq!(exit, 0, "{reply}");
    assert_stage_success(&reply, "unstage", &["link"]);
    let staged = indexed_paths(&fixture.repo);
    assert_eq!(staged.len(), expected_population - 1);
    assert!(!staged.iter().any(|path| path == "link"));
}

#[cfg(unix)]
#[test]
fn stage_preserves_a_symlink_file_pointing_outside_the_repository() {
    let fixture = repository();
    let outside = fixture.temp.path().join("outside.txt");
    fs::write(&outside, "outside\n").unwrap();
    std::os::unix::fs::symlink(&outside, fixture.path.join("outside-link")).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["stage", "outside-link"]);
    assert_eq!(exit, 0, "{reply}");
    assert_stage_success(&reply, "stage", &["outside-link"]);
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    let expected_population = fixture.repo.head().unwrap().peel_to_tree().unwrap().len() + 1;
    assert_eq!(index.len(), expected_population);
    let entry = index.get_path(Path::new("outside-link"), 0).unwrap();
    assert_eq!(entry.mode, 0o120000);
    assert_eq!(
        fixture.repo.find_blob(entry.id).unwrap().content(),
        outside.to_str().unwrap().as_bytes()
    );
}

#[test]
fn stage_deleted_tracked_directory_removes_its_index_entries() {
    let fixture = repository();
    let directory = fixture.path.join("gone");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("a.txt"), "a\n").unwrap();
    fs::write(directory.join("b.txt"), "b\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("gone/a.txt")).unwrap();
    index.add_path(Path::new("gone/b.txt")).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "add directory", &tree, &[&parent])
        .unwrap();
    drop(tree);
    drop(parent);
    drop(index);
    fs::remove_dir_all(directory).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["stage", "gone"]);
    assert_eq!(exit, 0, "{reply}");
    assert_stage_success(&reply, "stage", &["gone/a.txt", "gone/b.txt"]);
    let staged = indexed_paths(&fixture.repo);
    let expected_population = fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap().len();
    assert!(expected_population > 0);
    assert_eq!(staged.len(), expected_population);
    assert!(!staged.iter().any(|path| path.starts_with("gone/")));
}

#[test]
fn git_dir_stages_into_the_named_repository_from_a_foreign_worktree() {
    let selected = repository();
    let worktree = repository();
    fs::write(worktree.path.join(TRACKED), "foreign worktree\n").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(&worktree.path)
        .env("GIT_DIR", selected.repo.path())
        .env_remove("GIT_WORK_TREE")
        .args(["stage", TRACKED, "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_stage_success(&reply, "stage", &[TRACKED]);
    assert_eq!(index_blob(&selected.repo), b"foreign worktree\n");
    assert_eq!(index_blob(&worktree.repo), b"one\n");
}

#[test]
fn git_work_tree_overrides_a_directory_with_its_own_git_directory() {
    let selected = repository();
    let worktree = repository();
    let outside = tempfile::tempdir().unwrap();
    fs::write(worktree.path.join(TRACKED), "explicit worktree\n").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(outside.path())
        .env("GIT_DIR", selected.repo.path())
        .env("GIT_WORK_TREE", &worktree.path)
        .args(["stage", TRACKED, "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_stage_success(&reply, "stage", &[TRACKED]);
    assert_eq!(index_blob(&selected.repo), b"explicit worktree\n");
    assert_eq!(index_blob(&worktree.repo), b"one\n");
}

#[test]
fn git_index_file_receives_staged_changes_instead_of_the_default_index() {
    let fixture = repository();
    let alternate = fixture.temp.path().join("alternate-index");
    fs::copy(fixture.repo.path().join("index"), &alternate).unwrap();
    fs::write(fixture.path.join(TRACKED), "alternate index\n").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .env("GIT_INDEX_FILE", &alternate)
        .args(["stage", TRACKED, "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_stage_success(&reply, "stage", &[TRACKED]);
    assert_eq!(index_blob(&fixture.repo), b"one\n");
    let mut index = git2::Index::open(&alternate).unwrap();
    index.read(true).unwrap();
    let expected_population = fixture.repo.head().unwrap().peel_to_tree().unwrap().len();
    assert!(expected_population > 0);
    assert_eq!(index.len(), expected_population);
    let entry = index.get_path(Path::new(TRACKED), 0).unwrap();
    assert_eq!(fixture.repo.find_blob(entry.id).unwrap().content(), b"alternate index\n");
}

#[test]
fn stage_multiple_pathspecs_stage_nothing_when_one_is_invalid() {
    let fixture = repository();
    fs::write(fixture.path.join(NEW_FILE), "new\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["stage", NEW_FILE, UNMATCHED_FILE]);
    assert_eq!(exit, GIT_PATHSPEC_EXIT);
    common::assert_failure(&reply, "stage_pathspec_unmatched", "invalid_input");
    let staged = indexed_paths(&fixture.repo);
    assert!(!staged.iter().any(|path| path == NEW_FILE), "{staged:?}");
}

#[test]
fn stage_multiple_pathspecs_stage_nothing_when_one_matches_nothing_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join(NEW_FILE), "new\n").unwrap();
    }
    let (exit, reply) =
        json_in(&gv_fixture.path, ["stage", NEW_FILE, "does-not-exist-anywhere.txt"]);
    assert_eq!(exit, GIT_PATHSPEC_EXIT, "{reply}");
    common::assert_failure(&reply, "stage_pathspec_unmatched", "invalid_input");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", NEW_FILE, "does-not-exist-anywhere.txt"])
        .status()
        .unwrap();
    assert!(!git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(!gv_staged.iter().any(|path| path == NEW_FILE), "{gv_staged:?}");
}

#[test]
fn unstage_resets_index_entry_to_head() {
    let fixture = repository();
    fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    let (stage_exit, _) = json_in(&fixture.path, ["stage", TRACKED]);
    assert_eq!(stage_exit, 0);
    let (exit, reply) = json_in(&fixture.path, ["unstage", TRACKED]);
    assert_eq!(exit, 0);
    assert_stage_success(&reply, "unstage", &[TRACKED]);
    let head_tree = fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap();
    let head_entry = head_tree.get_path(Path::new(TRACKED)).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    let index_entry = index.get_path(Path::new(TRACKED), 0).unwrap();
    assert_eq!(index_entry.id, head_entry.id());
}

#[test]
fn unstage_with_missing_second_path_preserves_first_staged_change() {
    let fixture = repository();
    fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    let (stage_exit, _) = json_in(&fixture.path, ["stage", TRACKED]);
    assert_eq!(stage_exit, 0);
    let before = fs::read(fixture.repo.path().join("index")).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["unstage", TRACKED, UNMATCHED_FILE]);
    assert_ne!(exit, 0, "{reply}");
    assert_eq!(fs::read(fixture.repo.path().join("index")).unwrap(), before);
}

#[test]
fn unstage_multiple_paths_resets_each_index_entry() {
    let fixture = repository();
    fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    fs::write(fixture.path.join(NEW_FILE), "new\n").unwrap();
    let (stage_exit, _) = json_in(&fixture.path, ["stage", TRACKED, NEW_FILE]);
    assert_eq!(stage_exit, 0);
    let (exit, reply) = json_in(&fixture.path, ["unstage", TRACKED, NEW_FILE]);
    assert_eq!(exit, 0, "{reply}");
    assert_stage_success(&reply, "unstage", &[TRACKED, NEW_FILE]);
    let index = fixture.repo.index().unwrap();
    let head_tree = fixture.repo.find_commit(fixture.head).unwrap().tree().unwrap();
    let head_entry = head_tree.get_path(Path::new(TRACKED)).unwrap();
    assert_eq!(index.get_path(Path::new(TRACKED), 0).unwrap().id, head_entry.id());
    assert!(index.get_path(Path::new(NEW_FILE), 0).is_none());
}

#[test]
fn stage_prints_human_readable_text() {
    let fixture = repository();
    fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    let output = gv_in(&fixture.path, ["stage", TRACKED]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout, format!("Staged {TRACKED}\n"));
}

#[test]
fn unstage_prints_human_readable_text() {
    let fixture = repository();
    fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
    json_in(&fixture.path, ["stage", TRACKED]);
    let output = gv_in(&fixture.path, ["unstage", TRACKED]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout, format!("Unstaged {TRACKED}\n"));
}

fn hunk_ids(path: &Path, staged: bool) -> Vec<String> {
    let arguments =
        if staged { vec!["diff", "--staged", "--hunks"] } else { vec!["diff", "--hunks"] };
    let (exit, reply) = json_in(path, arguments);
    assert_eq!(exit, 0);
    reply["result"]["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hunk| hunk["id"].as_str().unwrap().to_owned())
        .collect()
}

fn index_blob(repo: &git2::Repository) -> Vec<u8> {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    let entry = index.get_path(Path::new(TRACKED), 0).unwrap();
    repo.find_blob(entry.id).unwrap().content().to_vec()
}

#[test]
fn stage_hunk_stages_only_one_of_two_hunks() {
    let (fixture, changed_lines) = common::two_hunk_repository();
    let ids = hunk_ids(&fixture.path, false);
    assert!(changed_lines > 0);
    assert_eq!(ids.len(), changed_lines);
    let (exit, reply) = json_in(&fixture.path, ["stage", "--hunk", &ids[0]]);
    assert_eq!(exit, 0);
    assert_stage_success(&reply, "stage", &[TRACKED]);
    let staged = hunk_ids(&fixture.path, true);
    let unstaged = hunk_ids(&fixture.path, false);
    assert!(!staged.is_empty());
    assert!(!unstaged.is_empty());
    assert_eq!(staged.len() + unstaged.len(), changed_lines);
    let content = String::from_utf8(index_blob(&fixture.repo)).unwrap();
    assert!(content.contains("changed 2\n"));
    assert!(content.contains("line 25\n"));
}

#[test]
fn stage_force_rejects_hunk_selection() {
    let (fixture, changed_lines) = common::two_hunk_repository();
    let ids = hunk_ids(&fixture.path, false);
    assert!(changed_lines > 0);
    assert!(!ids.is_empty());
    let (exit, reply) = json_in(&fixture.path, ["stage", "--force", "--hunk", &ids[0]]);
    assert_eq!(exit, 2, "{reply}");
    common::assert_failure(&reply, "validation", "invalid_input");
    assert!(hunk_ids(&fixture.path, true).is_empty());
}

#[test]
fn stale_hunk_digest_refuses_without_changing_index() {
    let (fixture, changed_lines) = common::two_hunk_repository();
    let ids = hunk_ids(&fixture.path, false);
    assert!(changed_lines > 0);
    assert_eq!(ids.len(), changed_lines);
    let before = index_blob(&fixture.repo);
    let index_path = fixture.repo.path().join("index");
    let index_before = fs::read(&index_path).unwrap();
    let path = fixture.path.join(TRACKED);
    let edited = fs::read_to_string(&path).unwrap().replace("changed 2\n", "edited again\n");
    fs::write(&path, edited).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["stage", "--hunk", &ids[0]]);
    assert_eq!(exit, 5);
    common::assert_failure(&reply, "hunk_id_stale", "conflict");
    assert_eq!(index_blob(&fixture.repo), before);
    assert_eq!(fs::read(index_path).unwrap(), index_before);
}

#[test]
fn stage_hunk_refreshes_after_an_edit_before_the_command_starts() {
    let (fixture, changed_lines) = common::two_hunk_repository();
    let initial = String::from_utf8(index_blob(&fixture.repo)).unwrap();
    let ids = hunk_ids(&fixture.path, false);
    assert!(changed_lines >= 2);
    assert_eq!(ids.len(), changed_lines);
    let path = fixture.path.join(TRACKED);
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("changed 2\n", "changed 2\nindependent insertion\n");
    fs::write(&path, &edited).unwrap();
    let refreshed_ids = hunk_ids(&fixture.path, false);
    assert_eq!(refreshed_ids.len(), ids.len());
    assert_ne!(refreshed_ids[1], ids[1]);
    let (exit, reply) = json_in(&fixture.path, ["stage", "--hunk", &ids[1]]);
    assert_eq!(exit, 0, "{reply}");
    assert_stage_success(&reply, "stage", &[TRACKED]);
    assert_eq!(index_blob(&fixture.repo), initial.replace("line 25\n", "changed 25\n").as_bytes());
    assert_eq!(fs::read_to_string(path).unwrap(), edited);
}

#[test]
fn unstage_hunk_refreshes_after_an_index_edit_before_the_command_starts() {
    let (fixture, changed_lines) = common::two_hunk_repository();
    assert_eq!(json_in(&fixture.path, ["stage", TRACKED]).0, 0);
    let ids = hunk_ids(&fixture.path, true);
    assert!(changed_lines >= 2);
    assert_eq!(ids.len(), changed_lines);
    let path = fixture.path.join(TRACKED);
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("changed 2\n", "changed 2\nindependent insertion\n");
    fs::write(&path, &edited).unwrap();
    assert_eq!(json_in(&fixture.path, ["stage", TRACKED]).0, 0);
    let refreshed_ids = hunk_ids(&fixture.path, true);
    assert_eq!(refreshed_ids.len(), ids.len());
    assert_ne!(refreshed_ids[1], ids[1]);
    let (exit, reply) = json_in(&fixture.path, ["unstage", "--hunk", &ids[1]]);
    assert_eq!(exit, 0, "{reply}");
    assert_stage_success(&reply, "unstage", &[TRACKED]);
    assert_eq!(index_blob(&fixture.repo), edited.replace("changed 25\n", "line 25\n").as_bytes());
    assert_eq!(fs::read_to_string(path).unwrap(), edited);
}

#[test]
fn malformed_hunk_id_is_invalid_input() {
    let fixture = repository();
    let before = index_blob(&fixture.repo);
    for (id, code) in [
        ("missing", "hunk_id_invalid"),
        ("tracked.txt:0:XYZ", "hunk_id_invalid"),
        ("tracked.txt:00:1234567890abcdef", "hunk_id_invalid"),
        ("tracked.txt:0:1234567890abcdef", "hunk_id_invalid"),
        ("tracked.txt:00:1234567890abcdef.1234567890abcdef", "hunk_id_invalid"),
        ("tracked.txt:0:1234567890abcdef.X234567890abcdef", "hunk_id_invalid"),
        ("tracked.txt:0:X234567890abcdef.1234567890abcdef", "hunk_id_invalid"),
        ("tracked.txt:0:1234567890abcdef.1234567890abcdef.extra", "hunk_id_invalid"),
        ("../outside:0:1234567890abcdef.1234567890abcdef", "validation"),
    ] {
        for command in ["stage", "unstage"] {
            let (exit, reply) = json_in(&fixture.path, [command, "--hunk", id]);
            assert_eq!(exit, 2);
            common::assert_failure(&reply, code, "invalid_input");
        }
    }
    assert_eq!(index_blob(&fixture.repo), before);
}

#[test]
fn unstage_hunk_reverses_stage_hunk() {
    let (fixture, changed_lines) = common::two_hunk_repository();
    let initial = index_blob(&fixture.repo);
    let ids = hunk_ids(&fixture.path, false);
    assert!(changed_lines > 0);
    assert_eq!(ids.len(), changed_lines);
    assert_eq!(json_in(&fixture.path, ["stage", "--hunk", &ids[0]]).0, 0);
    let staged = hunk_ids(&fixture.path, true);
    assert!(!staged.is_empty());
    let (exit, reply) = json_in(&fixture.path, ["unstage", "--hunk", &staged[0]]);
    assert_eq!(exit, 0);
    assert_stage_success(&reply, "unstage", &[TRACKED]);
    assert_eq!(index_blob(&fixture.repo), initial);
    assert!(hunk_ids(&fixture.path, true).is_empty());
    assert_eq!(hunk_ids(&fixture.path, false).len(), changed_lines);
}

fn tracked_directory_repository() -> common::Fixture {
    let fixture = repository();
    let nested = fixture.path.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("a.txt"), "a\n").unwrap();
    fs::write(nested.join("b.txt"), "b\n").unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new("nested/a.txt")).unwrap();
    index.add_path(Path::new("nested/b.txt")).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "add nested", &tree, &[&parent])
        .unwrap();
    drop(tree);
    drop(parent);
    drop(index);
    fixture
}

#[test]
fn glob_pathspec_stages_matches_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join("one.log"), "one\n").unwrap();
        fs::write(fixture.path.join("two.log"), "two\n").unwrap();
        fs::write(fixture.path.join("keep.txt"), "keep\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "*.log"]);
    assert_eq!(exit, 0, "{reply}");
    let mut paths: Vec<&str> =
        reply["result"]["paths"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["one.log", "two.log"]);
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "*.log"])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(!gv_staged.iter().any(|path| path == "keep.txt"));
}

#[test]
fn glob_pathspec_matching_nothing_fails_like_stock_git() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["stage", "--", "*.log"]);
    assert_eq!(exit, GIT_PATHSPEC_EXIT);
    common::assert_failure(&reply, "stage_pathspec_unmatched", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains("did not match any files"));
    let git_output = std::process::Command::new("git")
        .arg("-C")
        .arg(&fixture.path)
        .args(["add", "--", "*.log"])
        .output()
        .unwrap();
    assert!(!git_output.status.success());
    let stderr = String::from_utf8(git_output.stderr).unwrap();
    assert!(stderr.contains("did not match any files"), "{stderr}");

    let gv_fixture = repository();
    let git_fixture = repository();
    for other in [&gv_fixture, &git_fixture] {
        fs::write(other.path.join("existing.log"), "existing\n").unwrap();
        let mut index = other.repo.index().unwrap();
        index.add_path(Path::new("existing.log")).unwrap();
        index.write().unwrap();
        let tree = other.repo.find_tree(index.write_tree().unwrap()).unwrap();
        let parent = other.repo.find_commit(other.head).unwrap();
        let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
        other
            .repo
            .commit(Some("HEAD"), &signature, &signature, "add existing.log", &tree, &[&parent])
            .unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "*.log"]);
    assert_eq!(exit, 0, "{reply}");
    assert_stage_success(&reply, "stage", &[]);
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "*.log"])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
}

#[test]
fn dot_pathspec_stages_whole_repository_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join(TRACKED), "changed\n").unwrap();
        fs::write(fixture.path.join(NEW_FILE), "new\n").unwrap();
        fs::write(fixture.path.join(".gitignore"), "ignored.log\n").unwrap();
        fs::write(fixture.path.join("ignored.log"), "ignored\n").unwrap();
        let nested = fixture.path.join("nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("child.txt"), "child\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "."]);
    assert_eq!(exit, 0, "{reply}");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "."])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(gv_staged.iter().any(|path| path == NEW_FILE));
    assert!(gv_staged.iter().any(|path| path == "nested/child.txt"));
    assert!(gv_staged.iter().any(|path| path == ".gitignore"));
    assert!(!gv_staged.iter().any(|path| path == "ignored.log"));
}

#[test]
fn stage_dot_reports_typed_embedded_repository_warning_in_json_and_text() {
    let json_fixture = repository();
    fs::write(json_fixture.path.join(TRACKED), "changed\n").unwrap();
    add_embedded_repository(&json_fixture.path);
    let (exit, reply) = json_in(&json_fixture.path, ["stage", "."]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["result"]["warnings"].as_array().unwrap().len(), 1);
    assert_eq!(reply["result"]["warnings"][0]["kind"], "embedded_repository");
    assert_eq!(reply["result"]["warnings"][0]["path"], EMBEDDED_PATH);
    assert!(reply["warning"].as_str().unwrap().contains(EMBEDDED_PATH));
    let staged = indexed_paths(&json_fixture.repo);
    assert_eq!(staged.len(), 2);
    assert!(staged.iter().any(|path| path == TRACKED));
    assert!(staged.iter().any(|path| path == EMBEDDED_PATH));

    let text_fixture = repository();
    add_embedded_repository(&text_fixture.path);
    let output = gv_in(&text_fixture.path, ["stage", "."]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("warning: adding embedded git repository"), "{stderr}");
    assert!(stderr.contains(EMBEDDED_PATH), "{stderr}");
}

#[test]
fn stage_directory_pathspecs_from_root_and_subdirectories_match_git_add() {
    for (invocation, pathspec) in [("", "scratch"), ("scratch", "deep"), ("scratch/deep", ".")] {
        let gv_fixture = repository();
        let git_fixture = repository();
        let gv_head = add_embedded_repository(&gv_fixture.path);
        let git_head = add_embedded_repository(&git_fixture.path);
        for fixture in [&gv_fixture, &git_fixture] {
            fs::write(fixture.path.join(EMBEDDED_SIBLING), "sibling\n").unwrap();
            fs::write(fixture.path.join(NEW_FILE), "outside\n").unwrap();
        }
        let (exit, reply) = json_stage_from(&gv_fixture.path.join(invocation), pathspec);
        assert_eq!(exit, 0, "{reply}");
        assert_eq!(reply["status"], "success");
        let paths = reply["result"]["paths"].as_array().unwrap();
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().any(|path| path.as_str() == Some(EMBEDDED_PATH)));
        assert!(paths.iter().any(|path| path.as_str() == Some(EMBEDDED_SIBLING)));
        let warnings = reply["result"]["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0]["kind"], "embedded_repository");
        assert_eq!(warnings[0]["path"], EMBEDDED_PATH);
        let git_output = std::process::Command::new("git")
            .arg("-C")
            .arg(git_fixture.path.join(invocation))
            .args(["add", "--", pathspec])
            .output()
            .unwrap();
        assert!(git_output.status.success(), "{}", String::from_utf8_lossy(&git_output.stderr));
        assert_eq!(indexed_paths(&gv_fixture.repo), indexed_paths(&git_fixture.repo));
        for (fixture, head) in [(&gv_fixture, gv_head), (&git_fixture, git_head)] {
            let mut index = fixture.repo.index().unwrap();
            index.read(true).unwrap();
            assert_eq!(index.len(), EMBEDDED_INDEX_POPULATION);
            let embedded = index.get_path(Path::new(EMBEDDED_PATH), 0).unwrap();
            assert_eq!(embedded.mode, u32::from(git2::FileMode::Commit));
            assert_eq!(embedded.id, head);
            assert!(index.get_path(Path::new(EMBEDDED_SIBLING), 0).is_some());
            assert!(index.get_path(Path::new(NEW_FILE), 0).is_none());
        }
    }
}

#[test]
fn stage_directory_pathspecs_with_unborn_embedded_repository_return_typed_error() {
    for (invocation, pathspec) in [("scratch", "deep"), ("scratch/deep", ".")] {
        let gv_fixture = repository();
        let git_fixture = repository();
        for fixture in [&gv_fixture, &git_fixture] {
            add_unborn_embedded_repository(&fixture.path);
            fs::write(fixture.path.join(EMBEDDED_SIBLING), "sibling\n").unwrap();
        }
        let (exit, reply) = json_stage_from(&gv_fixture.path.join(invocation), pathspec);
        assert_ne!(exit, 0);
        common::assert_failure(&reply, "staging", "internal");
        assert!(reply["message"].as_str().unwrap().contains("index_add_path"));
        let git_output = std::process::Command::new("git")
            .arg("-C")
            .arg(git_fixture.path.join(invocation))
            .args(["add", "--", pathspec])
            .output()
            .unwrap();
        assert!(!git_output.status.success());
        let gv_paths = indexed_paths(&gv_fixture.repo);
        let git_paths = indexed_paths(&git_fixture.repo);
        let head_population = gv_fixture.repo.head().unwrap().peel_to_tree().unwrap().len();
        assert!(head_population > 0);
        assert_eq!(gv_paths.len(), head_population);
        assert_eq!(git_paths.len(), head_population);
        assert_eq!(gv_paths, git_paths);
    }
}

#[test]
fn subdirectory_pathspec_stages_only_that_directory_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        let nested = fixture.path.join("nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("child.txt"), "child\n").unwrap();
        fs::write(fixture.path.join(NEW_FILE), "new\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "nested"]);
    assert_eq!(exit, 0, "{reply}");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "nested"])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(gv_staged.iter().any(|path| path == "nested/child.txt"));
    assert!(!gv_staged.iter().any(|path| path == NEW_FILE));
}

#[test]
fn subdirectory_pathspec_removes_deleted_tracked_files_like_stock_git() {
    let gv_fixture = tracked_directory_repository();
    let git_fixture = tracked_directory_repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::remove_file(fixture.path.join("nested/a.txt")).unwrap();
        fs::write(fixture.path.join("nested/b.txt"), "changed\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "nested"]);
    assert_eq!(exit, 0, "{reply}");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "nested"])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(!gv_staged.iter().any(|path| path == "nested/a.txt"));
    assert!(gv_staged.iter().any(|path| path == "nested/b.txt"));
}

#[test]
fn dot_slash_prefixed_pathspec_stages_the_file_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join(NEW_FILE), "new\n").unwrap();
    }
    let dotted = format!("./{NEW_FILE}");
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", dotted.as_str()]);
    assert_eq!(exit, 0, "{reply}");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", dotted.as_str()])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(gv_staged.iter().any(|path| path == NEW_FILE));

    let gv_glob_fixture = repository();
    let git_glob_fixture = repository();
    for fixture in [&gv_glob_fixture, &git_glob_fixture] {
        fs::write(fixture.path.join("dotted.log"), "new\n").unwrap();
    }
    let dotted_glob = "./*.log";
    let (glob_exit, glob_reply) = json_in(&gv_glob_fixture.path, ["stage", "--", dotted_glob]);
    assert_eq!(glob_exit, 0, "{glob_reply}");
    let git_glob_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_glob_fixture.path)
        .args(["add", "--", dotted_glob])
        .status()
        .unwrap();
    assert!(git_glob_status.success());
    let gv_glob_staged = indexed_paths(&gv_glob_fixture.repo);
    let git_glob_staged = indexed_paths(&git_glob_fixture.repo);
    assert_eq!(gv_glob_staged, git_glob_staged);
    assert!(gv_glob_staged.iter().any(|path| path == "dotted.log"));
}

#[test]
fn pathspec_magic_matching_nothing_fails_like_stock_git() {
    let fixture = repository();
    fs::write(fixture.path.join("keep.log"), "keep\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["stage", "--", ":(glob)absent/*.log"]);
    assert_eq!(exit, GIT_PATHSPEC_EXIT, "{reply}");
    common::assert_failure(&reply, "stage_pathspec_unmatched", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains("did not match any files"), "{reply}");
}

#[test]
fn trailing_space_pathspec_stages_only_the_exact_name_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join("space "), "space\n").unwrap();
        let nested = fixture.path.join("space");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("inside.txt"), "inside\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "space "]);
    assert_eq!(exit, 0, "{reply}");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "space "])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(gv_staged.iter().any(|path| path == "space "), "{gv_staged:?}");
    assert!(!gv_staged.iter().any(|path| path == "space/inside.txt"), "{gv_staged:?}");
}

#[test]
fn hash_prefixed_pathspec_stages_the_literal_file_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join("#hash.txt"), "hash\n").unwrap();
        fs::write(fixture.path.join("other.txt"), "other\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "#hash.txt"]);
    assert_eq!(exit, 0, "{reply}");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "#hash.txt"])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(gv_staged.iter().any(|path| path == "#hash.txt"), "{gv_staged:?}");
    assert!(!gv_staged.iter().any(|path| path == "other.txt"), "{gv_staged:?}");
}

#[test]
fn bang_prefixed_pathspec_stages_the_literal_file_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join("!important.md"), "important\n").unwrap();
        fs::write(fixture.path.join("other.txt"), "other\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "!important.md"]);
    assert_eq!(exit, 0, "{reply}");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "!important.md"])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(gv_staged.iter().any(|path| path == "!important.md"), "{gv_staged:?}");
    assert!(!gv_staged.iter().any(|path| path == "other.txt"), "{gv_staged:?}");
}

#[test]
fn ignored_literal_path_is_refused_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join(".gitignore"), "secret.log\n").unwrap();
        fs::write(fixture.path.join("secret.log"), "secret\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "secret.log"]);
    assert_ne!(exit, 0, "{reply}");
    common::assert_failure(&reply, "stage_path_ignored", "refused");
    let message = reply["message"].as_str().unwrap();
    assert!(message.contains("ignored"), "{reply}");
    assert!(message.contains("secret.log"), "{reply}");

    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "secret.log"])
        .status()
        .unwrap();
    assert!(!git_status.success());

    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(!gv_staged.iter().any(|path| path == "secret.log"), "{gv_staged:?}");
}

#[test]
fn glob_naming_only_an_ignored_file_fails_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join(".gitignore"), "secret.log\n").unwrap();
        fs::write(fixture.path.join("secret.log"), "secret\n").unwrap();
    }
    let pattern = "secret.lo[g]";
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", pattern]);
    assert_eq!(exit, GIT_PATHSPEC_EXIT, "{reply}");
    common::assert_failure(&reply, "stage_pathspec_unmatched", "invalid_input");
    let git_output = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", pattern])
        .output()
        .unwrap();
    assert!(!git_output.status.success());
    assert!(String::from_utf8_lossy(&git_output.stderr).contains("did not match any files"));
    assert_eq!(indexed_paths(&gv_fixture.repo), indexed_paths(&git_fixture.repo));
}

#[test]
fn force_flag_stages_ignored_literal_path_like_stock_git_add_force() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join(".gitignore"), "secret.log\n").unwrap();
        fs::write(fixture.path.join("secret.log"), "secret\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--force", "--", "secret.log"]);
    assert_eq!(exit, 0, "{reply}");
    assert_stage_success(&reply, "stage", &["secret.log"]);
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--force", "--", "secret.log"])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(gv_staged.iter().any(|path| path == "secret.log"), "{gv_staged:?}");
}

#[test]
fn already_tracked_ignored_path_stages_without_force_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join("tracked-ignored.log"), "one\n").unwrap();
        let mut index = fixture.repo.index().unwrap();
        index.add_path(Path::new("tracked-ignored.log")).unwrap();
        index.write().unwrap();
        let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
        let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
        let parent = fixture.repo.find_commit(fixture.head).unwrap();
        fixture
            .repo
            .commit(Some("HEAD"), &signature, &signature, "track ignored file", &tree, &[&parent])
            .unwrap();
        fs::write(fixture.path.join(".gitignore"), "tracked-ignored.log\n").unwrap();
        fs::write(fixture.path.join("tracked-ignored.log"), "changed\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "tracked-ignored.log"]);
    assert_eq!(exit, 0, "{reply}");
    assert_stage_success(&reply, "stage", &["tracked-ignored.log"]);
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "tracked-ignored.log"])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
}

#[test]
fn mixed_ignored_and_normal_pathspec_refuses_atomically_unlike_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join(".gitignore"), "secret.log\n").unwrap();
        fs::write(fixture.path.join("secret.log"), "secret\n").unwrap();
        fs::write(fixture.path.join("normal.txt"), "normal\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "normal.txt", "secret.log"]);
    assert_ne!(exit, 0, "{reply}");
    common::assert_failure(&reply, "stage_path_ignored", "refused");
    let gv_staged = indexed_paths(&gv_fixture.repo);
    assert!(!gv_staged.iter().any(|path| path == "normal.txt"), "{gv_staged:?}");
    assert!(!gv_staged.iter().any(|path| path == "secret.log"), "{gv_staged:?}");

    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "normal.txt", "secret.log"])
        .status()
        .unwrap();
    assert!(!git_status.success());
    let git_staged = indexed_paths(&git_fixture.repo);
    assert!(git_staged.iter().any(|path| path == "normal.txt"), "{git_staged:?}");
    assert!(!git_staged.iter().any(|path| path == "secret.log"), "{git_staged:?}");
}

#[test]
fn directory_pathspec_holding_an_ignored_child_stages_silently_like_stock_git() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::create_dir(fixture.path.join("sub")).unwrap();
        fs::write(fixture.path.join(".gitignore"), "sub/ignored.log\n").unwrap();
        fs::write(fixture.path.join("sub/ignored.log"), "ignored\n").unwrap();
        fs::write(fixture.path.join("sub/normal.txt"), "normal\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "sub"]);
    assert_eq!(exit, 0, "{reply}");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "sub"])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(gv_staged.iter().any(|path| path == "sub/normal.txt"), "{gv_staged:?}");
    assert!(!gv_staged.iter().any(|path| path == "sub/ignored.log"), "{gv_staged:?}");
}

#[test]
fn stage_omits_staged_text_when_the_touched_set_is_empty() {
    let fixture = repository();
    fs::write(fixture.path.join("existing.log"), "existing\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["stage", "--", "existing.log"]);
    assert_eq!(exit, 0, "{reply}");
    let output = gv_in(&fixture.path, ["stage", "--", "*.log"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout, "", "{stdout:?}");
}

#[test]
fn directory_and_its_deleted_file_pathspecs_together_stage_like_stock_git() {
    let gv_fixture = tracked_directory_repository();
    let git_fixture = tracked_directory_repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::remove_file(fixture.path.join("nested/a.txt")).unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "nested", "nested/a.txt"]);
    assert_eq!(exit, 0, "{reply}");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "nested", "nested/a.txt"])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(!gv_staged.iter().any(|path| path == "nested/a.txt"), "{gv_staged:?}");
    assert!(gv_staged.iter().any(|path| path == "nested/b.txt"), "{gv_staged:?}");
}

#[test]
fn deleted_path_pathspec_given_twice_stages_like_stock_git() {
    let gv_fixture = tracked_directory_repository();
    let git_fixture = tracked_directory_repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::remove_file(fixture.path.join("nested/a.txt")).unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "nested/a.txt", "nested/a.txt"]);
    assert_eq!(exit, 0, "{reply}");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "nested/a.txt", "nested/a.txt"])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(!gv_staged.iter().any(|path| path == "nested/a.txt"), "{gv_staged:?}");
}

#[test]
fn escaped_trailing_space_pathspec_matches_the_file_without_double_escaping() {
    let gv_fixture = repository();
    let git_fixture = repository();
    for fixture in [&gv_fixture, &git_fixture] {
        fs::write(fixture.path.join("a "), "a\n").unwrap();
    }
    let (exit, reply) = json_in(&gv_fixture.path, ["stage", "--", "a\\ "]);
    assert_eq!(exit, 0, "{reply}");
    let git_status = std::process::Command::new("git")
        .arg("-C")
        .arg(&git_fixture.path)
        .args(["add", "--", "a\\ "])
        .status()
        .unwrap();
    assert!(git_status.success());
    let gv_staged = indexed_paths(&gv_fixture.repo);
    let git_staged = indexed_paths(&git_fixture.repo);
    assert_eq!(gv_staged, git_staged);
    assert!(gv_staged.iter().any(|path| path == "a "), "{gv_staged:?}");
}

fn hunk_snapshot(selection_id: &str, header: &str, addition: &str) -> DiffFile {
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some(TRACKED.to_owned()),
        new_path: Some(TRACKED.to_owned()),
        status: DiffFileStatus::Modified,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks: vec![DiffHunk {
            selection: Some(HunkSelection {
                id: selection_id.to_owned(),
                lines: HunkLineSelection::WholeHunk,
            }),
            header: header.to_owned(),
            old_start: 1,
            old_lines: 1,
            new_start: 1,
            new_lines: 1,
            lines: vec![
                DiffLine {
                    origin: DiffLineOrigin::Deletion,
                    old_lineno: Some(1),
                    new_lineno: None,
                    content: "before\n".to_owned(),
                    raw_content: b"before\n".to_vec(),
                },
                DiffLine {
                    origin: DiffLineOrigin::Addition,
                    old_lineno: None,
                    new_lineno: Some(1),
                    content: addition.to_owned(),
                    raw_content: addition.as_bytes().to_vec(),
                },
            ],
        }],
    }
}

fn snapshot_id(file: &DiffFile) -> String {
    list_hunks(std::slice::from_ref(file)).unwrap()[0].id.clone()
}

#[tokio::test]
async fn stale_selection_retries_with_the_refreshed_hunk_selection() {
    let previous = hunk_snapshot("old-selection", "@@ -1 +1 @@", "after\n");
    let refreshed = hunk_snapshot("fresh-selection", "@@ -1,1 +1,1 @@", "after\n");
    let id = snapshot_id(&previous);
    assert_ne!(id, snapshot_id(&refreshed));
    let mut reads = 0_usize;
    let mut applied = Vec::new();
    let result = retry_stale_selection(
        &id,
        || {
            let file = if reads == 0 { previous.clone() } else { refreshed.clone() };
            reads += 1;
            async move { Ok(file) }
        },
        |selection| {
            let stale = selection.id == "old-selection";
            applied.push(selection.id);
            async move { if stale { Err(Error::StaleHunkSelection.into()) } else { Ok(()) } }
        },
    )
    .await;
    assert!(result.is_ok());
    assert_eq!(reads, 2);
    assert_eq!(applied, ["old-selection", "fresh-selection"]);
}

#[tokio::test]
async fn stale_id_refreshes_when_the_first_read_is_already_fresh() {
    let previous = hunk_snapshot("old-selection", "@@ -1 +1 @@", "after\n");
    let refreshed = hunk_snapshot("fresh-selection", "@@ -1,1 +1,1 @@", "after\n");
    let id = snapshot_id(&previous);
    assert!(matches!(resolve_selection(&id, &refreshed), Err(Error::HunkIdStale { .. })));
    let mut reads = 0_usize;
    let mut applied = Vec::new();
    let result = retry_stale_selection(
        &id,
        || {
            reads += 1;
            let file = refreshed.clone();
            async move { Ok(file) }
        },
        |selection| {
            applied.push(selection.id);
            async { Ok(()) }
        },
    )
    .await;
    assert!(result.is_ok());
    assert_eq!(reads, 2);
    assert_eq!(applied, ["fresh-selection"]);
}

#[tokio::test]
async fn stale_id_does_not_refresh_again_after_the_recovered_selection_is_stale() {
    let previous = hunk_snapshot("old-selection", "@@ -1 +1 @@", "after\n");
    let refreshed = hunk_snapshot("fresh-selection", "@@ -1,1 +1,1 @@", "after\n");
    let id = snapshot_id(&previous);
    let mut reads = 0_usize;
    let mut applied = Vec::new();
    let result = retry_stale_selection(
        &id,
        || {
            reads += 1;
            let file = refreshed.clone();
            async move { Ok(file) }
        },
        |selection| {
            applied.push(selection.id);
            async { Err(Error::StaleHunkSelection.into()) }
        },
    )
    .await;
    assert_eq!(result.unwrap_err().code(), "stale_hunk_selection");
    assert_eq!(reads, 2);
    assert_eq!(applied, ["fresh-selection"]);
}

#[tokio::test]
async fn stale_id_rejects_changed_content_without_applying_when_the_first_read_is_fresh() {
    let previous = hunk_snapshot("old-selection", "@@ -1 +1 @@", "after\n");
    let refreshed = hunk_snapshot("fresh-selection", "@@ -1 +1 @@", "edited\n");
    let id = snapshot_id(&previous);
    let mut reads = 0_usize;
    let mut applied = 0_usize;
    let result = retry_stale_selection(
        &id,
        || {
            reads += 1;
            let file = refreshed.clone();
            async move { Ok(file) }
        },
        |_| {
            applied += 1;
            async { Ok(()) }
        },
    )
    .await;
    assert_eq!(result.unwrap_err().code(), Error::HunkIdStale { id }.code());
    assert_eq!(reads, 2);
    assert_eq!(applied, 0);
}

#[test]
fn refreshed_hunk_identity_rejects_moved_ambiguous_binary_and_unselectable_changes() {
    let previous = hunk_snapshot("old-selection", "@@ -1 +1 @@", "after\n");
    assert_eq!(previous.hunks.len(), 1);
    assert_eq!(previous.hunks[0].lines.len(), 2);
    let id = snapshot_id(&previous);
    let mut moved = previous.clone();
    moved.hunks[0].lines[0].old_lineno = Some(2);
    let mut ambiguous = previous.clone();
    ambiguous.hunks.push(previous.hunks[0].clone());
    let mut binary = previous.clone();
    binary.binary = true;
    let mut unselectable = previous.clone();
    unselectable.hunks[0].selection = None;
    let mut replaced = previous.clone();
    replaced.hunks[0].lines.insert(
        1,
        DiffLine {
            content: "replacement\n".to_owned(),
            raw_content: b"replacement\n".to_vec(),
            ..previous.hunks[0].lines[1].clone()
        },
    );
    for (name, file) in [
        ("moved", moved),
        ("ambiguous", ambiguous),
        ("binary", binary),
        ("unselectable", unselectable),
        ("replaced", replaced),
    ] {
        assert!(
            matches!(resolve_refreshed_selection(&id, &file), Err(Error::HunkIdStale { .. })),
            "{name}"
        );
    }
}

#[test]
fn refreshed_hunk_identity_survives_a_changed_hunk_index() {
    let previous = hunk_snapshot("old-selection", "@@ -1 +1 @@", "after\n");
    let mut listing = previous.clone();
    let mut unrelated = previous.hunks[0].clone();
    unrelated.old_start = 10;
    unrelated.lines[0].old_lineno = Some(10);
    listing.hunks.insert(0, unrelated);
    let entries = list_hunks(&[listing]).unwrap();
    assert_eq!(entries.len(), 2);
    let id = &entries[1].id;
    assert!(matches!(resolve_selection(id, &previous), Err(Error::HunkIdStale { .. })));
    assert_eq!(resolve_refreshed_selection(id, &previous).unwrap().id, "old-selection");
}

#[tokio::test]
async fn changed_hunk_refuses_a_second_mutation() {
    let previous = hunk_snapshot("old-selection", "@@ -1 +1 @@", "after\n");
    let refreshed = hunk_snapshot("fresh-selection", "@@ -1 +1 @@", "edited\n");
    let id = snapshot_id(&previous);
    let mut reads = 0_usize;
    let mut applied = Vec::new();
    let result = retry_stale_selection(
        &id,
        || {
            let file = if reads == 0 { previous.clone() } else { refreshed.clone() };
            reads += 1;
            async move { Ok(file) }
        },
        |selection| {
            applied.push(selection.id);
            async { Err(Error::StaleHunkSelection.into()) }
        },
    )
    .await;
    assert_eq!(result.unwrap_err().code(), Error::HunkIdStale { id }.code());
    assert_eq!(reads, 2);
    assert_eq!(applied, ["old-selection"]);
}

#[tokio::test]
async fn persistently_stale_selection_is_surfaced_after_one_retry() {
    let previous = hunk_snapshot("old-selection", "@@ -1 +1 @@", "after\n");
    let refreshed = hunk_snapshot("fresh-selection", "@@ -1,1 +1,1 @@", "after\n");
    let id = snapshot_id(&previous);
    let mut reads = 0_usize;
    let mut applied = Vec::new();
    let result = retry_stale_selection(
        &id,
        || {
            let file = if reads == 0 { previous.clone() } else { refreshed.clone() };
            reads += 1;
            async move { Ok(file) }
        },
        |selection| {
            applied.push(selection.id);
            async { Err(Error::StaleHunkSelection.into()) }
        },
    )
    .await;
    assert_eq!(result.unwrap_err().code(), "stale_hunk_selection");
    assert_eq!(reads, 2);
    assert_eq!(applied, ["old-selection", "fresh-selection"]);
}

#[tokio::test]
async fn non_stale_failures_are_not_retried() {
    let previous = hunk_snapshot("old-selection", "@@ -1 +1 @@", "after\n");
    let id = snapshot_id(&previous);
    let mut reads = 0_usize;
    let mut applied = 0_usize;
    let result = retry_stale_selection(
        &id,
        || {
            reads += 1;
            let file = previous.clone();
            async move { Ok(file) }
        },
        |_| {
            applied += 1;
            async { Err(Error::HunkIdInvalid.into()) }
        },
    )
    .await;
    assert_eq!(result.unwrap_err().code(), Error::HunkIdInvalid.code());
    assert_eq!(reads, 1);
    assert_eq!(applied, 1);
}
