use crate::common;

use std::path::Path;

use common::bare_remote::{
    BareRemoteFixture, DIRTY_CONTENT, FETCH_REFSPEC, INITIAL_CONTENT, LOCAL_CONTENT, LOCAL_MESSAGE,
    MAIN_BRANCH, ORIGIN, REMOTE_CONTENT, TRACKED_FILE, TRACKING_REF,
};
use git_engine::{
    checkout_branch, create_branch, delete_branch, inspect_context_target, unmerged_branches,
};
use git2::{BranchType, Oid};
use shared_errors::{Error, ErrorClass};
use shared_types::{BranchCreateRequest, BranchDeleteRequest, CheckoutRequest};

const TOPIC: &str = "topic";
const TOPIC_REF: &str = "refs/heads/topic";
const TOPIC_TRACKING: &str = "refs/remotes/origin/topic";
const TOPIC_UPSTREAM: &str = "origin/topic";
const RESERVED_BRANCH: &str = "reserved";
const LEFTOVER_SNAPSHOT: &str = "gitvane-merge-cleanup-Ab12Cd/admin";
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
    let names = [TOPIC.to_owned(), "merged".to_owned()];
    assert_eq!(unmerged_branches(repo_path(&fixture), &names, &|| Ok(())).unwrap(), [TOPIC]);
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
fn a_merge_beyond_the_walk_bound_is_not_known_and_is_not_called_merged() {
    let fixture = BareRemoteFixture::new("merge-walk-bound");
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let commit_on_head = || {
        let parent = fixture.local.head().unwrap().peel_to_commit().unwrap();
        let tree = parent.tree().unwrap();
        fixture
            .local
            .commit(Some("HEAD"), &signature, &signature, TOPIC, &tree, &[&parent])
            .unwrap()
    };
    let old = commit_on_head();
    create(&fixture, TOPIC, &old.to_string()).unwrap();
    for _ in 0..=git_engine::BRANCH_HYGIENE_MAX_WALK_COMMITS {
        commit_on_head();
    }
    let state = inspect_context_target(repo_path(&fixture), &old.to_string(), Some(TOPIC)).unwrap();
    assert_eq!(state.branch_merged, None);
    let names = [TOPIC.to_owned()];
    assert_eq!(unmerged_branches(repo_path(&fixture), &names, &|| Ok(())).unwrap(), [TOPIC]);
    assert!(matches!(delete(&fixture, TOPIC, false), Err(Error::BranchMutationRefused { .. })));
}

#[test]
fn context_target_reports_whether_a_commit_reached_a_remote() {
    let fixture = BareRemoteFixture::new("context-target-remote");
    let initial = fixture.local.head().unwrap().target().unwrap();
    let pushed =
        inspect_context_target(repo_path(&fixture), &initial.to_string(), Some(MAIN_BRANCH))
            .unwrap();
    assert_eq!(pushed.on_remote, Some(true));

    let workdir = fixture.local.workdir().unwrap().to_path_buf();
    common::write_file(&workdir, TRACKED_FILE, LOCAL_CONTENT);
    test_support::stage(&fixture.local, TRACKED_FILE);
    let first_local = common::commit_all(&fixture.local, LOCAL_MESSAGE, Some(initial));
    common::write_file(&workdir, OTHER_FILE, LOCAL_CONTENT);
    test_support::stage(&fixture.local, OTHER_FILE);
    let second_local = common::commit_all(&fixture.local, LOCAL_MESSAGE, Some(first_local));

    let unpushed =
        inspect_context_target(repo_path(&fixture), &second_local.to_string(), Some(MAIN_BRANCH))
            .unwrap();
    assert_eq!(unpushed.on_remote, Some(false));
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
fn delete_refuses_current_head_even_with_opt_in() {
    let fixture = BareRemoteFixture::new("branch-delete-head");
    assert!(delete(&fixture, MAIN_BRANCH, true).is_err());
    assert_eq!(fixture.local.head().unwrap().shorthand().unwrap(), MAIN_BRANCH);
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
    let topic = remote_topic(&fixture);
    fixture.remote.reference(TOPIC_REF, topic, false, "remote topic").unwrap();
    fixture
        .local
        .find_remote(ORIGIN)
        .unwrap()
        .fetch(&[format!("+{TOPIC_REF}:{TOPIC_TRACKING}")], None, None)
        .unwrap();
    let path = fixture.local.workdir().unwrap().join(OTHER_FILE);
    std::fs::write(&path, INITIAL_CONTENT).unwrap();
    checkout(&fixture, TOPIC).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), INITIAL_CONTENT.as_bytes());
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
        let error = checkout(&fixture, TOPIC_UPSTREAM).unwrap_err();
        assert!(matches!(error, Error::ReferenceTransactionHookRejected { .. }), "{error:?}");
        assert_eq!(fixture.local.head().unwrap().shorthand().unwrap(), MAIN_BRANCH);
        assert_eq!(std::fs::read(&path).unwrap(), INITIAL_CONTENT.as_bytes());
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

    std::fs::remove_dir_all(&rebase).unwrap();
    std::fs::create_dir_all(fixture.local.path().join(LEFTOVER_SNAPSHOT)).unwrap();
    delete(&fixture, TOPIC, true).unwrap();
}

fn squash_topic_into_head(fixture: &BareRemoteFixture) -> Oid {
    let repo = &fixture.local;
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let base = repo.head().unwrap().peel_to_commit().unwrap();
    let mut builder = repo.treebuilder(Some(&base.tree().unwrap())).unwrap();
    builder.insert(OTHER_FILE, repo.blob(b"topic\n").unwrap(), 0o100644).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let topic = repo
        .commit(Some(TOPIC_REF), &signature, &signature, "topic work", &tree, &[&base])
        .unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "topic work (#7)", &tree, &[&base]).unwrap();
    topic
}

#[test]
fn a_squash_merged_branch_counts_as_merged_and_can_be_deleted() {
    let fixture = BareRemoteFixture::new("squash-landed");
    squash_topic_into_head(&fixture);
    let names = [TOPIC.to_owned()];
    assert!(unmerged_branches(repo_path(&fixture), &names, &|| Ok(())).unwrap().is_empty());
    delete(&fixture, TOPIC, false).unwrap();
}

#[test]
fn a_commit_after_the_squash_keeps_the_branch() {
    let fixture = BareRemoteFixture::new("squash-then-more");
    let squashed = squash_topic_into_head(&fixture);
    let repo = &fixture.local;
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let parent = repo.find_commit(squashed).unwrap();
    let mut builder = repo.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    builder.insert("only-here.txt", repo.blob(b"more\n").unwrap(), 0o100644).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    repo.commit(Some(TOPIC_REF), &signature, &signature, "more", &tree, &[&parent]).unwrap();
    let names = [TOPIC.to_owned()];
    assert_eq!(unmerged_branches(repo_path(&fixture), &names, &|| Ok(())).unwrap(), [TOPIC]);
    assert!(matches!(delete(&fixture, TOPIC, false), Err(Error::BranchMutationRefused { .. })));
}
