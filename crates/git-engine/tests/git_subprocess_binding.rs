#![cfg(unix)]

use crate::common::script_fixture;
use std::path::Path;
use std::process::Command;

const CHILD_CHECKOUT: &str = "GITVANE_TEST_CHECKOUT";
const CHILD_METADATA: &str = "GITVANE_TEST_METADATA";
const CHILD_TARGET: &str = "GITVANE_TEST_TARGET";
const REAL_GIT: &str = "GITVANE_TEST_REAL_GIT";

fn git(program: &Path, checkout: &Path, arguments: &[&str]) -> std::process::Output {
    Command::new(program).arg("-C").arg(checkout).args(arguments).output().unwrap()
}

#[test]
fn merge_abort_uses_admitted_git_directory_after_checkout_git_file_changes() {
    let root = tempfile::tempdir().unwrap();
    let checkout = root.path().join("checkout");
    let metadata = root.path().join("metadata.git");
    let target = root.path().join("target");
    let git_path = Command::new("which").arg("git").output().unwrap();
    assert!(git_path.status.success());
    let git_path = std::str::from_utf8(&git_path.stdout).unwrap().trim();
    let git_path = Path::new(git_path);
    let initialized = Command::new(git_path)
        .arg("init")
        .arg("--separate-git-dir")
        .arg(&metadata)
        .arg(&checkout)
        .output()
        .unwrap();
    assert!(initialized.status.success());
    let checkout = checkout.canonicalize().unwrap();
    let metadata = metadata.canonicalize().unwrap();
    assert!(git(git_path, &checkout, &["config", "user.name", "Fixture"]).status.success());
    assert!(
        git(git_path, &checkout, &["config", "user.email", "fixture@example.test"])
            .status
            .success()
    );
    let file = checkout.join("content.txt");
    std::fs::write(&file, "base\n").unwrap();
    assert!(git(git_path, &checkout, &["add", "content.txt"]).status.success());
    assert!(git(git_path, &checkout, &["commit", "-m", "base"]).status.success());
    let branch = git(git_path, &checkout, &["branch", "--show-current"]);
    assert!(branch.status.success());
    let branch = std::str::from_utf8(&branch.stdout).unwrap().trim();
    assert!(git(git_path, &checkout, &["checkout", "-b", "topic"]).status.success());
    std::fs::write(&file, "topic\n").unwrap();
    assert!(git(git_path, &checkout, &["commit", "-am", "topic"]).status.success());
    assert!(git(git_path, &checkout, &["checkout", branch]).status.success());
    std::fs::write(&file, "main\n").unwrap();
    assert!(git(git_path, &checkout, &["commit", "-am", "main"]).status.success());
    assert!(!git(git_path, &checkout, &["merge", "topic"]).status.success());
    assert!(metadata.join("MERGE_HEAD").exists());
    let unrelated = git2::Repository::init(&target).unwrap();
    unrelated.config().unwrap().set_str("core.worktree", checkout.to_str().unwrap()).unwrap();
    let target = target.canonicalize().unwrap();

    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let launcher = bin.join("git");
    script_fixture::write_executable(
        &launcher,
        "#!/bin/sh\nprintf 'gitdir: %s\\n' \"$GITVANE_TEST_TARGET\" > \"$GITVANE_TEST_CHECKOUT/.git\"\nexec \"$GITVANE_TEST_REAL_GIT\" \"$@\"\n",
    );
    assert!(std::fs::symlink_metadata(&launcher).unwrap().file_type().is_symlink());
    assert!(script_fixture::body_path(&launcher).is_file());
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let path = std::env::join_paths(paths).unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("git_subprocess_binding::subprocess_binding_child")
        .env("PATH", path)
        .env(CHILD_CHECKOUT, &checkout)
        .env(CHILD_METADATA, &metadata)
        .env(CHILD_TARGET, target.join(".git"))
        .env(REAL_GIT, git_path)
        .output()
        .unwrap();
    assert!(child.status.success(), "{}", String::from_utf8_lossy(&child.stderr));
    assert!(!metadata.join("MERGE_HEAD").exists());
    assert!(target.join(".git").exists());
}

#[test]
fn subprocess_binding_child() {
    let Some(checkout) = std::env::var_os(CHILD_CHECKOUT) else { return };
    let metadata = std::env::var_os(CHILD_METADATA).unwrap();
    let checkout = Path::new(&checkout);
    let metadata = Path::new(&metadata);
    let admitted = git_engine::repository_metadata(checkout.to_str().unwrap()).unwrap();
    assert_eq!(admitted.gitdir(), metadata);
    let result = git_engine::with_repository_binding(checkout, &admitted, || {
        git_engine::abort_merge(
            checkout.to_str().unwrap(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .map(|_| ())
    });
    assert!(result.is_err());
}

#[test]
fn bound_open_refuses_repository_path_redirected_to_another_checkout() {
    let root = tempfile::tempdir().unwrap();
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).unwrap();
    let admitted = git_engine::repository_metadata(checkout.to_str().unwrap()).unwrap();
    let parked = root.path().join("parked");
    std::fs::rename(&checkout, &parked).unwrap();
    let replacement = root.path().join("replacement");
    git2::Repository::init(&replacement).unwrap();
    std::os::unix::fs::symlink(&replacement, &checkout).unwrap();

    let result = git_engine::with_repository_binding(&checkout, &admitted, || {
        git_engine::repository_metadata(checkout.to_str().unwrap())
    });
    assert!(matches!(
        result,
        Err(shared_errors::Error::RepositoryMetadataChanged { role: "worktree", path })
            if path == checkout
    ));
}

#[test]
fn bound_open_refuses_parent_component_redirect_to_sibling_repository() {
    let root = tempfile::tempdir().unwrap();
    let checkout = root.path().join("repo");
    git2::Repository::init(&checkout).unwrap();
    let admitted = git_engine::repository_metadata(checkout.to_str().unwrap()).unwrap();
    std::fs::rename(&checkout, root.path().join("parked")).unwrap();
    let sibling = root.path().join("sibling");
    std::fs::create_dir(&sibling).unwrap();
    let replacement = sibling.join("repo");
    git2::Repository::init(&replacement).unwrap();
    std::os::unix::fs::symlink(&replacement, &checkout).unwrap();
    let requested = checkout.join("..").join("repo");
    assert_eq!(requested.canonicalize().unwrap(), replacement.canonicalize().unwrap());

    let result = git_engine::with_repository_binding(&checkout, &admitted, || {
        git_engine::repository_metadata(requested.to_str().unwrap())
    });
    assert!(matches!(
        result,
        Err(shared_errors::Error::RepositoryMetadataChanged { role: "worktree", path })
            if path == checkout
    ));
}

#[test]
fn bound_open_refuses_replaced_repository_through_canonical_equivalent_path() {
    let root = tempfile::tempdir().unwrap();
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).unwrap();
    let admitted = git_engine::repository_metadata(checkout.to_str().unwrap()).unwrap();
    let equivalent = root.path().join("equivalent");
    std::os::unix::fs::symlink(&checkout, &equivalent).unwrap();

    std::fs::rename(checkout.join(".git"), root.path().join("parked.git")).unwrap();
    let replacement = root.path().join("replacement");
    git2::Repository::init(&replacement).unwrap();
    std::fs::rename(replacement.join(".git"), checkout.join(".git")).unwrap();

    let result = git_engine::with_repository_binding(&checkout, &admitted, || {
        git_engine::repository_metadata(equivalent.join(".").to_str().unwrap())
    });
    assert!(matches!(
        result,
        Err(shared_errors::Error::RepositoryMetadataChanged { role: "common directory", path })
            if path == checkout.join(".git")
    ));
}
