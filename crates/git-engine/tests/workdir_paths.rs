use crate::common;

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use common::{commit_all, scratch_repo_path, write_file};
use git2::Repository;
use shared_errors::Error;

#[path = "../src/git_directory_case.rs"]
mod git_directory_case;

use git_directory_case::{CaseSensitivity, path_is_within_directory};

const TRACKED_FILE: &str = "tracked.txt";
const TRACKED_CONTENT: &str = "hello\n";
const EXECUTABLE_FILE: &str = "release-notes.command";
const EXECUTABLE_CONTENT: &str = "release notes\n";
const EXECUTABLE_MODE: u32 = 0o755;
const REGULAR_MODE: u32 = 0o644;
const EXECUTE_MASK: u32 = 0o111;
const GIT_CONFIG_PATH: &str = ".git/config";
const CASE_VARIANT_GIT_CONFIG_PATH: &str = ".GIT/config";
const CASE_VARIANT_GIT_SIBLING_PATH: &str = ".GIT-other/config";
const GIT_DIRECTORY_ENTRY: &str = ".git";
const BARE_REPOSITORY_DIRECTORY: &str = "bare.git";
const BARE_CONFIG_PATH: &str = "config";
const SEPARATE_GIT_DIRECTORY: &str = "repository-data";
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
        Self::at_root(scratch_repo_path(name))
    }

    fn at_root(root: PathBuf) -> Self {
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

fn assert_bound_git_metadata_refused(repo_dir: &Path, path: &str) {
    assert!(repo_dir.join(path).is_file(), "the Git metadata fixture must be a regular file");
    let directory = std::fs::File::open(repo_dir).unwrap();

    let open_error = git_engine::resolve_workdir_file_for_open_at(&directory, repo_dir, path)
        .expect_err("opening Git metadata must be refused");
    assert!(matches!(open_error, Error::GitDirectoryAccessRefused { .. }), "{open_error}");

    let reveal_error = git_engine::resolve_workdir_file_at(&directory, repo_dir, path)
        .expect_err("revealing Git metadata must be refused");
    assert!(matches!(reveal_error, Error::GitDirectoryAccessRefused { .. }), "{reveal_error}");
}

#[test]
fn a_plain_tracked_file_resolves() {
    let fixture = Fixture::new("workdir-paths-plain-file");

    let resolved = git_engine::resolve_workdir_file(fixture.repo_path(), TRACKED_FILE)
        .expect("a plain tracked file must resolve");

    let expected = fixture.repo_dir.join(TRACKED_FILE).canonicalize().unwrap();
    assert_eq!(resolved.path(), expected);
}

#[test]
fn a_path_inside_the_git_directory_is_refused() {
    let fixture = Fixture::new("workdir-paths-git-dir");

    let error = git_engine::resolve_workdir_file(fixture.repo_path(), GIT_CONFIG_PATH)
        .expect_err("a path inside .git must be refused");

    assert!(matches!(error, Error::GitDirectoryAccessRefused { .. }), "unexpected error: {error}");
}

#[test]
fn case_variant_git_directory_check_uses_case_sensitivity() {
    let directory = Path::new(GIT_DIRECTORY_ENTRY);
    let ordinary = Path::new(GIT_CONFIG_PATH);
    let variant = Path::new(CASE_VARIANT_GIT_CONFIG_PATH);
    assert!(path_is_within_directory(ordinary, directory, CaseSensitivity::Sensitive));
    assert!(!path_is_within_directory(variant, directory, CaseSensitivity::Sensitive));
    assert!(path_is_within_directory(variant, directory, CaseSensitivity::Insensitive));
    assert!(!path_is_within_directory(
        Path::new(CASE_VARIANT_GIT_SIBLING_PATH),
        directory,
        CaseSensitivity::Insensitive
    ));
}

#[test]
fn bound_resolution_checks_case_variant_git_metadata_on_current_volume() {
    let volume = tempfile::tempdir().unwrap();
    let fixture = Fixture::at_root(volume.path().join("case-variant-git-dir"));
    let requested = fixture.repo_dir.join(CASE_VARIANT_GIT_CONFIG_PATH);
    match std::fs::metadata(&requested) {
        Ok(actual) => {
            let git_config = std::fs::metadata(fixture.canonical(GIT_CONFIG_PATH)).unwrap();
            assert_eq!((actual.dev(), actual.ino()), (git_config.dev(), git_config.ino()));

            assert_bound_git_metadata_refused(&fixture.repo_dir, CASE_VARIANT_GIT_CONFIG_PATH);
            let reveal_error =
                git_engine::resolve_workdir_file(fixture.repo_path(), CASE_VARIANT_GIT_CONFIG_PATH)
                    .expect_err("unbound reveal must refuse Git metadata");
            assert!(
                matches!(reveal_error, Error::GitDirectoryAccessRefused { .. }),
                "{reveal_error}"
            );
            let open_error = git_engine::resolve_workdir_file_for_open(
                fixture.repo_path(),
                CASE_VARIANT_GIT_CONFIG_PATH,
            )
            .expect_err("unbound open must refuse Git metadata");
            assert!(matches!(open_error, Error::GitDirectoryAccessRefused { .. }), "{open_error}");
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            let directory = std::fs::File::open(&fixture.repo_dir).unwrap();
            let reveal_error = git_engine::resolve_workdir_file_at(
                &directory,
                &fixture.repo_dir,
                CASE_VARIANT_GIT_CONFIG_PATH,
            )
            .expect_err("a missing case variant must be unavailable");
            assert!(matches!(reveal_error, Error::WorkdirFileReplaced { .. }), "{reveal_error}");
            let open_error = git_engine::resolve_workdir_file_for_open_at(
                &directory,
                &fixture.repo_dir,
                CASE_VARIANT_GIT_CONFIG_PATH,
            )
            .expect_err("a missing case variant must be unavailable");
            assert!(matches!(open_error, Error::WorkdirFileReplaced { .. }), "{open_error}");
        }
        Err(error) => panic!("case-variant metadata cannot be read: {error}"),
    }
}

#[test]
fn bound_resolution_refuses_the_config_of_a_bare_repository() {
    let root = scratch_repo_path("workdir-paths-bare-git-dir");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let repo_dir = root.join(BARE_REPOSITORY_DIRECTORY);
    let repo = Repository::init_bare(&repo_dir).unwrap();
    assert!(repo.is_bare());
    assert_eq!(repo.path().canonicalize().unwrap(), repo_dir.canonicalize().unwrap());

    assert_bound_git_metadata_refused(&repo_dir, BARE_CONFIG_PATH);

    drop(repo);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn bound_resolution_refuses_a_separate_git_directory_inside_the_worktree() {
    let fixture = Fixture::new("workdir-paths-separate-git-dir");
    let git_directory = fixture.repo_dir.join(SEPARATE_GIT_DIRECTORY);
    std::fs::rename(fixture.repo_dir.join(GIT_DIRECTORY_ENTRY), &git_directory).unwrap();
    std::fs::write(
        fixture.repo_dir.join(GIT_DIRECTORY_ENTRY),
        format!("gitdir: {}\n", git_directory.display()),
    )
    .unwrap();
    let repo = Repository::open(&fixture.repo_dir).unwrap();
    assert_eq!(repo.path().canonicalize().unwrap(), git_directory.canonicalize().unwrap());

    let config_path = format!("{SEPARATE_GIT_DIRECTORY}/{BARE_CONFIG_PATH}");
    assert_bound_git_metadata_refused(&fixture.repo_dir, &config_path);
    let directory = std::fs::File::open(&fixture.repo_dir).unwrap();
    let resolved = git_engine::resolve_workdir_file_at(&directory, &fixture.repo_dir, TRACKED_FILE)
        .expect("a worktree file outside the separate Git directory must resolve");
    assert_eq!(resolved.path(), fixture.canonical(TRACKED_FILE));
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

    assert_eq!(resolved.path(), expected);
    assert_eq!(resolved.reverified_path().expect("an unchanged entry must reverify"), expected);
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

    assert_eq!(resolved.path(), expected);
}

#[test]
fn an_entry_replaced_after_validation_is_refused_at_the_handoff() {
    let fixture = Fixture::new("workdir-paths-swap-race");

    let verified = git_engine::resolve_workdir_file_for_open(fixture.repo_path(), TRACKED_FILE)
        .expect("a plain tracked file must resolve");
    let validated = verified.path().to_path_buf();
    let validated_inode = std::fs::symlink_metadata(&validated).unwrap().ino();

    std::fs::remove_file(&validated).unwrap();
    std::os::unix::fs::symlink(SYMLINK_TARGET, &validated).unwrap();

    let swapped = std::fs::symlink_metadata(&validated).unwrap();
    assert!(
        swapped.file_type().is_symlink(),
        "the swap must replace the entry for this test to mean anything"
    );
    assert_ne!(
        swapped.ino(),
        validated_inode,
        "the swap must change the entry identity for this test to mean anything"
    );
    assert_eq!(
        std::fs::canonicalize(&validated).unwrap(),
        PathBuf::from(SYMLINK_TARGET),
        "the path the handoff would hand over must now resolve to the swapped-in target"
    );

    let error = verified
        .reverified_path()
        .expect_err("an entry replaced after validation must not reach the OS handler");

    assert!(matches!(error, Error::WorkdirFileReplaced { .. }), "unexpected error: {error}");
}

#[test]
fn an_entry_replaced_by_a_dangling_symlink_is_refused_at_the_handoff() {
    let fixture = Fixture::new("workdir-paths-dangling-swap");
    let absent = fixture.root.join("never-created.txt");

    let verified = git_engine::resolve_workdir_file(fixture.repo_path(), TRACKED_FILE)
        .expect("a plain tracked file must resolve");
    let validated = verified.path().to_path_buf();
    let validated_inode = std::fs::symlink_metadata(&validated).unwrap().ino();

    std::fs::remove_file(&validated).unwrap();
    std::os::unix::fs::symlink(&absent, &validated).unwrap();

    let swapped = std::fs::symlink_metadata(&validated).unwrap();
    assert!(
        swapped.file_type().is_symlink(),
        "the swap must replace the entry for this test to mean anything"
    );
    assert!(!absent.exists(), "the swapped-in link must dangle for this test to mean anything");
    assert_ne!(
        swapped.ino(),
        validated_inode,
        "the swap must change the entry identity for this test to mean anything"
    );

    let error = verified
        .reverified_path()
        .expect_err("a dangling replacement must not reach the OS handler");

    assert!(matches!(error, Error::WorkdirFileReplaced { .. }), "unexpected error: {error}");
}
