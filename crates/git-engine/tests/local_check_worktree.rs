#![cfg(unix)]

use git_engine::{
    create_local_check_worktree, preview_source_context, recover_local_check_worktree,
};
use git2::{Repository, Signature};

const AUTHOR: &str = "GitVane";
const EMAIL: &str = "checks@gitvane.invalid";
const MESSAGE: &str = "fixture";
const RESERVATION_LOCK_FILE: &str = "gitvane-checkout.lock";
const ADMIN_DIRECTORY: &str = "worktrees";
const REMOVING_WORKTREE: &str = "removing-agent-worktree";
const RESERVATION_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
const CREATION_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

#[test]
fn local_check_worktree_detaches_at_requested_head_and_removes_temporary_branch() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("fixture repository");
    let tree_oid = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_oid).expect("tree");
    let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
    let head_oid = repository
        .commit(Some("HEAD"), &signature, &signature, MESSAGE, &tree, &[])
        .expect("fixture commit");
    let path = directory.path().to_str().expect("fixture path");

    let worktree = create_local_check_worktree(path, &head_oid.to_string()).expect("worktree");
    let isolated = Repository::open(worktree.path()).expect("isolated repository");
    assert!(isolated.head_detached().expect("head state"));
    assert_eq!(isolated.head().expect("head").target(), Some(head_oid));

    let references = repository
        .references()
        .expect("list references")
        .map(|reference| reference.expect("reference").name().expect("reference name").to_owned())
        .collect::<Vec<_>>();
    assert!(!references.is_empty(), "source reference population");
    let temporary_references = references
        .iter()
        .filter(|name| name.starts_with("refs/heads/gitvane/") || name.starts_with("refs/gitvane/"))
        .collect::<Vec<_>>();
    assert_eq!(temporary_references.len(), 0, "temporary reference population");

    drop(isolated);
    let worktree_path = worktree.path().to_path_buf();
    let common_repository_path = worktree.common_repository_path().to_path_buf();
    worktree.remove().expect("remove worktree");
    assert!(!worktree_path.exists(), "worktree directory remains");
    let common_repository = Repository::open(common_repository_path).expect("common repository");
    assert_eq!(common_repository.worktrees().expect("list worktrees").len(), 0);
}

#[test]
fn interrupted_local_check_worktree_with_independent_directory_name_is_recovered() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("fixture repository");
    let tree_oid = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_oid).expect("tree");
    let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
    let head_oid = repository
        .commit(Some("HEAD"), &signature, &signature, MESSAGE, &tree, &[])
        .expect("fixture commit");
    let active_path = directory.path().to_str().expect("active path");
    let workspace =
        create_local_check_worktree(active_path, &head_oid.to_string()).expect("managed workspace");
    let (active_context, _) = preview_source_context(active_path).expect("active context");
    let (managed_context, _) =
        preview_source_context(workspace.path().to_str().expect("managed path"))
            .expect("managed context");
    assert_ne!(active_context, managed_context);
    let common = workspace.common_repository_path().to_path_buf();
    let name = workspace.name().to_owned();
    let path = workspace.path().to_path_buf();
    assert_ne!(path.file_name().and_then(|part| part.to_str()), Some(name.as_str()));
    std::mem::forget(workspace);
    assert_eq!(repository.worktrees().expect("registered worktrees").len(), 1);

    recover_local_check_worktree(&common, &name, &path).expect("recovered workspace");
    assert!(!path.exists());
    assert_eq!(repository.worktrees().expect("registered worktrees").len(), 0);
    assert_eq!(repository.head().expect("active head").target(), Some(head_oid));
    recover_local_check_worktree(&common, &name, &path).expect("idempotent recovery");
}

#[test]
fn local_check_worktree_creation_waits_for_concurrent_worktree_removal() {
    use rustix::fs::{FlockOperation, flock};
    use std::sync::mpsc;

    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("fixture repository");
    let tree_oid = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_oid).expect("tree");
    let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
    let head_oid = repository
        .commit(Some("HEAD"), &signature, &signature, MESSAGE, &tree, &[])
        .expect("fixture commit");
    let common = repository.path().to_path_buf();
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(common.join(RESERVATION_LOCK_FILE))
        .expect("reservation lock");
    flock(&lock, FlockOperation::LockExclusive).expect("hold reservation");

    let removing = common.join(ADMIN_DIRECTORY).join(REMOVING_WORKTREE);
    std::fs::create_dir_all(&removing).expect("removing admin directory");
    std::fs::write(removing.join("HEAD"), format!("{head_oid}\n")).expect("removing HEAD");
    let removed_worktree = directory.path().join(REMOVING_WORKTREE);
    let gitdir = removed_worktree.join(".git");
    std::fs::write(removing.join("gitdir"), gitdir.to_str().expect("removing gitdir path"))
        .expect("removing gitdir");
    std::fs::write(removing.join("commondir"), common.to_str().expect("common path"))
        .expect("removing commondir");
    let listed = repository.worktrees().expect("list worktrees");
    assert_eq!(listed.len(), 1, "half-removed worktree population");
    assert_eq!(listed.get(0).expect("listed worktree name"), Some(REMOVING_WORKTREE));
    assert!(!removed_worktree.exists(), "removing worktree directory is absent");
    let stale = repository.find_worktree(REMOVING_WORKTREE).expect("half-removed worktree");
    assert!(stale.validate().is_err(), "half-removed worktree is invalid");

    let path = directory.path().to_str().expect("fixture path").to_owned();
    let (sender, receiver) = mpsc::channel();
    let creation = std::thread::spawn(move || {
        sender
            .send(create_local_check_worktree(&path, &head_oid.to_string()))
            .expect("send creation result");
    });

    let blocked =
        matches!(receiver.recv_timeout(RESERVATION_WAIT), Err(mpsc::RecvTimeoutError::Timeout));
    std::fs::remove_dir_all(&removing).expect("finish removal");
    drop(lock);

    let result = receiver.recv_timeout(CREATION_WAIT).expect("creation result");
    creation.join().expect("creation thread");
    assert!(blocked, "creation raced a worktree removal holding the checkout reservation");
    let worktree = result.expect("local check worktree");
    let isolated = Repository::open(worktree.path()).expect("isolated repository");
    assert_eq!(isolated.head().expect("head").target(), Some(head_oid));
    drop(isolated);
    worktree.remove().expect("remove worktree");
    assert_eq!(repository.worktrees().expect("list worktrees").len(), 0);
}
