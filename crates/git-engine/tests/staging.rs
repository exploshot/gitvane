use crate::common;

use std::path::{Path, PathBuf};

use common::{commit_all, scratch_repo_path, write_file};
use git2::Repository;
use shared_types::{DiffFileStatus, DiffLineOrigin};
use test_support::stage;

const EXPECTED_UNSTAGED_HUNK_COUNT: usize = 2;
const EXPECTED_STAGED_HUNK_COUNT_AFTER_PARTIAL_STAGE: usize = 1;
const EXPECTED_REMAINING_UNSTAGED_HUNK_COUNT: usize = 1;
const LINE_COUNT: usize = 20;

struct Fixture {
    path: PathBuf,
    repo: Repository,
    unselected_entry: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(std::fs::read(self.path.join("sentinel.txt")).unwrap(), b"sentinel\xff");
        assert_eq!(sentinel_entry(&self.repo), self.unselected_entry);
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn numbered_lines() -> String {
    (1..=LINE_COUNT).map(|n| format!("line{n}\n")).collect()
}

fn build_multi_hunk_fixture(name: &str) -> Fixture {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");

    std::fs::write(path.join("sentinel.txt"), b"sentinel\xff").unwrap();
    stage(&repo, "sentinel.txt");
    write_file(&path, "a.txt", numbered_lines());
    stage(&repo, "a.txt");
    commit_all(&repo, "initial commit", None);

    let mut lines: Vec<String> = (1..=LINE_COUNT).map(|n| format!("line{n}")).collect();
    lines[1] = "line2-changed".to_string();
    lines[14] = "line15-changed".to_string();
    let modified = lines.into_iter().map(|line| format!("{line}\n")).collect::<String>();
    write_file(&path, "a.txt", &modified);

    Fixture { unselected_entry: sentinel_entry(&repo), path, repo }
}

fn build_missing_newline_fixture(name: &str) -> Fixture {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");

    std::fs::write(path.join("sentinel.txt"), b"sentinel\xff").unwrap();
    stage(&repo, "sentinel.txt");
    write_file(&path, "a.txt", "first\nsecond");
    stage(&repo, "a.txt");
    commit_all(&repo, "initial commit", None);

    write_file(&path, "a.txt", "first\nsecond-changed");

    Fixture { unselected_entry: sentinel_entry(&repo), path, repo }
}

fn repo_path_str(fixture: &Fixture) -> &str {
    fixture.path.to_str().expect("scratch path must be valid utf8")
}

fn count_hunks(files: &[shared_types::DiffFile]) -> usize {
    files.iter().map(|file| file.hunks.len()).sum()
}

fn index_file_content(repo_path: &Path, path: &str) -> Vec<u8> {
    let repo = Repository::open(repo_path).expect("repository must be reopenable");
    let index = repo.index().expect("index must be readable");
    let entry = index.get_path(Path::new(path), 0).expect("index entry must exist");
    let blob = repo.find_blob(entry.id).expect("index blob must be readable");
    blob.content().to_vec()
}

#[test]
fn stage_hunk_preserves_a_missing_final_newline() {
    let fixture = build_missing_newline_fixture("stage-hunk-missing-final-newline");
    let repo_path = repo_path_str(&fixture);

    let unstaged = git_engine::get_diff(repo_path, &shared_types::DiffTarget::WorkdirToIndex)
        .expect("diff must parse");
    let file = unstaged
        .iter()
        .find(|file| file.new_path.as_deref() == Some("a.txt"))
        .expect("a.txt must appear in the workdir diff");
    let hunk = file.hunks.first().expect("a.txt must have one hunk");

    git_engine::stage_hunk(repo_path, hunk.selection.as_ref().expect("selection"))
        .expect("stage_hunk must succeed");

    assert_eq!(index_file_content(&fixture.path, "a.txt"), b"first\nsecond-changed");
}

#[test]
fn discard_hunk_preserves_a_missing_final_newline() {
    let fixture = build_missing_newline_fixture("discard-hunk-missing-final-newline");
    let repo_path = repo_path_str(&fixture);

    let unstaged = git_engine::get_diff(repo_path, &shared_types::DiffTarget::WorkdirToIndex)
        .expect("diff must parse");
    let file = unstaged
        .iter()
        .find(|file| file.new_path.as_deref() == Some("a.txt"))
        .expect("a.txt must appear in the workdir diff");
    let hunk = file.hunks.first().expect("a.txt must have one hunk");

    git_engine::discard_hunk(repo_path, hunk.selection.as_ref().expect("selection"), false)
        .expect("discard_hunk must succeed");

    let content = std::fs::read(fixture.path.join("a.txt")).expect("workdir file must be readable");
    assert_eq!(content, b"first\nsecond");
}

#[test]
fn stage_hunk_moves_only_the_selected_hunk_into_the_index() {
    let fixture = build_multi_hunk_fixture("stage-hunk");
    let repo_path = repo_path_str(&fixture);

    let unstaged_before =
        git_engine::get_diff(repo_path, &shared_types::DiffTarget::WorkdirToIndex)
            .expect("diff must parse");
    let unstaged_hunk_count = count_hunks(&unstaged_before);
    assert!(unstaged_hunk_count >= 1, "expected at least one unstaged hunk, got 0");
    assert_eq!(
        unstaged_hunk_count, EXPECTED_UNSTAGED_HUNK_COUNT,
        "unexpected unstaged hunk count before staging"
    );

    let file = unstaged_before
        .iter()
        .find(|file| file.new_path.as_deref() == Some("a.txt"))
        .expect("a.txt must appear in the workdir diff");
    assert_eq!(file.status, DiffFileStatus::Modified);

    let first_hunk = file.hunks.first().expect("a.txt must have at least one hunk");
    git_engine::stage_hunk(repo_path, first_hunk.selection.as_ref().expect("selection"))
        .expect("stage_hunk must succeed");

    let staged_after = git_engine::get_diff(repo_path, &shared_types::DiffTarget::IndexToHead)
        .expect("diff must parse");
    let staged_hunk_count = count_hunks(&staged_after);
    assert!(staged_hunk_count >= 1, "expected the staged hunk to appear in the index diff, got 0");
    assert_eq!(
        staged_hunk_count, EXPECTED_STAGED_HUNK_COUNT_AFTER_PARTIAL_STAGE,
        "unexpected staged hunk count after partial stage"
    );

    let remaining_unstaged =
        git_engine::get_diff(repo_path, &shared_types::DiffTarget::WorkdirToIndex)
            .expect("diff must parse");
    let remaining_hunk_count = count_hunks(&remaining_unstaged);
    assert!(remaining_hunk_count >= 1, "expected the second hunk to remain unstaged, got 0");
    assert_eq!(
        remaining_hunk_count, EXPECTED_REMAINING_UNSTAGED_HUNK_COUNT,
        "unexpected remaining unstaged hunk count"
    );

    let staged_file = staged_after
        .iter()
        .find(|file| file.new_path.as_deref() == Some("a.txt"))
        .expect("a.txt must appear in the staged diff");
    let staged_additions: Vec<&str> = staged_file
        .hunks
        .iter()
        .flat_map(|hunk| hunk.lines.iter())
        .filter(|line| line.origin == DiffLineOrigin::Addition)
        .map(|line| line.content.trim_end())
        .collect();
    assert_eq!(staged_additions, vec!["line2-changed"], "unexpected staged content");

    let remaining_file = remaining_unstaged
        .iter()
        .find(|file| file.new_path.as_deref() == Some("a.txt"))
        .expect("a.txt must appear in the remaining unstaged diff");
    let remaining_additions: Vec<&str> = remaining_file
        .hunks
        .iter()
        .flat_map(|hunk| hunk.lines.iter())
        .filter(|line| line.origin == DiffLineOrigin::Addition)
        .map(|line| line.content.trim_end())
        .collect();
    assert_eq!(
        remaining_additions,
        vec!["line15-changed"],
        "unexpected remaining unstaged content"
    );
}

#[test]
fn unstage_hunk_reverts_only_the_selected_hunk_in_the_index() {
    let fixture = build_multi_hunk_fixture("unstage-hunk");
    let repo_path = repo_path_str(&fixture);

    stage(&fixture.repo, "a.txt");

    let staged_before = git_engine::get_diff(repo_path, &shared_types::DiffTarget::IndexToHead)
        .expect("diff must parse");
    let staged_hunk_count = count_hunks(&staged_before);
    assert!(staged_hunk_count >= 1, "expected staged hunks before unstage, got 0");
    assert_eq!(staged_hunk_count, EXPECTED_UNSTAGED_HUNK_COUNT, "unexpected staged hunk count");

    let file = staged_before
        .iter()
        .find(|file| file.new_path.as_deref() == Some("a.txt"))
        .expect("a.txt must appear in the staged diff");
    let first_hunk = file.hunks.first().expect("a.txt must have at least one staged hunk");
    git_engine::unstage_hunk(repo_path, first_hunk.selection.as_ref().expect("selection"))
        .expect("unstage_hunk must succeed");

    let staged_after = git_engine::get_diff(repo_path, &shared_types::DiffTarget::IndexToHead)
        .expect("diff must parse");
    let remaining_staged_hunk_count = count_hunks(&staged_after);
    assert!(remaining_staged_hunk_count >= 1, "expected one hunk to remain staged, got 0");
    assert_eq!(
        remaining_staged_hunk_count, EXPECTED_REMAINING_UNSTAGED_HUNK_COUNT,
        "unexpected staged hunk count after unstage"
    );

    let unstaged_after = git_engine::get_diff(repo_path, &shared_types::DiffTarget::WorkdirToIndex)
        .expect("diff must parse");
    let unstaged_hunk_count = count_hunks(&unstaged_after);
    assert!(
        unstaged_hunk_count >= 1,
        "expected the unstaged hunk to reappear in the workdir diff, got 0"
    );
    assert_eq!(
        unstaged_hunk_count, EXPECTED_STAGED_HUNK_COUNT_AFTER_PARTIAL_STAGE,
        "unexpected workdir hunk count after unstage"
    );
}

#[test]
fn discard_hunk_reverts_only_the_selected_hunk_in_the_workdir() {
    let fixture = build_multi_hunk_fixture("discard-hunk");
    let repo_path = repo_path_str(&fixture);

    let unstaged_before =
        git_engine::get_diff(repo_path, &shared_types::DiffTarget::WorkdirToIndex)
            .expect("diff must parse");
    let file = unstaged_before
        .iter()
        .find(|file| file.new_path.as_deref() == Some("a.txt"))
        .expect("a.txt must appear in the workdir diff");
    let first_hunk = file.hunks.first().expect("a.txt must have at least one hunk");
    git_engine::discard_hunk(repo_path, first_hunk.selection.as_ref().expect("selection"), false)
        .expect("discard_hunk must succeed");

    let remaining = git_engine::get_diff(repo_path, &shared_types::DiffTarget::WorkdirToIndex)
        .expect("diff must parse");
    let remaining_hunk_count = count_hunks(&remaining);
    assert!(remaining_hunk_count >= 1, "expected one hunk to remain in the workdir, got 0");
    assert_eq!(
        remaining_hunk_count, EXPECTED_REMAINING_UNSTAGED_HUNK_COUNT,
        "unexpected workdir hunk count after discard"
    );

    let on_disk =
        std::fs::read_to_string(fixture.path.join("a.txt")).expect("workdir file must be readable");
    assert!(on_disk.contains("line2\n"), "discarded hunk must restore original line2 content");
    assert!(on_disk.contains("line15-changed"), "non-selected hunk must remain in the workdir");
}

#[test]
fn stage_file_and_unstage_file_round_trip() {
    let fixture = build_multi_hunk_fixture("stage-unstage-file");
    let repo_path = repo_path_str(&fixture);

    git_engine::stage_file(repo_path, "a.txt").expect("stage_file must succeed");
    let staged = git_engine::get_diff(repo_path, &shared_types::DiffTarget::IndexToHead)
        .expect("diff must parse");
    assert_eq!(
        count_hunks(&staged),
        EXPECTED_UNSTAGED_HUNK_COUNT,
        "stage_file must stage all hunks"
    );

    let unstaged = git_engine::get_diff(repo_path, &shared_types::DiffTarget::WorkdirToIndex)
        .expect("diff must parse");
    assert_eq!(count_hunks(&unstaged), 0, "stage_file must leave nothing unstaged");

    git_engine::unstage_file(repo_path, "a.txt").expect("unstage_file must succeed");
    let staged_after = git_engine::get_diff(repo_path, &shared_types::DiffTarget::IndexToHead)
        .expect("diff must parse");
    assert_eq!(count_hunks(&staged_after), 0, "unstage_file must clear the index diff");

    let unstaged_after = git_engine::get_diff(repo_path, &shared_types::DiffTarget::WorkdirToIndex)
        .expect("diff must parse");
    assert_eq!(
        count_hunks(&unstaged_after),
        EXPECTED_UNSTAGED_HUNK_COUNT,
        "unstage_file must restore the workdir diff"
    );
}

#[test]
fn unstage_directory_restores_every_staged_entry_without_changing_worktree() {
    const DIRECTORY: &str = "src";
    const FIRST: &str = "src/first.txt";
    const SECOND: &str = "src/nested/second.txt";
    const DELETED: &str = "src/deleted.txt";
    const ADDED: &str = "src/new.txt";
    const NEIGHBOR: &str = "src-extra/neighbor.txt";
    const ORIGINAL: &str = "original\n";
    const CHANGED: &str = "changed\n";

    let (directory, repo) = test_support::repository();
    for path in [FIRST, SECOND, DELETED, NEIGHBOR] {
        write_file(directory.path(), path, ORIGINAL);
        stage(&repo, path);
    }
    commit_all(&repo, "initial commit", None);
    for path in [FIRST, SECOND, NEIGHBOR] {
        write_file(directory.path(), path, CHANGED);
        stage(&repo, path);
    }
    std::fs::remove_file(directory.path().join(DELETED)).expect("tracked file removable");
    let mut index = repo.index().expect("index");
    index.remove_path(Path::new(DELETED)).expect("deletion stageable");
    index.write().expect("index writable");
    write_file(directory.path(), ADDED, CHANGED);
    stage(&repo, ADDED);

    git_engine::unstage_file(directory.path().to_str().expect("UTF-8 path"), DIRECTORY)
        .expect("directory unstage");

    let mut index = repo.index().expect("index");
    index.read(true).expect("refresh index after unstage");
    let head = repo.head().expect("HEAD").peel_to_commit().expect("commit");
    let tree = head.tree().expect("tree");
    for path in [FIRST, SECOND, DELETED] {
        let expected = tree.get_path(Path::new(path)).expect("tracked path");
        assert_eq!(index.get_path(Path::new(path), 0).expect("restored entry").id, expected.id());
    }
    assert!(index.get_path(Path::new(ADDED), 0).is_none());
    assert_eq!(index_file_content(directory.path(), NEIGHBOR), CHANGED.as_bytes());
    assert_eq!(std::fs::read(directory.path().join(FIRST)).expect("worktree"), CHANGED.as_bytes());
    assert!(!directory.path().join(DELETED).exists());
    assert_eq!(std::fs::read(directory.path().join(ADDED)).expect("worktree"), CHANGED.as_bytes());
}

#[test]
fn stage_file_rejects_path_traversal() {
    let fixture = build_multi_hunk_fixture("path-traversal");
    let repo_path = repo_path_str(&fixture);

    let escape_err = git_engine::stage_file(repo_path, "../evil.txt")
        .expect_err("path escaping the repo root must be rejected");
    assert!(matches!(escape_err, shared_errors::Error::Validation { .. }));
}

#[test]
fn stage_file_rejects_absolute_path_outside_repository() {
    let fixture = build_multi_hunk_fixture("path-absolute");
    let repo_path = repo_path_str(&fixture);

    let err = git_engine::stage_file(repo_path, "/etc/passwd")
        .expect_err("absolute path must be rejected");
    assert!(matches!(err, shared_errors::Error::Validation { .. }));
}

fn sentinel_entry(repo: &Repository) -> String {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert!(index.len() >= 2, "selected and unselected index population");
    let entry = index.get_path(Path::new("sentinel.txt"), 0).unwrap();
    assert_eq!(repo.find_blob(entry.id).unwrap().content(), b"sentinel\xff");
    format!(
        "{:?}",
        (
            entry.path,
            entry.id,
            entry.mode,
            entry.flags,
            entry.flags_extended,
            (entry.ctime.seconds(), entry.ctime.nanoseconds()),
            (entry.mtime.seconds(), entry.mtime.nanoseconds()),
            (entry.dev, entry.ino, entry.uid, entry.gid, entry.file_size),
        )
    )
}

#[test]
fn restore_keeps_the_files_whose_content_the_index_does_not_hold() {
    let fixture = build_multi_hunk_fixture("restore-untracked-again");
    write_file(&fixture.path, "b.txt", "committed\n");
    stage(&fixture.repo, "b.txt");
    let parent = fixture.repo.head().unwrap().target();
    commit_all(&fixture.repo, "add b", parent);
    let mut index = fixture.repo.index().unwrap();
    index.remove_path(Path::new("b.txt")).unwrap();
    index.write().unwrap();
    write_file(&fixture.path, "new.txt", "not stored anywhere else\n");
    let added = std::process::Command::new("git")
        .args(["add", "--intent-to-add", "--", "new.txt"])
        .current_dir(&fixture.path)
        .status()
        .unwrap();
    assert!(added.success());

    git_engine::restore_paths(repo_path_str(&fixture), &[".".to_owned()], false, &[]).unwrap();

    let read = |path: &str| std::fs::read_to_string(fixture.path.join(path)).unwrap();
    assert_eq!(read("a.txt"), numbered_lines());
    assert_eq!(read("b.txt"), "committed\n");
    assert_eq!(read("new.txt"), "not stored anywhere else\n");
}

#[test]
fn restore_replaces_a_file_that_stands_in_place_of_a_tracked_directory() {
    let fixture = build_multi_hunk_fixture("restore-blocked-parent");
    write_file(&fixture.path, "d/f.txt", "staged\n");
    stage(&fixture.repo, "d/f.txt");
    std::fs::remove_dir_all(fixture.path.join("d")).unwrap();
    write_file(&fixture.path, "d", "in the way\n");

    git_engine::restore_paths(repo_path_str(&fixture), &[".".to_owned()], false, &[]).unwrap();

    assert_eq!(std::fs::read_to_string(fixture.path.join("d/f.txt")).unwrap(), "staged\n");
}

#[test]
fn staging_under_a_filter_nobody_set_up_stores_the_text_as_git_does() {
    let (directory, repository) = test_support::repository();
    let root = directory.path();
    std::fs::write(root.join(".gitattributes"), "*.ipynb filter=nbstripout\n").unwrap();
    std::fs::write(root.join("notes.ipynb"), "As Typed\n").unwrap();

    git_engine::stage_file(root.to_str().unwrap(), "notes.ipynb").unwrap();

    let mut index = repository.index().unwrap();
    index.read(true).unwrap();
    let entry = index.get_path(std::path::Path::new("notes.ipynb"), 0).unwrap();
    assert_eq!(repository.find_blob(entry.id).unwrap().content(), b"As Typed\n");
}
