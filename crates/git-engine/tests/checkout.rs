use crate::common;

use std::path::Path;

use common::bare_remote::{
    BareRemoteFixture, DIRTY_CONTENT, FETCH_REFSPEC, INITIAL_CONTENT, MAIN_BRANCH, ORIGIN,
    REMOTE_CONTENT, TRACKED_FILE, TRACKING_REF,
};
use git_engine::{checkout_branch, create_branch, delete_branch, inspect_context_target};
use git2::{BranchType, Oid};
use shared_errors::{Error, ErrorClass};
use shared_types::{BranchCreateRequest, BranchDeleteRequest, CheckoutRequest};

const TOPIC: &str = "topic";
const TOPIC_REF: &str = "refs/heads/topic";
const TOPIC_TRACKING: &str = "refs/remotes/origin/topic";
const TOPIC_UPSTREAM: &str = "origin/topic";
const RESERVED_BRANCH: &str = "reserved";
const OTHER_FILE: &str = "unrelated.txt";
#[cfg(unix)]
const SECONDARY_BRANCH: &str = "secondary";
#[cfg(unix)]
const CHECKOUT_PARTICIPANTS: usize = 3;
#[cfg(unix)]
const RESERVATION_LOCK_FILE: &str = "gitvane-checkout.lock";
#[cfg(unix)]
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(1);
#[cfg(unix)]
const CHECKOUT_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

fn repo_path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}

fn create(fixture: &BareRemoteFixture, name: &str, start: &str) -> Result<(), Error> {
    create_branch(
        repo_path(fixture),
        &BranchCreateRequest { branch_name: name.into(), start_point: start.into() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
}

fn checkout(
    fixture: &BareRemoteFixture,
    target: &str,
) -> Result<shared_types::CheckoutOutcome, Error> {
    checkout_branch(
        repo_path(fixture),
        &CheckoutRequest { target: target.into() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
}

const UNMERGED_DETAIL: &str = "is not merged into HEAD, its upstream or any remote branch";
const MISSING_WORKTREE_DETAIL: &str = "the worktree directory is missing";

fn delete(fixture: &BareRemoteFixture, name: &str, force: bool) -> Result<(), Error> {
    delete_branch(
        repo_path(fixture),
        &BranchDeleteRequest { branch_name: name.into(), force, expected_tip_oid: None },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
}

fn delete_at_tip(
    fixture: &BareRemoteFixture,
    name: &str,
    force: bool,
    expected_tip_oid: &Oid,
) -> Result<(), Error> {
    delete_branch(
        repo_path(fixture),
        &BranchDeleteRequest {
            branch_name: name.into(),
            force,
            expected_tip_oid: Some(expected_tip_oid.to_string()),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
}

#[test]
fn context_target_reports_merge_reachability_and_refuses_a_stale_branch_tip() {
    let fixture = BareRemoteFixture::new("context-target");
    let initial = fixture.local.head().unwrap().target().unwrap();
    create(&fixture, "merged", &initial.to_string()).unwrap();
    let topic = remote_topic(&fixture);
    fixture
        .local
        .find_reference(TRACKING_REF)
        .unwrap()
        .set_target(initial, "fixture upstream behind topic")
        .unwrap();
    let unmerged =
        inspect_context_target(repo_path(&fixture), &topic.to_string(), Some(TOPIC)).unwrap();
    assert_eq!(unmerged.branch_merged, Some(false));
    assert_eq!(unmerged.branch_checked_out, Some(false));
    assert!(!unmerged.rewrite_reachable);
    assert!(unmerged.has_parent);
    assert!(!unmerged.has_older_neighbor);
    let merged =
        inspect_context_target(repo_path(&fixture), &initial.to_string(), Some("merged")).unwrap();
    assert_eq!(merged.branch_merged, Some(true));
    assert!(merged.rewrite_reachable);
    assert!(!merged.has_parent);
    assert!(
        inspect_context_target(repo_path(&fixture), &initial.to_string(), Some(TOPIC)).is_err()
    );
    checkout(&fixture, TOPIC).unwrap();
    let current =
        inspect_context_target(repo_path(&fixture), &topic.to_string(), Some(TOPIC)).unwrap();
    assert_eq!(current.branch_merged, Some(true));
    assert_eq!(current.branch_checked_out, Some(true));
    assert!(current.rewrite_reachable);
    assert!(!current.interactive_rebase_range);
    let root_range =
        inspect_context_target(repo_path(&fixture), &initial.to_string(), None).unwrap();
    assert!(root_range.interactive_rebase_range);
    assert!(!root_range.replay_blocked);
}

#[test]
fn context_target_uses_upstream_when_head_does_not_contain_branch() {
    let fixture = BareRemoteFixture::new("context-target-upstream-merged");
    let tip = remote_topic(&fixture);
    assert_ne!(fixture.local.head().unwrap().target(), Some(tip));
    fixture
        .local
        .find_branch(TOPIC, BranchType::Local)
        .unwrap()
        .set_upstream(Some("origin/main"))
        .unwrap();
    let state = inspect_context_target(repo_path(&fixture), &tip.to_string(), Some(TOPIC)).unwrap();
    assert_eq!(state.branch_merged, Some(true));
    assert_eq!(state.branch_merge_target.as_deref(), Some(TRACKING_REF));
    assert!(!state.rewrite_reachable);
}

#[test]
fn context_target_falls_back_to_head_when_configured_upstream_is_missing() {
    let fixture = BareRemoteFixture::new("context-target-missing-upstream");
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    let mut branch = fixture.local.find_branch(TOPIC, BranchType::Local).unwrap();
    branch.set_upstream(Some("origin/main")).unwrap();
    fixture.local.config().unwrap().set_str("branch.topic.merge", "refs/heads/missing").unwrap();
    let tip = branch.get().target().unwrap();

    let state = inspect_context_target(repo_path(&fixture), &tip.to_string(), Some(TOPIC)).unwrap();

    assert_eq!(state.branch_merged, Some(true));
    assert_eq!(state.branch_merge_target.as_deref(), Some("HEAD"));
    assert_eq!(state.branch_checked_out, Some(false));
}

#[test]
fn context_target_reports_merge_commits_in_the_interactive_replay_range() {
    let fixture = BareRemoteFixture::new("context-target-merge-range");
    let initial = fixture.local.head().unwrap().peel_to_commit().unwrap();
    let topic_oid = remote_topic(&fixture);
    let topic = fixture.local.find_commit(topic_oid).unwrap();
    let signature = git2::Signature::now("GitVane", "gitvane@example.com").unwrap();
    let tree = topic.tree().unwrap();
    fixture
        .local
        .commit(
            Some(&format!("refs/heads/{MAIN_BRANCH}")),
            &signature,
            &signature,
            "merge topic",
            &tree,
            &[&initial, &topic],
        )
        .unwrap();
    let state =
        inspect_context_target(repo_path(&fixture), &initial.id().to_string(), None).unwrap();
    assert!(state.interactive_rebase_range);
    assert!(state.replay_blocked);
    let side = fixture
        .local
        .commit(None, &signature, &signature, "side", &initial.tree().unwrap(), &[&initial])
        .unwrap();
    let outside = inspect_context_target(repo_path(&fixture), &side.to_string(), None).unwrap();
    assert!(!outside.rewrite_reachable);
    assert!(!outside.interactive_rebase_range);
    assert!(outside.replay_blocked);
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
    assert_eq!(fixture.local.head().unwrap().name().unwrap(), TOPIC_REF);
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
    assert_eq!(branch.upstream().unwrap().get().name().unwrap(), TOPIC_TRACKING);
    assert!(branch.is_head());
}

#[test]
fn refused_remote_checkout_leaves_no_local_branch_and_preserves_index() {
    let fixture = BareRemoteFixture::new("checkout-remote-refused");
    let oid = remote_topic(&fixture);
    delete(&fixture, TOPIC, true).unwrap();
    fixture.local.reference(TOPIC_TRACKING, oid, false, "test remote branch").unwrap();
    fixture.dirty_worktree();
    let head = fixture.local.head().unwrap().target();
    let index = std::fs::read(fixture.local.path().join("index")).unwrap();
    assert_refused(checkout(&fixture, TOPIC_TRACKING).unwrap_err());
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).err().unwrap().code(),
        git2::ErrorCode::NotFound
    );
    assert_eq!(fixture.local.head().unwrap().target(), head);
    assert_eq!(std::fs::read(fixture.local.path().join("index")).unwrap(), index);
    assert_eq!(
        std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        DIRTY_CONTENT.as_bytes()
    );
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
    assert_eq!(fixture.local.head().unwrap().shorthand().unwrap(), MAIN_BRANCH);
}

#[test]
fn delete_refuses_current_head_even_with_opt_in() {
    let fixture = BareRemoteFixture::new("branch-delete-head");
    assert!(delete(&fixture, MAIN_BRANCH, true).is_err());
    assert_eq!(fixture.local.head().unwrap().shorthand().unwrap(), MAIN_BRANCH);
}

#[test]
fn delete_missing_branch_reports_not_found() {
    let fixture = BareRemoteFixture::new("branch-delete-missing");
    let error = delete(&fixture, TOPIC, false).unwrap_err();
    assert!(matches!(
        error,
        Error::GitRefNotFound { operation: "delete_branch", git_ref } if git_ref == TOPIC_REF
    ));
}

#[test]
fn checkout_missing_explicit_local_branch_reports_not_found() {
    let fixture = BareRemoteFixture::new("checkout-missing-local-branch");
    let error = checkout(&fixture, TOPIC_REF).unwrap_err();
    assert!(matches!(
        error,
        Error::GitRefNotFound { operation: "checkout", git_ref } if git_ref == TOPIC_REF
    ));
}

#[test]
fn delete_unmerged_branch_requires_explicit_opt_in() {
    let fixture = BareRemoteFixture::new("branch-delete-unmerged");
    let initial = fixture.local.head().unwrap().target().unwrap();
    let oid = remote_topic(&fixture);
    fixture
        .local
        .find_reference(TRACKING_REF)
        .unwrap()
        .set_target(initial, "fixture remote behind topic")
        .unwrap();
    let error = delete(&fixture, TOPIC, false).unwrap_err();
    assert_eq!(error.class(), ErrorClass::Refused);
    assert!(matches!(
        error,
        Error::BranchMutationRefused { branch_name, detail }
            if branch_name == TOPIC && detail.contains("not merged into HEAD")
    ));
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).unwrap().get().target(),
        Some(oid)
    );
    delete_at_tip(&fixture, TOPIC, true, &oid).unwrap();
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).err().unwrap().code(),
        git2::ErrorCode::NotFound
    );
}

#[test]
fn delete_uses_upstream_when_head_does_not_contain_branch() {
    let fixture = BareRemoteFixture::new("branch-delete-upstream-merged");
    let tip = remote_topic(&fixture);
    assert_ne!(fixture.local.head().unwrap().target(), Some(tip));
    fixture
        .local
        .find_branch(TOPIC, BranchType::Local)
        .unwrap()
        .set_upstream(Some("origin/main"))
        .unwrap();
    delete(&fixture, TOPIC, false).unwrap();
    assert!(fixture.local.find_branch(TOPIC, BranchType::Local).is_err());
}

#[test]
fn delete_refusal_says_unmerged_when_no_target_contains_branch() {
    let fixture = BareRemoteFixture::new("branch-delete-upstream-unmerged");
    let initial = fixture.local.head().unwrap().target().unwrap();
    remote_topic(&fixture);
    fixture
        .local
        .find_reference(TRACKING_REF)
        .unwrap()
        .set_target(initial, "fixture upstream behind topic")
        .unwrap();
    fixture
        .local
        .find_branch(TOPIC, BranchType::Local)
        .unwrap()
        .set_upstream(Some("origin/main"))
        .unwrap();
    let error = delete(&fixture, TOPIC, false).unwrap_err();
    assert!(matches!(error, Error::BranchMutationRefused { detail, .. }
        if detail.contains(UNMERGED_DETAIL)));
    assert!(fixture.local.find_branch(TOPIC, BranchType::Local).is_ok());
}

#[test]
fn delete_falls_back_to_head_for_missing_configured_upstream() {
    let fixture = BareRemoteFixture::new("branch-delete-missing-upstream");
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    let mut branch = fixture.local.find_branch(TOPIC, BranchType::Local).unwrap();
    branch.set_upstream(Some("origin/main")).unwrap();
    fixture.local.config().unwrap().set_str("branch.topic.merge", "refs/heads/missing").unwrap();
    delete(&fixture, TOPIC, false).unwrap();
    assert!(fixture.local.find_branch(TOPIC, BranchType::Local).is_err());
}

#[test]
fn delete_refuses_a_branch_that_advanced_after_confirmation() {
    let fixture = BareRemoteFixture::new("branch-delete-stale-tip");
    let observed_tip = remote_topic(&fixture);
    let moved_tip = fixture.local.head().unwrap().target().unwrap();
    fixture
        .local
        .find_reference(TOPIC_REF)
        .unwrap()
        .set_target(moved_tip, "branch advanced")
        .unwrap();
    let error = delete_at_tip(&fixture, TOPIC, true, &observed_tip).unwrap_err();
    assert!(matches!(error, Error::BranchMutationRefused { branch_name, detail }
        if branch_name == TOPIC && detail.contains("tip changed")));
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).unwrap().get().target(),
        Some(moved_tip)
    );
}

#[test]
fn delete_at_tip_skips_unrelated_unavailable_worktree_and_preserves_claimed_branch() {
    let fixture = BareRemoteFixture::new("branch-delete-unavailable-worktree");
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    create(&fixture, RESERVED_BRANCH, MAIN_BRANCH).unwrap();
    let tip = fixture.local.find_branch(TOPIC, BranchType::Local).unwrap().get().target().unwrap();
    let linked = git_engine::add_worktree(
        repo_path(&fixture),
        RESERVED_BRANCH,
        RESERVED_BRANCH,
        RESERVED_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::remove_dir_all(&linked.worktree.path).unwrap();

    delete_at_tip(&fixture, TOPIC, true, &tip).unwrap();
    assert!(fixture.local.find_branch(TOPIC, BranchType::Local).is_err());
    let error = delete(&fixture, RESERVED_BRANCH, true).unwrap_err();
    assert!(matches!(error, Error::Git { operation: "delete_branch", detail }
        if detail.contains(MISSING_WORKTREE_DETAIL)));
    assert_eq!(
        fixture.local.find_branch(RESERVED_BRANCH, BranchType::Local).unwrap().get().target(),
        Some(tip)
    );
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    delete(&fixture, TOPIC, true).unwrap();
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    std::fs::remove_file(fixture.local.commondir().join("worktrees/reserved/HEAD")).unwrap();
    assert!(delete(&fixture, TOPIC, true).is_err());
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).unwrap().get().target(),
        Some(tip)
    );
    std::fs::write(fixture.local.commondir().join("worktrees/reserved/HEAD"), format!("{tip}\n"))
        .unwrap();
    delete(&fixture, TOPIC, true).unwrap();
    assert!(fixture.local.find_branch(TOPIC, BranchType::Local).is_err());
}

#[test]
fn delete_at_tip_removes_branch_configuration() {
    let fixture = BareRemoteFixture::new("branch-delete-config-cleanup");
    let oid = remote_topic(&fixture);
    fixture.local.reference(TOPIC_TRACKING, oid, false, "test remote branch").unwrap();
    let mut branch = fixture.local.find_branch(TOPIC, BranchType::Local).unwrap();
    branch.set_upstream(Some(TOPIC_UPSTREAM)).unwrap();
    assert_eq!(branch.upstream().unwrap().get().name().unwrap(), TOPIC_TRACKING);

    delete_at_tip(&fixture, TOPIC, true, &oid).unwrap();

    let config = fixture.local.config().unwrap();
    assert!(config.get_entry("branch.topic.remote").is_err());
    assert!(config.get_entry("branch.topic.merge").is_err());
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    let recreated = fixture.local.find_branch(TOPIC, BranchType::Local).unwrap();
    assert!(recreated.upstream().is_err());
}

#[cfg(unix)]
#[test]
fn delete_at_tip_waits_for_checkout_reservation_and_rechecks_head() {
    use rustix::fs::{FlockOperation, flock};
    use std::sync::mpsc;

    let fixture = BareRemoteFixture::new("branch-delete-concurrent-checkout");
    let oid = remote_topic(&fixture);
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(fixture.local.path().join(RESERVATION_LOCK_FILE))
        .unwrap();
    flock(&lock, FlockOperation::LockExclusive).unwrap();

    let path = repo_path(&fixture).to_owned();
    let (sender, receiver) = mpsc::channel();
    let deletion = std::thread::spawn(move || {
        sender
            .send(git_engine::delete_branch(
                &path,
                &BranchDeleteRequest {
                    branch_name: TOPIC.into(),
                    force: true,
                    expected_tip_oid: Some(oid.to_string()),
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            ))
            .unwrap();
    });

    let blocked = matches!(receiver.recv_timeout(LOCK_WAIT), Err(mpsc::RecvTimeoutError::Timeout));
    fixture.local.set_head(TOPIC_REF).unwrap();
    drop(lock);

    let result = receiver.recv_timeout(CHECKOUT_WAIT).unwrap();
    deletion.join().unwrap();
    assert!(blocked);
    assert!(
        matches!(result, Err(Error::BranchMutationRefused { branch_name, .. }) if branch_name == TOPIC)
    );
    assert_eq!(fixture.local.head().unwrap().name().unwrap(), TOPIC_REF);
    assert!(fixture.local.find_branch(TOPIC, BranchType::Local).is_ok());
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
fn delete_config_lock_failure_is_a_git_error() {
    let fixture = BareRemoteFixture::new("branch-delete-config-lock");
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    fixture.local.config().unwrap().set_str("branch.topic.remote", ORIGIN).unwrap();
    let lock = fixture.local.path().join("config.lock");
    std::fs::write(&lock, b"locked").unwrap();

    let error = delete(&fixture, TOPIC, true).unwrap_err();
    assert_eq!(error.class(), ErrorClass::Internal);
    assert!(matches!(error, Error::Git { operation: "delete_branch", .. }));
    assert!(fixture.local.find_branch(TOPIC, BranchType::Local).is_ok());
}

#[test]
fn delete_ref_lock_failure_is_git_contention() {
    let fixture = BareRemoteFixture::new("branch-delete-ref-lock");
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    let lock = fixture.local.path().join("refs/heads/topic.lock");
    std::fs::write(&lock, b"locked").unwrap();

    let error = delete(&fixture, TOPIC, true).unwrap_err();
    assert_eq!(error.class(), ErrorClass::Busy);
    assert!(matches!(error, Error::GitContention { operation: "delete_branch", .. }));
    assert!(fixture.local.find_branch(TOPIC, BranchType::Local).is_ok());
}

#[test]
fn delete_branch_in_linked_worktree_is_refused() {
    let fixture = BareRemoteFixture::new("branch-delete-linked-worktree");
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    let linked = git_engine::add_worktree(
        repo_path(&fixture),
        "occupied",
        "occupied",
        TOPIC,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let error = delete(&fixture, TOPIC, true).unwrap_err();
    assert_eq!(error.class(), ErrorClass::Refused);
    assert!(matches!(
        error,
        Error::BranchMutationRefused { branch_name, .. } if branch_name == TOPIC
    ));
    assert!(Path::new(&linked.worktree.path).is_dir());
    assert!(fixture.local.find_branch(TOPIC, BranchType::Local).is_ok());
}

#[test]
fn checkout_preserves_unrelated_untracked_file() {
    let fixture = BareRemoteFixture::new("checkout-untracked");
    remote_topic(&fixture);
    let path = fixture.local.workdir().unwrap().join(OTHER_FILE);
    std::fs::write(&path, INITIAL_CONTENT).unwrap();
    checkout(&fixture, TOPIC).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), INITIAL_CONTENT.as_bytes());
    #[cfg(unix)]
    {
        checkout(&fixture, MAIN_BRANCH).unwrap();
        delete(&fixture, TOPIC, true).unwrap();
        let hook = fixture.local.path().join("hooks/reference-transaction");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        crate::common::script_fixture::write_executable(
            &hook,
            "#!/bin/sh\ncat > /dev/null\nexit 1\n",
        );
        assert!(matches!(
            checkout(&fixture, TOPIC_UPSTREAM),
            Err(Error::ReferenceTransactionHookRejected { .. })
        ));
        assert!(fixture.local.find_branch(TOPIC, BranchType::Local).is_err());
        crate::common::script_fixture::write_executable(
            &hook,
            "#!/bin/sh\n[ \"$1\" = prepared ] || exit 0\nwhile read old new name; do\n[ \"$new\" != 0000000000000000000000000000000000000000 ] || exit 1\ndone\n",
        );
        std::fs::write(fixture.local.workdir().unwrap().join(TRACKED_FILE), DIRTY_CONTENT).unwrap();
        let error = checkout(&fixture, TOPIC_UPSTREAM).unwrap_err();
        let Error::WorktreeRollbackFailed { original, rollback_detail } = error else {
            panic!("expected combined checkout and rollback failures")
        };
        assert!(matches!(*original, Error::Git { operation: "checkout_refused", .. }));
        assert!(rollback_detail.contains("reference-transaction"));
        assert!(fixture.local.find_branch(TOPIC, BranchType::Local).is_ok());
        assert!(!fixture.local.path().join("refs/heads/topic.lock").exists());
        std::fs::remove_file(hook).unwrap();
        delete(&fixture, TOPIC, true).unwrap();
    }
}

#[test]
fn checkout_refuses_a_branch_occupied_by_a_linked_worktree_before_modifying_files() {
    let fixture = BareRemoteFixture::new("checkout-occupied-linked");
    remote_topic(&fixture);
    let linked = git_engine::add_worktree(
        repo_path(&fixture),
        "occupied",
        "occupied",
        TOPIC,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create occupied linked worktree");
    let records = git_engine::list_worktrees(repo_path(&fixture)).unwrap();
    assert!(records.len() > 1);
    let previous_head = fixture.local.head().unwrap().target();
    let previous_index = std::fs::read(fixture.local.path().join("index")).unwrap();
    let previous_file = std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap();
    let error = checkout(&fixture, TOPIC_REF).expect_err("occupied branch is refused");
    match error {
        Error::Git { operation, detail } => {
            assert_eq!(operation, "checkout_refused");
            assert!(detail.contains(TOPIC));
            assert!(detail.contains(&linked.worktree.path));
        }
        other => panic!("unexpected checkout refusal: {other:?}"),
    }
    assert_eq!(fixture.local.head().unwrap().target(), previous_head);
    assert_eq!(std::fs::read(fixture.local.path().join("index")).unwrap(), previous_index);
    assert_eq!(
        std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        previous_file
    );
    assert_eq!(
        std::fs::read(Path::new(&linked.worktree.path).join(TRACKED_FILE)).unwrap(),
        REMOTE_CONTENT.as_bytes()
    );
}

#[test]
fn linked_checkout_refuses_the_main_worktrees_branch_but_allows_its_own_branch() {
    let fixture = BareRemoteFixture::new("checkout-occupied-main");
    remote_topic(&fixture);
    let linked = git_engine::add_worktree(
        repo_path(&fixture),
        "occupied",
        "occupied",
        TOPIC,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create occupied linked worktree");
    let records = git_engine::list_worktrees(&linked.worktree.path).unwrap();
    assert!(records.len() > 1);
    let linked_repo = git2::Repository::open(&linked.worktree.path).unwrap();
    let previous_head = linked_repo.head().unwrap().target();
    let previous_index = std::fs::read(linked_repo.path().join("index")).unwrap();
    let error = checkout_branch(
        &linked.worktree.path,
        &CheckoutRequest { target: MAIN_BRANCH.into() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("main worktree owns the requested branch");
    match error {
        Error::Git { operation, detail } => {
            assert_eq!(operation, "checkout_refused");
            assert!(detail.contains(MAIN_BRANCH));
        }
        other => panic!("unexpected checkout refusal: {other:?}"),
    }
    assert_eq!(linked_repo.head().unwrap().target(), previous_head);
    assert_eq!(std::fs::read(linked_repo.path().join("index")).unwrap(), previous_index);
    assert_eq!(
        std::fs::read(Path::new(&linked.worktree.path).join(TRACKED_FILE)).unwrap(),
        REMOTE_CONTENT.as_bytes()
    );
    let same = checkout_branch(
        &linked.worktree.path,
        &CheckoutRequest { target: TOPIC.into() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("a worktree may retain its own branch");
    assert_eq!(same.branch_name.as_deref(), Some(TOPIC));
    assert_eq!(fixture.local.head().unwrap().shorthand().unwrap(), MAIN_BRANCH);
}

#[cfg(unix)]
#[test]
fn concurrent_worktree_checkouts_cannot_reserve_the_same_branch() {
    use rustix::fs::{FlockOperation, flock};
    use std::sync::{Arc, Barrier, mpsc};

    let fixture = BareRemoteFixture::new("checkout-concurrent-reservation");
    remote_topic(&fixture);
    create(&fixture, SECONDARY_BRANCH, MAIN_BRANCH).unwrap();
    let linked = git_engine::add_worktree(
        repo_path(&fixture),
        SECONDARY_BRANCH,
        SECONDARY_BRANCH,
        SECONDARY_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(fixture.local.path().join(RESERVATION_LOCK_FILE))
        .unwrap();
    flock(&lock, FlockOperation::LockExclusive).unwrap();

    let start = Arc::new(Barrier::new(CHECKOUT_PARTICIPANTS));
    let (sender, receiver) = mpsc::channel::<Result<shared_types::CheckoutOutcome, Error>>();
    let first_path = repo_path(&fixture).to_owned();
    let second_path = linked.worktree.path.clone();
    let first_start = Arc::clone(&start);
    let second_start = Arc::clone(&start);
    let first_sender = sender.clone();
    let first = std::thread::spawn(move || {
        first_start.wait();
        let result = checkout_branch(
            &first_path,
            &CheckoutRequest { target: TOPIC.into() },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        );
        first_sender.send(result).unwrap();
    });
    let second = std::thread::spawn(move || {
        second_start.wait();
        let result = checkout_branch(
            &second_path,
            &CheckoutRequest { target: TOPIC.into() },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        );
        sender.send(result).unwrap();
    });
    start.wait();
    let blocked = matches!(receiver.recv_timeout(LOCK_WAIT), Err(mpsc::RecvTimeoutError::Timeout));
    drop(lock);

    let first_result = receiver.recv_timeout(CHECKOUT_WAIT).unwrap();
    let second_result = receiver.recv_timeout(CHECKOUT_WAIT).unwrap();
    first.join().unwrap();
    second.join().unwrap();
    assert!(blocked);
    assert_ne!(first_result.is_ok(), second_result.is_ok());
    let refused = first_result.err().or(second_result.err()).unwrap();
    assert!(matches!(refused, Error::Git { operation: "checkout_refused", .. }));
    let linked_repo = git2::Repository::open(&linked.worktree.path).unwrap();
    assert_ne!(
        fixture.local.head().unwrap().name().unwrap() == TOPIC_REF,
        linked_repo.head().unwrap().name().unwrap() == TOPIC_REF,
    );
}

#[test]
fn offline_or_missing_worktree_retains_its_administrative_branch_reservation() {
    for offline in [false, true] {
        let fixture =
            BareRemoteFixture::new(if offline { "checkout-offline" } else { "checkout-missing" });
        remote_topic(&fixture);
        let linked = git_engine::add_worktree(
            repo_path(&fixture),
            "reserved",
            "reserved",
            TOPIC,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
        let admin = fixture.local.path().join("worktrees/reserved");
        let head_before = std::fs::read(admin.join("HEAD")).unwrap();
        let index_before = std::fs::read(fixture.local.path().join("index")).unwrap();
        let file_before =
            std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap();
        let head_oid = fixture.local.head().unwrap().target();
        let topic_oid = fixture.local.refname_to_id(TOPIC_REF).unwrap();
        if offline {
            std::fs::rename(
                &linked.worktree.path,
                fixture.local.workdir().unwrap().join("offline-storage"),
            )
            .unwrap();
        } else {
            std::fs::remove_dir_all(&linked.worktree.path).unwrap();
        }
        let records = git_engine::list_worktrees(repo_path(&fixture)).unwrap();
        assert!(records.len() > 1);
        assert!(records.iter().any(|record| record.path == linked.worktree.path
            && record.prunable
            && record.branch_name.as_deref() == Some(TOPIC)
            && record.head_oid == Some(topic_oid.to_string())));
        assert!(
            matches!(checkout(&fixture, TOPIC_REF), Err(Error::Git { operation: "checkout_refused", detail }) if detail.contains(TOPIC) && detail.contains("reserved"))
        );
        assert_eq!(std::fs::read(admin.join("HEAD")).unwrap(), head_before);
        assert_eq!(std::fs::read(fixture.local.path().join("index")).unwrap(), index_before);
        assert_eq!(
            std::fs::read(fixture.local.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
            file_before
        );
        assert_eq!(fixture.local.head().unwrap().target(), head_oid);
    }
}

#[test]
fn checkout_observes_an_external_process_reservation_before_effects() {
    let fixture = BareRemoteFixture::new("checkout-external-reservation");
    remote_topic(&fixture);
    let target = fixture.local.workdir().unwrap().join("external");
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo_path(&fixture))
        .args(["worktree", "add"])
        .arg(&target)
        .arg(TOPIC)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    std::fs::remove_dir_all(&target).unwrap();
    let head_before = fixture.local.head().unwrap().target();
    let index_before = std::fs::read(fixture.local.path().join("index")).unwrap();
    let result = checkout(&fixture, TOPIC_REF);
    assert!(
        matches!(result, Err(Error::Git { operation: "checkout_refused", detail }) if detail.contains(TOPIC))
    );
    assert_eq!(fixture.local.head().unwrap().target(), head_before);
    assert_eq!(std::fs::read(fixture.local.path().join("index")).unwrap(), index_before);
}

#[cfg(unix)]
#[test]
fn offline_reservation_never_follows_a_symlinked_head_or_accepts_malformed_metadata() {
    for symlink in [false, true] {
        let fixture = BareRemoteFixture::new(if symlink {
            "checkout-head-symlink"
        } else {
            "checkout-head-invalid"
        });
        remote_topic(&fixture);
        let linked = git_engine::add_worktree(
            repo_path(&fixture),
            "reserved",
            "reserved",
            TOPIC,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap();
        std::fs::remove_dir_all(&linked.worktree.path).unwrap();
        let head = fixture.local.path().join("worktrees/reserved/HEAD");
        if symlink {
            std::fs::remove_file(&head).unwrap();
            std::os::unix::fs::symlink(fixture.local.path().join("HEAD"), &head).unwrap();
        } else {
            std::fs::write(&head, "invalid HEAD\n").unwrap();
        }
        let index_before = std::fs::read(fixture.local.path().join("index")).unwrap();
        assert!(matches!(
            checkout(&fixture, TOPIC_REF),
            Err(Error::Git { operation: "checkout_refused", .. })
        ));
        assert_eq!(std::fs::read(fixture.local.path().join("index")).unwrap(), index_before);
    }
}

#[cfg(unix)]
#[test]
fn incomplete_administrative_record_is_not_silently_skipped() {
    let fixture = BareRemoteFixture::new("checkout-head-missing");
    remote_topic(&fixture);
    let linked = git_engine::add_worktree(
        repo_path(&fixture),
        "reserved",
        "reserved",
        TOPIC,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::remove_dir_all(&linked.worktree.path).unwrap();
    std::fs::remove_file(fixture.local.path().join("worktrees/reserved/HEAD")).unwrap();
    let before = std::fs::read(fixture.local.path().join("index")).unwrap();
    assert!(matches!(
        checkout(&fixture, TOPIC_REF),
        Err(Error::Git { operation: "checkout_refused", .. })
    ));
    assert_eq!(std::fs::read(fixture.local.path().join("index")).unwrap(), before);
}

#[test]
fn branch_delete_preserves_branch_rebasing_in_missing_detached_worktree() {
    let fixture = BareRemoteFixture::new("branch-delete-missing-rebase");
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    let tip = fixture.local.refname_to_id(&format!("refs/heads/{TOPIC}")).unwrap();
    let linked = git_engine::add_worktree(
        repo_path(&fixture),
        RESERVED_BRANCH,
        TOPIC,
        TOPIC,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let isolated = git2::Repository::open(&linked.worktree.path).unwrap();
    isolated.set_head_detached(tip).unwrap();
    let rebase = isolated.path().join("rebase-merge");
    std::fs::create_dir(&rebase).unwrap();
    std::fs::write(rebase.join("head-name"), format!("refs/heads/{TOPIC}\n")).unwrap();
    std::fs::remove_dir_all(&linked.worktree.path).unwrap();
    assert!(delete(&fixture, TOPIC, true).is_err());
    assert_eq!(fixture.local.refname_to_id(&format!("refs/heads/{TOPIC}")).unwrap(), tip);
}

#[cfg(target_os = "linux")]
#[test]
fn branch_delete_does_not_read_malformed_cleanup_records_for_available_worktrees() {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let fixture = BareRemoteFixture::new("branch-delete-available-malformed-cleanup");
    create(&fixture, TOPIC, MAIN_BRANCH).unwrap();
    let record = fixture.local.path().join("gitvane-merge-cleanup-intent-malformed.json");
    std::fs::write(&record, b"{").unwrap();
    let worktrees = git_engine::list_worktrees(repo_path(&fixture)).unwrap();
    assert_eq!(worktrees.len(), 1);
    assert!(worktrees.iter().all(|worktree| worktree.unavailable_reason.is_none()));
    let descriptor = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    assert!(descriptor >= 0, "{}", std::io::Error::last_os_error());
    let mut notifications = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(descriptor) });
    let name = std::ffi::CString::new(record.as_os_str().as_bytes()).unwrap();
    assert!(
        unsafe { libc::inotify_add_watch(notifications.as_raw_fd(), name.as_ptr(), libc::IN_OPEN) }
            >= 0
    );

    delete(&fixture, TOPIC, true).unwrap();

    let mut events = [0_u8; 1024];
    let error = std::io::Read::read(&mut notifications, &mut events)
        .expect_err("ordinary branch deletion must not open the malformed cleanup record");
    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(std::fs::read(&record).unwrap(), b"{");
    assert_eq!(
        fixture.local.find_branch(TOPIC, BranchType::Local).err().unwrap().code(),
        git2::ErrorCode::NotFound
    );
}
