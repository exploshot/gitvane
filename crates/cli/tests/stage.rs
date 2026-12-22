use crate::common;

use common::{TRACKED, json_in, repository};
use gitvane_cli::commands::stage::retry_stale_selection;
use serde_json::Value;
use shared_errors::Error;
use shared_types::{
    DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin, HunkLineSelection, HunkSelection,
};
use std::fs;
use std::path::Path;
use workspace_runtime::hunk_id::{list_hunks, resolve_refreshed_selection};

const OUTSIDE_REPO_PATH: &str = "../outside.txt";
const NEW_FILE: &str = "new.txt";
const UNMATCHED_FILE: &str = "absent.txt";
const GIT_PATHSPEC_EXIT: i32 = 128;
const EMBEDDED_PATH: &str = "scratch/deep/checkout";
const EMBEDDED_SIBLING: &str = "scratch/deep/sibling.txt";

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
fn stage_rejects_path_outside_repository() {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, ["stage", OUTSIDE_REPO_PATH]);
    assert_eq!(exit, 2);
    common::assert_failure(&reply, "validation", "invalid_input");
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
