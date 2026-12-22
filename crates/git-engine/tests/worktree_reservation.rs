#![cfg(target_os = "linux")]

use git2::{Repository, Signature};
use shared_errors::Error;

const RESERVATION_LOCK_FILE: &str = "gitvane-checkout.lock";
const RESERVATION_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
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

fn held_reservation(repository: &Repository) -> (std::fs::File, u64) {
    use rustix::fs::{FlockOperation, flock};
    use std::os::unix::fs::MetadataExt;

    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(repository.commondir().join(RESERVATION_LOCK_FILE))
        .expect("reservation lock");
    flock(&lock, FlockOperation::LockExclusive).expect("hold reservation");
    let inode = lock.metadata().expect("reservation metadata").ino();
    (lock, inode)
}

fn reservation_waiter_visible(inode: u64) -> bool {
    let locks = std::fs::read_to_string("/proc/locks").expect("read kernel locks");
    let mut held = 0;
    let mut waiting = 0;
    for line in locks.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let is_waiter = fields.get(1) == Some(&"->");
        let kind = if is_waiter { 2 } else { 1 };
        let key = if is_waiter { 6 } else { 5 };
        if fields.get(kind) != Some(&"FLOCK") {
            continue;
        }
        let lock_inode = fields
            .get(key)
            .expect("lock identity")
            .rsplit_once(':')
            .expect("lock inode")
            .1
            .parse::<u64>()
            .expect("numeric lock inode");
        if lock_inode == inode {
            if is_waiter {
                waiting += 1;
            } else {
                held += 1;
            }
        }
    }
    assert_eq!(held, 1, "held reservation population");
    waiting == 1
}

fn await_reservation_waiter(inode: u64, receiver: &std::sync::mpsc::Receiver<Result<(), Error>>) {
    let deadline = std::time::Instant::now() + RESERVATION_WAIT;
    loop {
        if reservation_waiter_visible(inode) {
            return;
        }
        match receiver.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                panic!("operation thread disconnected")
            }
            Ok(result) => panic!("operation returned before reservation: {result:?}"),
        }
        assert!(std::time::Instant::now() < deadline, "operation never attempted reservation");
        std::thread::yield_now();
    }
}

#[test]
fn branch_worktree_add_waits_for_checkout_reservation() {
    let (directory, repository) = reservation_fixture();
    let (lock, inode) = held_reservation(&repository);
    let path = directory.path().to_str().expect("fixture path").to_owned();
    let (sender, receiver) = std::sync::mpsc::channel();
    let operation = std::thread::spawn(move || {
        let result = git_engine::add_worktree(
            &path,
            "reserved",
            "reserved",
            "reserved",
            crate::git_environment::GitEnvironmentPolicy::ScrubInherited,
        )
        .map(|_| ());
        sender.send(result).expect("send add result");
    });
    await_reservation_waiter(inode, &receiver);
    drop(lock);
    receiver.recv_timeout(OPERATION_WAIT).expect("add result").expect("worktree add");
    operation.join().expect("add thread");
    assert_eq!(repository.worktrees().expect("registered worktrees").len(), 1);
}
