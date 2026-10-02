use crate::common;

use std::path::Path;

use common::{
    bare_remote::{
        BareRemoteFixture, DIRTY_CONTENT, FETCH_REFSPEC, INITIAL_CONTENT, LOCAL_CONTENT,
        LOCAL_MESSAGE, MAIN_REF, ORIGIN, PUSH_REFSPEC, REMOTE_CONTENT, TRACKED_FILE, TRACKING_REF,
    },
    commit_all, write_file,
};
use git2::{ErrorCode, Status, build::CheckoutBuilder};

const PUSH_FIXTURE: &str = "bare-remote-push";
const FETCH_FIXTURE: &str = "bare-remote-fetch";
const DIVERGE_FIXTURE: &str = "bare-remote-diverge";
const DIRTY_FIXTURE: &str = "bare-remote-dirty";
const ISOLATION_FIXTURE: &str = "bare-remote-isolation";
const CLEANUP_FIXTURE: &str = "bare-remote-cleanup";
const FIRST_PARENT: usize = 0;

#[test]
fn pushing_from_clone_updates_bare_remote_branch() {
    let fixture = BareRemoteFixture::new(PUSH_FIXTURE);
    let initial = fixture.remote.refname_to_id(MAIN_REF).unwrap();
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), initial);
    let origin = fixture.local.find_remote(ORIGIN).unwrap();
    assert_eq!(
        std::fs::canonicalize(origin.url().unwrap()).unwrap(),
        fixture.remote.path().canonicalize().unwrap()
    );
    drop(origin);
    write_file(fixture.local.workdir().unwrap(), TRACKED_FILE, LOCAL_CONTENT);
    {
        let mut index = fixture.local.index().unwrap();
        index.add_path(Path::new(TRACKED_FILE)).unwrap();
        index.write().unwrap();
    }
    let pushed = commit_all(&fixture.local, LOCAL_MESSAGE, Some(initial));
    assert_ne!(pushed, initial);
    fixture.local.find_remote(ORIGIN).unwrap().push(&[PUSH_REFSPEC], None).unwrap();
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), pushed);
    assert_eq!(
        fixture.remote.find_commit(pushed).unwrap().parent_id(FIRST_PARENT).unwrap(),
        initial
    );
}

#[test]
fn fetching_imports_remote_commit_and_updates_tracking_branch() {
    let fixture = BareRemoteFixture::new(FETCH_FIXTURE);
    let initial = fixture.local.head().unwrap().target().unwrap();
    let remote_commit = fixture.advance_remote();
    assert_ne!(remote_commit, initial);
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), initial);
    assert_eq!(fixture.local.find_commit(remote_commit).err().unwrap().code(), ErrorCode::NotFound);
    fixture.local.find_remote(ORIGIN).unwrap().fetch(&[FETCH_REFSPEC], None, None).unwrap();
    assert_eq!(fixture.local.refname_to_id(TRACKING_REF).unwrap(), remote_commit);
    let fetched = fixture.local.find_commit(remote_commit).unwrap();
    assert_eq!(fetched.parent_id(FIRST_PARENT).unwrap(), initial);
    let tree = fetched.tree().unwrap();
    let entry = tree.get_path(Path::new(TRACKED_FILE)).unwrap();
    assert_eq!(fixture.local.find_blob(entry.id()).unwrap().content(), REMOTE_CONTENT.as_bytes());
    assert_eq!(fixture.local.head().unwrap().target().unwrap(), initial);
}

#[test]
fn diverged_remote_rejects_non_fast_forward_push() {
    let fixture = BareRemoteFixture::new(DIVERGE_FIXTURE);
    let base = fixture.local.head().unwrap().target().unwrap();
    let (local, remote) = fixture.diverge();
    assert_ne!(local, remote);
    assert_eq!(fixture.local.find_commit(local).unwrap().parent_id(FIRST_PARENT).unwrap(), base);
    assert_eq!(fixture.remote.find_commit(remote).unwrap().parent_id(FIRST_PARENT).unwrap(), base);
    let error = fixture.local.find_remote(ORIGIN).unwrap().push(&[PUSH_REFSPEC], None).unwrap_err();
    assert_eq!(error.code(), ErrorCode::NotFastForward);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), remote);
    assert_eq!(fixture.local.head().unwrap().target().unwrap(), local);
}

#[test]
fn dirty_worktree_refuses_safe_checkout_of_conflicting_remote_commit() {
    let fixture = BareRemoteFixture::new(DIRTY_FIXTURE);
    let initial = fixture.local.head().unwrap().target().unwrap();
    let remote = fixture.advance_remote();
    fixture.local.find_remote(ORIGIN).unwrap().fetch(&[FETCH_REFSPEC], None, None).unwrap();
    fixture.dirty_worktree();
    assert_eq!(fixture.local.status_file(Path::new(TRACKED_FILE)).unwrap(), Status::WT_MODIFIED);
    let target = fixture.local.find_commit(remote).unwrap().into_object();
    let error =
        fixture.local.checkout_tree(&target, Some(CheckoutBuilder::new().safe())).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Conflict);
    assert_eq!(
        std::fs::read_to_string(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        DIRTY_CONTENT
    );
    assert_eq!(fixture.local.head().unwrap().target().unwrap(), initial);
}

#[test]
fn same_named_fixtures_have_independent_directories_and_worktrees() {
    let first = BareRemoteFixture::new(ISOLATION_FIXTURE);
    let second = BareRemoteFixture::new(ISOLATION_FIXTURE);
    assert_ne!(first.root(), second.root());
    first.dirty_worktree();
    assert_eq!(
        std::fs::read_to_string(second.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        INITIAL_CONTENT
    );
    assert_eq!(second.local.status_file(Path::new(TRACKED_FILE)).unwrap(), Status::CURRENT);
    let first_root = first.root().to_path_buf();
    drop(first);
    assert!(!first_root.exists());
    assert!(second.root().is_dir());
}

#[test]
fn dropping_fixture_removes_bare_remote_and_clone() {
    let fixture = BareRemoteFixture::new(CLEANUP_FIXTURE);
    let root = fixture.root().to_path_buf();
    let bare = fixture.remote.path().to_path_buf();
    let local = fixture.local.workdir().unwrap().to_path_buf();
    assert!(bare.starts_with(&root));
    assert!(local.starts_with(&root));
    assert!(bare.is_dir());
    assert!(local.is_dir());
    drop(fixture);
    assert!(!bare.exists());
    assert!(!local.exists());
    assert!(!root.exists());
}
