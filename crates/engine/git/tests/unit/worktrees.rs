#![cfg(target_os = "linux")]

use git2::{Repository, Signature};

const RESERVATION_LOCK_FILE: &str = "gitvane-checkout.lock";
const RESERVATION_OBSERVATION: std::time::Duration = std::time::Duration::from_millis(200);
const OPERATION_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

fn reservation_fixture() -> (tempfile::TempDir, Repository) {
    let (directory, repository) = test_support::repository();
    let tree_oid = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_oid).expect("tree");
    let signature = Signature::now("GitVane", "gitvane@example.test").expect("signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    drop(tree);
    (directory, repository)
}

fn held_reservation(repository: &Repository) -> std::fs::File {
    use rustix::fs::{FlockOperation, flock};

    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(repository.commondir().join(RESERVATION_LOCK_FILE))
        .expect("reservation lock");
    flock(&lock, FlockOperation::LockExclusive).expect("hold reservation");
    lock
}

#[test]
fn branch_worktree_add_waits_for_checkout_reservation() {
    let (directory, repository) = reservation_fixture();
    let lock = held_reservation(&repository);
    let path = directory.path().to_str().expect("fixture path").to_owned();
    let (sender, receiver) = std::sync::mpsc::channel();
    let operation = std::thread::spawn(move || {
        let result = super::add_worktree(
            &path,
            "reserved",
            "reserved",
            "reserved",
            crate::git_environment::GitEnvironmentPolicy::ScrubInherited,
        )
        .map(|_| ());
        sender.send(result).expect("send add result");
    });
    let waited = receiver.recv_timeout(RESERVATION_OBSERVATION);
    drop(lock);
    assert!(matches!(waited, Err(std::sync::mpsc::RecvTimeoutError::Timeout)), "{waited:?}");
    receiver.recv_timeout(OPERATION_WAIT).expect("add result").expect("worktree add");
    operation.join().expect("add thread");
    assert_eq!(repository.worktrees().expect("registered worktrees").len(), 1);
}

fn half_made_add(
    admin_files: &[(&str, &str)],
    gitlink: Option<&str>,
) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let (directory, repository) = reservation_fixture();
    let admin = repository.commondir().join("worktrees").join("half");
    let target = directory.path().join("half-target");
    std::fs::create_dir_all(&admin).expect("admin directory");
    std::fs::create_dir(&target).expect("target directory");
    for (name, contents) in admin_files {
        std::fs::write(admin.join(name), contents).expect("admin file");
    }
    if let Some(contents) = gitlink {
        let contents = contents.replace("ADMIN", admin.to_str().expect("admin path"));
        std::fs::write(target.join(".git"), contents).expect("gitlink");
    }
    super::creation::remove_unlinked_partial_add(&admin, &target).expect("cleanup");
    (directory, admin, target)
}

#[test]
fn a_half_made_add_leaves_neither_folder_nor_registration() {
    for (admin_files, gitlink) in [
        (&[("commondir", "../..\n")][..], Some("")),
        (&[("commondir", "../..\n"), ("gitdir", "")][..], Some("gitdir: ADMIN/\n")),
        (&[][..], None),
    ] {
        let (_directory, admin, target) = half_made_add(admin_files, gitlink);
        assert!(!admin.exists(), "{admin_files:?}");
        assert!(!target.exists(), "{admin_files:?}");
    }
}

#[test]
fn a_registration_that_is_not_provably_ours_stays() {
    let (_directory, admin, _target) = half_made_add(&[("commondir", "../..\n")], None);
    assert!(admin.join("commondir").exists());
}
