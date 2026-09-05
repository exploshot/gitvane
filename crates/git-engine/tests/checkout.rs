pub mod common;

use std::path::Path;

use common::bare_remote::{
    BareRemoteFixture, DIRTY_CONTENT, FETCH_REFSPEC, INITIAL_CONTENT, MAIN_BRANCH, ORIGIN,
    REMOTE_CONTENT, TRACKED_FILE,
};
use git2::{BranchType, Oid};
use git_engine::{checkout_branch, create_branch, delete_branch};
use shared_errors::Error;
use shared_types::{BranchCreateRequest, BranchDeleteRequest, CheckoutRequest};

const TOPIC: &str = "topic";
const TOPIC_REF: &str = "refs/heads/topic";
const TOPIC_TRACKING: &str = "refs/remotes/origin/topic";
const OTHER_FILE: &str = "unrelated.txt";

fn repo_path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}

fn create(fixture: &BareRemoteFixture, name: &str, start: &str) -> Result<(), Error> {
    create_branch(
        repo_path(fixture),
        &BranchCreateRequest { branch_name: name.into(), start_point: start.into() },
    )
}

fn checkout(
    fixture: &BareRemoteFixture,
    target: &str,
) -> Result<shared_types::CheckoutOutcome, Error> {
    checkout_branch(repo_path(fixture), &CheckoutRequest { target: target.into() })
}

fn delete(fixture: &BareRemoteFixture, name: &str, force: bool) -> Result<(), Error> {
    delete_branch(repo_path(fixture), &BranchDeleteRequest { branch_name: name.into() }, force)
}

fn remote_topic(fixture: &BareRemoteFixture) -> Oid {
    let oid = fixture.advance_remote();
    fixture.local.find_remote(ORIGIN).unwrap().fetch(&[FETCH_REFSPEC], None, None).unwrap();
    create(fixture, TOPIC, &oid.to_string()).unwrap();
    oid
}

fn assert_refused(error: Error) {
    match error {
        Error::Git { operation, detail } => {
            assert_eq!(operation, "checkout_refused");
            assert!(detail.contains(TRACKED_FILE));
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn clean_checkout_moves_head_and_rewrites_worktree() {
    let fixture = BareRemoteFixture::new("checkout-clean");
    assert!(fixture.root().is_dir());
    let oid = remote_topic(&fixture);
    let outcome = checkout(&fixture, TOPIC).unwrap();
    assert_eq!(outcome.head_oid, Some(oid.to_string()));
    assert_eq!(outcome.branch_name.as_deref(), Some(TOPIC));
    assert!(outcome.refusal_reason.is_none());
    assert_eq!(fixture.local.head().unwrap().name(), Some(TOPIC_REF));
    assert_eq!(
        std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        REMOTE_CONTENT.as_bytes()
    );
}

#[test]
fn dirty_worktree_checkout_is_refused_and_preserves_bytes() {
    let fixture = BareRemoteFixture::new("checkout-dirty");
    remote_topic(&fixture);
    fixture.dirty_worktree();
    let head = fixture.local.head().unwrap().target();
    let index = std::fs::read(fixture.local.path().join("index")).unwrap();
    assert_refused(checkout(&fixture, TOPIC).unwrap_err());
    assert_eq!(
        std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        DIRTY_CONTENT.as_bytes()
    );
    assert_eq!(fixture.local.head().unwrap().target(), head);
    assert_eq!(std::fs::read(fixture.local.path().join("index")).unwrap(), index);
}

#[test]
fn staged_checkout_is_refused_and_preserves_index() {
    let fixture = BareRemoteFixture::new("checkout-staged");
    remote_topic(&fixture);
    fixture.dirty_worktree();
    let mut index = fixture.local.index().unwrap();
    index.add_path(Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
    let staged = std::fs::read(fixture.local.path().join("index")).unwrap();
    assert_refused(checkout(&fixture, TOPIC).unwrap_err());
    assert_eq!(std::fs::read(fixture.local.path().join("index")).unwrap(), staged);
    assert_eq!(
        std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        DIRTY_CONTENT.as_bytes()
    );
}

#[test]
fn remote_checkout_creates_local_branch_with_upstream() {
    let fixture = BareRemoteFixture::new("checkout-remote");
    let oid = remote_topic(&fixture);
    delete(&fixture, TOPIC, true).unwrap();
    fixture.local.reference(TOPIC_TRACKING, oid, false, "test remote branch").unwrap();
    checkout(&fixture, TOPIC_TRACKING).unwrap();
    let branch = fixture.local.find_branch(TOPIC, BranchType::Local).unwrap();
    assert_eq!(branch.get().target(), Some(oid));
    assert_eq!(branch.upstream().unwrap().get().name(), Some(TOPIC_TRACKING));
    assert!(branch.is_head());
}

#[test]
fn create_branch_from_explicit_oid() {
    let fixture = BareRemoteFixture::new("branch-create-oid");
    let initial = fixture.local.head().unwrap().target().unwrap();
    fixture.diverge();
    create(&fixture, TOPIC, &initial.to_string()).unwrap();
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).unwrap().get().target(),
        Some(initial)
    );
}

#[test]
fn create_branch_from_explicit_ref() {
    let fixture = BareRemoteFixture::new("branch-create-ref");
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).unwrap().get().target(),
        fixture.local.head().unwrap().target()
    );
}

#[test]
fn duplicate_branch_name_is_refused() {
    let fixture = BareRemoteFixture::new("branch-duplicate");
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    let original = fixture.local.find_branch(TOPIC, BranchType::Local).unwrap().get().target();
    let oid = fixture.advance_remote();
    fixture.local.find_remote(ORIGIN).unwrap().fetch(&[FETCH_REFSPEC], None, None).unwrap();
    assert!(create(&fixture, TOPIC, &oid.to_string()).is_err());
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).unwrap().get().target(),
        original
    );
}

#[test]
fn malformed_branch_name_is_refused() {
    let fixture = BareRemoteFixture::new("branch-malformed");
    assert!(matches!(
        create(&fixture, "invalid..branch", MAIN_BRANCH),
        Err(Error::Validation { .. })
    ));
    assert_eq!(fixture.local.head().unwrap().shorthand(), Some(MAIN_BRANCH));
}

#[test]
fn delete_refuses_current_head_even_with_opt_in() {
    let fixture = BareRemoteFixture::new("branch-delete-head");
    assert!(delete(&fixture, MAIN_BRANCH, true).is_err());
    assert_eq!(fixture.local.head().unwrap().shorthand(), Some(MAIN_BRANCH));
}

#[test]
fn delete_unmerged_branch_requires_explicit_opt_in() {
    let fixture = BareRemoteFixture::new("branch-delete-unmerged");
    let oid = remote_topic(&fixture);
    assert!(delete(&fixture, TOPIC, false).is_err());
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).unwrap().get().target(),
        Some(oid)
    );
    delete(&fixture, TOPIC, true).unwrap();
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).err().unwrap().code(),
        git2::ErrorCode::NotFound
    );
}

#[test]
fn delete_merged_branch_without_opt_in() {
    let fixture = BareRemoteFixture::new("branch-delete-merged");
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    fixture.local.find_branch(TOPIC, BranchType::Local).unwrap();
    delete(&fixture, TOPIC, false).unwrap();
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).err().unwrap().code(),
        git2::ErrorCode::NotFound
    );
}

#[test]
fn checkout_preserves_unrelated_untracked_file() {
    let fixture = BareRemoteFixture::new("checkout-untracked");
    remote_topic(&fixture);
    let path = fixture.local.workdir().unwrap().join(OTHER_FILE);
    std::fs::write(&path, INITIAL_CONTENT).unwrap();
    checkout(&fixture, TOPIC).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), INITIAL_CONTENT.as_bytes());
}
