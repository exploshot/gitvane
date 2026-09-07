pub mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::{commit_all, scratch_repo_path, write_file};
use git2::Repository;
use shared_errors::Error;

const TRACKED_FILE: &str = "tracked.txt";
const TRACKED_CONTENT: &str = "hello\n";
const EXECUTABLE_FILE: &str = "release-notes.command";
const EXECUTABLE_CONTENT: &str = "#!/bin/sh\necho owned\n";
const EXECUTABLE_MODE: u32 = 0o755;
const REGULAR_MODE: u32 = 0o644;
const EXECUTE_MASK: u32 = 0o111;
const GIT_CONFIG_PATH: &str = ".git/config";
const DIRECTORY_ENTRY: &str = "docs";
const DIRECTORY_MEMBER: &str = "docs/note.txt";
const SYMLINK_NAME: &str = "escape.txt";
const SYMLINK_TARGET: &str = "/etc/passwd";
const ESCAPE_MESSAGE_FRAGMENT: &str = "outside the repository root";

struct Fixture {
    root: PathBuf,
    repo_dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = scratch_repo_path(name);
        let repo_dir = root.join("repo");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&repo_dir).unwrap();
        let repo = Repository::init(&repo_dir).unwrap();

        write_file(&repo_dir, TRACKED_FILE, TRACKED_CONTENT);
        set_mode(&repo_dir.join(TRACKED_FILE), REGULAR_MODE);
        write_file(&repo_dir, EXECUTABLE_FILE, EXECUTABLE_CONTENT);
        set_mode(&repo_dir.join(EXECUTABLE_FILE), EXECUTABLE_MODE);
        std::fs::create_dir_all(repo_dir.join(DIRECTORY_ENTRY)).unwrap();
        write_file(&repo_dir, DIRECTORY_MEMBER, "note\n");
        stage(&repo, TRACKED_FILE);
        stage(&repo, EXECUTABLE_FILE);
        stage(&repo, DIRECTORY_MEMBER);
        commit_all(&repo, "initial commit", None);

        Self { root, repo_dir }
    }

    fn repo_path(&self) -> &str {
        self.repo_dir.to_str().unwrap()
    }

    fn canonical(&self, relative: &str) -> PathBuf {
        self.repo_dir.join(relative).canonicalize().unwrap()
    }
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn on_disk_execute_bits(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & EXECUTE_MASK
}

fn stage(repo: &Repository, path: &str) {
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new(path)).unwrap();
    index.write().unwrap();
}

#[test]
fn a_plain_tracked_file_resolves() {
    let fixture = Fixture::new("workdir-paths-plain-file");

    let resolved = git_engine::resolve_workdir_file(fixture.repo_path(), TRACKED_FILE)
        .expect("a plain tracked file must resolve");

    let expected = fixture.repo_dir.join(TRACKED_FILE).canonicalize().unwrap();
    assert_eq!(resolved, expected);
}

#[test]
fn a_path_inside_the_git_directory_is_refused() {
    let fixture = Fixture::new("workdir-paths-git-dir");

    let error = git_engine::resolve_workdir_file(fixture.repo_path(), GIT_CONFIG_PATH)
        .expect_err("a path inside .git must be refused");

    assert!(matches!(error, Error::GitDirectoryAccessRefused { .. }), "unexpected error: {error}");
}

#[test]
fn a_directory_is_refused() {
    let fixture = Fixture::new("workdir-paths-directory");

    let error = git_engine::resolve_workdir_file(fixture.repo_path(), DIRECTORY_ENTRY)
        .expect_err("a directory must be refused");

    assert!(
        matches!(error, Error::NonRegularFileAccessRefused { .. }),
        "unexpected error: {error}"
    );
}

#[test]
fn a_symlink_escaping_the_workdir_is_refused() {
    let fixture = Fixture::new("workdir-paths-symlink-escape");
    std::os::unix::fs::symlink(SYMLINK_TARGET, fixture.repo_dir.join(SYMLINK_NAME)).unwrap();

    let error = git_engine::resolve_workdir_file(fixture.repo_path(), SYMLINK_NAME)
        .expect_err("a symlink resolving outside the workdir must be refused");

    let reason = match &error {
        Error::Validation { reason } => reason,
        other => panic!("expected the existing escape check to fire, got: {other}"),
    };
    assert!(reason.contains(ESCAPE_MESSAGE_FRAGMENT), "{reason}");
}

#[test]
fn an_executable_regular_file_is_refused_on_the_open_path() {
    let fixture = Fixture::new("workdir-paths-open-executable");
    let target = fixture.canonical(EXECUTABLE_FILE);

    assert!(std::fs::metadata(&target).unwrap().is_file(), "the fixture must be a regular file");
    assert_ne!(
        on_disk_execute_bits(&target),
        0,
        "the fixture must carry execute bits for this test to mean anything"
    );

    let error = git_engine::resolve_workdir_file_for_open(fixture.repo_path(), EXECUTABLE_FILE)
        .expect_err("an executable file must not reach the OS handler");

    assert!(
        matches!(error, Error::ExecutableFileAccessRefused { .. }),
        "unexpected error: {error}"
    );
}

#[test]
fn a_non_executable_regular_file_still_resolves_on_the_open_path() {
    let fixture = Fixture::new("workdir-paths-open-regular");
    let expected = fixture.canonical(TRACKED_FILE);

    assert_eq!(
        on_disk_execute_bits(&expected),
        0,
        "the fixture must have no execute bits for this test to mean anything"
    );

    let resolved = git_engine::resolve_workdir_file_for_open(fixture.repo_path(), TRACKED_FILE)
        .expect("a non-executable regular file must still open");

    assert_eq!(resolved, expected);
}

#[test]
fn the_reveal_path_still_accepts_an_executable_file() {
    let fixture = Fixture::new("workdir-paths-reveal-executable");
    let expected = fixture.canonical(EXECUTABLE_FILE);

    assert_ne!(
        on_disk_execute_bits(&expected),
        0,
        "the fixture must carry execute bits for this test to mean anything"
    );
    assert!(
        git_engine::resolve_workdir_file_for_open(fixture.repo_path(), EXECUTABLE_FILE).is_err(),
        "the open path must disagree with the reveal path for this test to mean anything"
    );

    let resolved = git_engine::resolve_workdir_file(fixture.repo_path(), EXECUTABLE_FILE)
        .expect("revealing an executable file must remain allowed");

    assert_eq!(resolved, expected);
}
