#![cfg(target_os = "linux")]

use git2::{Repository, Signature};

const RESERVATION_LOCK_FILE: &str = "gitvane-checkout.lock";
const RESERVATION_OBSERVATION: std::time::Duration = std::time::Duration::from_millis(200);
const OPERATION_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

fn reservation_fixture() -> (tempfile::TempDir, Repository) {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("fixture repository");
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
