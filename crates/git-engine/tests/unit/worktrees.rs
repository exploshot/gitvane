use super::{get_worktree_states, get_worktree_states_with_hook};
use crate::repository::{repository_metadata, with_repository_binding};
use git2::{Repository, Signature, WorktreeAddOptions};
use shared_errors::Error;

#[cfg(target_os = "linux")]
const RESERVATION_LOCK_FILE: &str = "gitvane-checkout.lock";
#[cfg(target_os = "linux")]
const RESERVATION_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
#[cfg(target_os = "linux")]
const OPERATION_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
#[test]
fn branch_worktree_add_waits_for_checkout_reservation() {
    let (directory, repository) = reservation_fixture();
    let (lock, inode) = held_reservation(&repository);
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
    await_reservation_waiter(inode, &receiver);
    drop(lock);
    receiver.recv_timeout(OPERATION_WAIT).expect("add result").expect("worktree add");
    operation.join().expect("add thread");
    assert_eq!(repository.worktrees().expect("registered worktrees").len(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn agent_registration_prune_waits_for_checkout_reservation() {
    let (directory, repository) = reservation_fixture();
    let path = directory.path().to_str().expect("fixture path");
    let added = super::add_worktree(
        path,
        "prunable",
        "prunable",
        "prunable",
        crate::git_environment::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree add");
    assert_eq!(repository.worktrees().expect("registered worktrees").len(), 1);
    let (lock, inode) = held_reservation(&repository);
    let path = directory.path().to_path_buf();
    let checkout = std::path::PathBuf::from(added.worktree.path);
    let (sender, receiver) = std::sync::mpsc::channel();
    let operation = std::thread::spawn(move || {
        let result = Repository::open(path)
            .map_err(|error| crate::repository::git_err("prune", error))
            .and_then(|repo| {
                super::prune_agent_worktree_registration(&repo, "prunable", &checkout)
            });
        sender.send(result).expect("send prune result");
    });
    await_reservation_waiter(inode, &receiver);
    drop(lock);
    receiver.recv_timeout(OPERATION_WAIT).expect("prune result").expect("registration prune");
    operation.join().expect("prune thread");
    assert_eq!(repository.worktrees().expect("registered worktrees").len(), 0);
}

#[cfg(unix)]
const FIRST_WORKTREE: &str = "first";
#[cfg(unix)]
const SECOND_WORKTREE: &str = "second";
#[cfg(unix)]
const EXPECTED_REGISTERED_WORKTREES: usize = 2;
#[cfg(unix)]
const EXPECTED_VISITED_LINKED_WORKTREES: usize = 1;

#[cfg(unix)]
struct WorktreeRemovalDuringIteration {
    admin_root: std::path::PathBuf,
    linked_seen: usize,
    removed: bool,
    error: Option<String>,
}

#[cfg(unix)]
unsafe extern "C" {
    fn git_repository_open(
        output: *mut *mut std::ffi::c_void,
        path: *const std::ffi::c_char,
    ) -> std::ffi::c_int;
    fn git_repository_free(repository: *mut std::ffi::c_void);
    fn git_repository_path(repository: *const std::ffi::c_void) -> *const std::ffi::c_char;
    fn git_repository_foreach_worktree(
        repository: *mut std::ffi::c_void,
        callback: Option<
            unsafe extern "C" fn(*mut std::ffi::c_void, *mut std::ffi::c_void) -> std::ffi::c_int,
        >,
        payload: *mut std::ffi::c_void,
    ) -> std::ffi::c_int;
}

#[cfg(unix)]
unsafe extern "C" fn remove_next_worktree(
    repository: *mut std::ffi::c_void,
    payload: *mut std::ffi::c_void,
) -> std::ffi::c_int {
    use std::os::unix::ffi::OsStrExt;

    let state = unsafe { &mut *payload.cast::<WorktreeRemovalDuringIteration>() };
    let raw_path = unsafe { git_repository_path(repository) };
    if raw_path.is_null() {
        state.error = Some("repository path is missing".to_owned());
        return -1;
    }
    let bytes = unsafe { std::ffi::CStr::from_ptr(raw_path) }.to_bytes();
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(bytes));
    let other = match path.file_name().and_then(|name| name.to_str()) {
        Some(FIRST_WORKTREE) => SECOND_WORKTREE,
        Some(SECOND_WORKTREE) => FIRST_WORKTREE,
        _ => return 0,
    };
    state.linked_seen += 1;
    match std::fs::remove_dir_all(state.admin_root.join(other)) {
        Ok(()) => {
            state.removed = true;
            0
        }
        Err(error) => {
            state.error = Some(error.to_string());
            -1
        }
    }
}

#[cfg(unix)]
#[test]
fn libgit2_worktree_iteration_skips_admin_removed_after_listing() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("fixture repository");
    let tree_oid = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_oid).expect("tree");
    let signature = Signature::now("GitVane", "gitvane@example.test").expect("signature");
    let commit_oid = repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let commit = repository.find_commit(commit_oid).expect("fixture commit");
    for name in [FIRST_WORKTREE, SECOND_WORKTREE] {
        let branch = repository.branch(name, &commit, false).expect("worktree branch");
        let mut options = WorktreeAddOptions::new();
        options.reference(Some(branch.get()));
        repository
            .worktree(name, &directory.path().join(name), Some(&options))
            .expect("linked worktree");
    }
    assert_eq!(
        repository.worktrees().expect("registered worktrees").len(),
        EXPECTED_REGISTERED_WORKTREES
    );

    let path = std::ffi::CString::new(directory.path().to_str().expect("fixture path"))
        .expect("repository path CString");
    let mut raw_repository = std::ptr::null_mut();
    let opened = unsafe { git_repository_open(&mut raw_repository, path.as_ptr()) };
    assert_eq!(opened, 0, "raw repository open");
    let mut state = WorktreeRemovalDuringIteration {
        admin_root: repository.commondir().join("worktrees"),
        linked_seen: 0,
        removed: false,
        error: None,
    };
    let result = unsafe {
        git_repository_foreach_worktree(
            raw_repository,
            Some(remove_next_worktree),
            (&mut state as *mut WorktreeRemovalDuringIteration).cast(),
        )
    };
    unsafe { git_repository_free(raw_repository) };
    assert_eq!(result, 0, "iteration result: {:?}", state.error);
    assert!(state.removed, "linked admin was not removed");
    assert_eq!(state.linked_seen, EXPECTED_VISITED_LINKED_WORKTREES);
}

#[test]
fn bulk_worktree_states_propagates_linked_metadata_race_without_row_error() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let linked = root.path().join("linked");
    let repository = Repository::init(&checkout).expect("repository");
    let signature = Signature::now("Fixture", "fixture@example.test").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_id).expect("tree lookup");
    let initial = repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let parent = repository.find_commit(initial).expect("initial lookup");
    let branch = repository.branch("linked", &parent, false).expect("linked branch");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repository.worktree("linked", &linked, Some(&options)).expect("linked worktree");
    let checkout = checkout.canonicalize().expect("canonical checkout");
    let linked = linked.canonicalize().expect("canonical linked checkout");
    let selected_metadata =
        repository_metadata(checkout.to_str().expect("checkout path")).expect("selected metadata");
    let linked_metadata =
        repository_metadata(linked.to_str().expect("linked path")).expect("linked metadata");
    let parked = root.path().join("parked-linked");
    let paths = vec![linked.to_str().expect("linked path").to_owned()];
    let registered_population = repository.worktrees().expect("registered worktrees").len();
    assert!(registered_population > 0);
    assert_eq!(paths.len(), registered_population);

    with_repository_binding(&checkout, &selected_metadata, || {
        let raced = get_worktree_states_with_hook(
            checkout.to_str().expect("checkout path"),
            &paths,
            |path| {
                assert_eq!(path, linked.as_path());
                std::fs::rename(&linked, &parked).expect("park linked checkout");
                std::fs::create_dir(&linked).expect("replace linked checkout");
                let failure = with_repository_binding(&linked, &linked_metadata, || Ok(()));
                std::fs::remove_dir(&linked).expect("remove replacement checkout");
                std::fs::rename(&parked, &linked).expect("restore linked checkout");
                failure
            },
        );
        assert!(matches!(raced, Err(Error::RepositoryMetadataChanged { .. })));
        let restored = get_worktree_states(checkout.to_str().expect("checkout path"), &paths)?;
        assert_eq!(restored.len(), registered_population);
        assert!(restored[0].state.is_some());
        assert!(restored[0].error.is_none());
        Ok(())
    })
    .expect("linked state refresh");
}
