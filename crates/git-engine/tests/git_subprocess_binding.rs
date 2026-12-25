#![cfg(unix)]

use crate::common::script_fixture;
use std::path::Path;
use std::process::Command;

const CHILD_CHECKOUT: &str = "GITVANE_TEST_CHECKOUT";
const CHILD_METADATA: &str = "GITVANE_TEST_METADATA";
const CHILD_TARGET: &str = "GITVANE_TEST_TARGET";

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
    std::fs::write(checkout.join("topic-only.txt"), "topic\n").unwrap();
    assert!(git(git_path, &checkout, &["add", "topic-only.txt"]).status.success());
    assert!(git(git_path, &checkout, &["commit", "-m", "topic"]).status.success());
    assert!(git(git_path, &checkout, &["checkout", branch]).status.success());
    std::fs::write(checkout.join("main-only.txt"), "main\n").unwrap();
    assert!(git(git_path, &checkout, &["add", "main-only.txt"]).status.success());
    assert!(git(git_path, &checkout, &["commit", "-m", "main"]).status.success());
    let before_abort = git(git_path, &checkout, &["rev-parse", "HEAD"]);
    assert!(before_abort.status.success());
    let before_abort = std::str::from_utf8(&before_abort.stdout).unwrap().trim().to_owned();
    assert!(
        git(git_path, &checkout, &["merge", "--no-commit", "--no-ff", "topic"]).status.success()
    );
    assert!(metadata.join("MERGE_HEAD").exists());

    let replacement = git2::Repository::init(&target).unwrap();
    let replacement_head_before = replacement.head().ok().and_then(|head| head.target());
    let target = target.canonicalize().unwrap();

    let marker = root.path().join("hook-ran");
    let hooks = metadata.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    script_fixture::write_executable(
        &hooks.join("post-index-change"),
        &format!(
            "#!/bin/sh\nprintf 'gitdir: %s\\n' '{}' > '{}'\n: > '{}'\n",
            target.join(".git").display(),
            checkout.join(".git").display(),
            marker.display(),
        ),
    );

    let child = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("git_subprocess_binding::subprocess_binding_child")
        .arg("--nocapture")
        .env(CHILD_CHECKOUT, &checkout)
        .env(CHILD_METADATA, &metadata)
        .env(CHILD_TARGET, &target)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(marker.exists(), "post-index-change hook did not run");
    assert!(
        !metadata.join("MERGE_HEAD").exists(),
        "original admitted directory was not cleaned up"
    );
    let after_abort = Command::new(git_path)
        .arg("--git-dir")
        .arg(&metadata)
        .arg("rev-parse")
        .arg("HEAD")
        .output()
        .unwrap();
    assert!(after_abort.status.success());
    assert_eq!(std::str::from_utf8(&after_abort.stdout).unwrap().trim(), before_abort);
    let replacement = git2::Repository::open(&target).unwrap();
    assert_eq!(
        replacement.head().ok().and_then(|head| head.target()),
        replacement_head_before,
        "the replacement directory must stay untouched"
    );
}

#[test]
fn subprocess_binding_child() {
    let Some(checkout) = std::env::var_os(CHILD_CHECKOUT) else { return };
    let metadata = std::env::var_os(CHILD_METADATA).unwrap();
    let target = std::env::var_os(CHILD_TARGET).unwrap();
    let checkout = Path::new(&checkout);
    let metadata = Path::new(&metadata);
    let target = Path::new(&target);
    let admitted = git_engine::repository_metadata(checkout.to_str().unwrap()).unwrap();
    assert_eq!(admitted.gitdir(), metadata);
    let result = git_engine::with_repository_binding(checkout, &admitted, || {
        git_engine::abort_merge(
            checkout.to_str().unwrap(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
    });
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        std::fs::read_to_string(checkout.join(".git")).unwrap(),
        format!("gitdir: {}\n", target.join(".git").display()),
        "the checkout .git pointer must carry the hook's redirect"
    );
    let reopened = git_engine::repository_metadata(checkout.to_str().unwrap());
    assert!(
        matches!(
            reopened,
            Err(shared_errors::Error::RepositoryMetadataChanged { role: "common directory", ref path })
                if *path == checkout.join(".git")
        ),
        "{reopened:?}"
    );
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
        Err(shared_errors::Error::RepositoryMetadataChanged { role: "common directory", ref path })
            if *path == checkout.join(".git")
    ));
}
