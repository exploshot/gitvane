pub mod common;

use std::path::PathBuf;

use common::{commit_all, scratch_repo_path, write_file};
use git2::Repository;
use shared_errors::Error;

const TRACKED_FILE: &str = "tracked.txt";
const TRACKED_CONTENT: &str = "hello\n";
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
        std::fs::create_dir_all(repo_dir.join(DIRECTORY_ENTRY)).unwrap();
        write_file(&repo_dir, DIRECTORY_MEMBER, "note\n");
        stage(&repo, TRACKED_FILE);
        stage(&repo, DIRECTORY_MEMBER);
        commit_all(&repo, "initial commit", None);

        Self { root, repo_dir }
    }

    fn repo_path(&self) -> &str {
        self.repo_dir.to_str().unwrap()
    }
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
