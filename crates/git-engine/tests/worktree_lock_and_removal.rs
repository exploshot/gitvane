use test_support::ScratchRepo as Fixture;
use test_support::commit_child_tree;

use std::{
    path::{Path, PathBuf},
    process,
};

use git2::{BranchType, Repository, RepositoryState, WorktreeLockStatus};
use shared_errors::{Error, NestedReason};
use shared_types::{
    CheckoutRequest, ConsequenceBlocker, DestructiveOperation, WorktreeLockRequest,
    WorktreeRemoveWithBranchRequest,
};
use test_support::test_signature;

const FEATURE_BRANCH: &str = "feature";
const UPSTREAM_BRANCH: &str = "integrated";
const REMOTE_BRANCH_REF: &str = "refs/remotes/origin/integration";
const RELEASE_TAG: &str = "v1.0.0-beta.1";
const HEAD_CHECKED_REF: &str = "HEAD";
const LAGGING_BRANCH: &str = "lagging";
const LAGGING_WORKTREE_NAME: &str = "lagging-worktree";
const LAGGING_WORKTREE_PATH: &str = "lagging-worktree";
const FEATURE_WORKTREE_NAME: &str = "feature-worktree";
const FEATURE_WORKTREE_PATH: &str = "feature-worktree";
const DIRTY_FILE: &str = "dirty.txt";
const README_FILE: &str = "README.md";
const AHEAD_FILE: &str = "ahead.txt";
const MAIN_AHEAD_FILE: &str = "main-ahead.txt";
const DIVERGE_BRANCH: &str = "diverge";
const DIVERGE_FILE: &str = "diverge.txt";
const LOCK_REASON: &str = "held while the review sandbox is running";
const EXPECTED_PRIMARY_WORKTREE_COUNT: usize = 1;
const EXPECTED_WORKTREE_COUNT_AFTER_ADD: usize = 2;
const EXPECTED_BLOCKER_COUNT: usize = 1;
const EXPECTED_DELETED_REF_COUNT: usize = 1;
const EXPECTED_REMOVED_WORKTREE_COUNT: usize = 1;
const MINIMUM_POPULATION: usize = 1;
const LOCKED_MISSING_WORKTREE_COUNT: usize = 1;

struct ScratchDirectory {
    path: PathBuf,
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn scratch_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-git-engine-test-worktree-lock-{name}-{}", process::id()));
    path
}

fn build_fixture(name: &str) -> Fixture {
    let path = scratch_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");
    test_support::commit_path(&repo, README_FILE, "fixture\n", "initial commit", &test_signature());

    let path = path.canonicalize().expect("fixture path must be canonicalizable");
    Fixture { path, repo }
}

fn build_scratch_directory(name: &str) -> ScratchDirectory {
    let path = scratch_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("outside directory must be creatable");
    let path = path.canonicalize().expect("outside directory must be canonicalizable");
    ScratchDirectory { path }
}

fn repo_path(fixture: &Fixture) -> &str {
    fixture.path.to_str().expect("scratch path must be valid UTF-8")
}

fn path_string(path: &Path) -> String {
    path.to_str().expect("path must be valid UTF-8").to_string()
}

fn add_feature_worktree(fixture: &Fixture) -> String {
    let state = git_engine::add_worktree(
        repo_path(fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    state.worktree.path
}

fn commit_ahead_of_main(worktree_path: &str) {
    let repo = Repository::open(worktree_path).expect("linked worktree must be openable");
    test_support::commit_path(&repo, AHEAD_FILE, "ahead\n", "ahead commit", &test_signature());
}

fn commit_on_main(fixture: &Fixture, file_name: &str, contents: &str) {
    test_support::commit_path(
        &fixture.repo,
        file_name,
        contents,
        "main advance commit",
        &test_signature(),
    );
}

fn commit_divergent_branch(
    repo: &Repository,
    base: &git2::Commit<'_>,
    branch_name: &str,
    file_name: &str,
    contents: &str,
) -> git2::Oid {
    let full_ref = format!("refs/heads/{branch_name}");
    commit_child_tree(
        repo,
        Some(&full_ref),
        base.id(),
        &[(file_name, contents)],
        "divergent commit",
        &test_signature(),
    )
}

fn lock_request(worktree_path: &str, locked: bool, reason: Option<&str>) -> WorktreeLockRequest {
    WorktreeLockRequest {
        worktree_path: worktree_path.to_string(),
        locked,
        reason: reason.map(str::to_string),
    }
}

fn removal_request(worktree_path: &str) -> WorktreeRemoveWithBranchRequest {
    WorktreeRemoveWithBranchRequest {
        worktree_path: worktree_path.to_string(),
        branch_name: FEATURE_BRANCH.to_string(),
    }
}

fn assert_population(actual: usize, expected: usize, label: &str) {
    assert!(actual >= MINIMUM_POPULATION, "{label} must be populated at runtime, got {actual}");
    assert_eq!(actual, expected, "unexpected {label} count");
}

fn stored_lock_reason(fixture: &Fixture) -> Option<String> {
    let worktree =
        fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).expect("worktree must be findable");
    match worktree.is_locked().expect("lock status must be readable") {
        WorktreeLockStatus::Unlocked => None,
        WorktreeLockStatus::Locked(Some(reason)) => Some(reason),
        WorktreeLockStatus::Locked(None) => Some(String::new()),
    }
}

#[test]
fn lock_then_unlock_round_trips_the_worktree_lock_state() {
    let fixture = build_fixture("round-trip");
    let worktree_path = add_feature_worktree(&fixture);

    let locked = git_engine::set_worktree_lock(
        repo_path(&fixture),
        &lock_request(&worktree_path, true, None),
    )
    .expect("worktree must lock");
    assert!(locked.worktree.locked, "engine state must report the worktree as locked");
    assert_eq!(locked.worktree.lock_reason, None);
    assert_eq!(locked.worktree.path, worktree_path);
    assert!(stored_lock_reason(&fixture).is_some(), "libgit2 must report the worktree as locked");

    let unlocked = git_engine::set_worktree_lock(
        repo_path(&fixture),
        &lock_request(&worktree_path, false, None),
    )
    .expect("worktree must unlock");
    assert!(!unlocked.worktree.locked, "engine state must report the worktree as unlocked");
    assert_eq!(unlocked.worktree.lock_reason, None);
    assert!(stored_lock_reason(&fixture).is_none(), "libgit2 must report the worktree as unlocked");
}

#[test]
fn lock_refuses_a_path_outside_the_repository() {
    let fixture = build_fixture("lock-outside");
    add_feature_worktree(&fixture);
    let outside = build_scratch_directory("lock-outside-target");

    let err = git_engine::set_worktree_lock(
        repo_path(&fixture),
        &lock_request(&path_string(&outside.path), true, None),
    )
    .expect_err("a path outside the repository must be refused");
    assert!(matches!(err, Error::WorktreeLockRefused { .. }), "unexpected error: {err}");
    assert!(stored_lock_reason(&fixture).is_none(), "the real worktree must remain unlocked");
}

#[test]
fn remove_worktree_with_branch_removes_the_worktree_and_the_branch() {
    let fixture = build_fixture("remove-with-branch");
    let worktree_path = add_feature_worktree(&fixture);
    let before = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population(before.len(), EXPECTED_WORKTREE_COUNT_AFTER_ADD, "worktrees before removal");
    assert!(
        fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_ok(),
        "the branch must exist before removal"
    );

    let removed = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree and branch must be removed");
    assert_eq!(removed.worktree.path, worktree_path);

    let after = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population(after.len(), EXPECTED_PRIMARY_WORKTREE_COUNT, "worktrees after removal");
    assert!(!Path::new(&worktree_path).exists(), "the worktree directory must be gone");
    assert!(
        fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_err(),
        "the branch must be gone"
    );
}

#[test]
fn remove_worktree_with_branch_refuses_the_current_worktree() {
    let fixture = build_fixture("remove-current");
    let worktree_path = add_feature_worktree(&fixture);

    let consequence = git_engine::preview_worktree_removal_with_branch(
        &worktree_path,
        &removal_request(&worktree_path),
    )
    .expect("consequence must be computable");
    assert_population(
        consequence.blockers.len(),
        EXPECTED_BLOCKER_COUNT,
        "current-worktree blockers",
    );
    assert!(matches!(consequence.blockers[0], ConsequenceBlocker::WorktreeIsCurrent));

    let err = git_engine::remove_worktree_with_branch(
        &worktree_path,
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("removing the current worktree must be refused");
    assert!(matches!(err, Error::BranchMutationRefused { .. }), "unexpected error: {err}");
    assert!(Path::new(&worktree_path).exists(), "the worktree must survive a refusal");
    assert!(
        fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_ok(),
        "the branch must survive a refusal"
    );
}

#[test]
fn remove_worktree_with_branch_refuses_a_locked_worktree() {
    let fixture = build_fixture("remove-locked");
    let worktree_path = add_feature_worktree(&fixture);
    git_engine::set_worktree_lock(
        repo_path(&fixture),
        &lock_request(&worktree_path, true, Some(LOCK_REASON)),
    )
    .expect("worktree must lock");

    let consequence = git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
    )
    .expect("consequence must be computable");
    assert_population(consequence.blockers.len(), EXPECTED_BLOCKER_COUNT, "locked blockers");
    assert!(matches!(consequence.blockers[0], ConsequenceBlocker::WorktreeLocked));

    let err = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("removing a locked worktree must be refused");
    assert!(matches!(err, Error::BranchMutationRefused { .. }), "unexpected error: {err}");
    assert!(Path::new(&worktree_path).exists(), "the worktree must survive a refusal");
    assert!(
        fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_ok(),
        "the branch must survive a refusal"
    );
}

fn locked_worktree_with_deleted_directory(fixture: &Fixture) -> String {
    let worktree_path = add_feature_worktree(fixture);
    git_engine::set_worktree_lock(
        repo_path(fixture),
        &lock_request(&worktree_path, true, Some(LOCK_REASON)),
    )
    .expect("worktree must lock");
    std::fs::remove_dir_all(&worktree_path).expect("linked directory must be removable");
    worktree_path
}

#[test]
fn listing_keeps_a_locked_worktree_with_a_deleted_directory() {
    let fixture = build_fixture("locked-deleted-listing");
    let worktree_path = locked_worktree_with_deleted_directory(&fixture);

    let listed = git_engine::list_worktrees(repo_path(&fixture)).expect("listing must succeed");

    assert_population(listed.len(), EXPECTED_WORKTREE_COUNT_AFTER_ADD, "listed worktrees");
    let locked: Vec<_> = listed.iter().filter(|worktree| worktree.path == worktree_path).collect();
    assert_population(locked.len(), LOCKED_MISSING_WORKTREE_COUNT, "locked missing worktrees");
    assert_eq!(locked[0].branch_name.as_deref(), Some(FEATURE_BRANCH));
    assert!(locked[0].locked, "the record must stay locked");
    assert!(!locked[0].prunable, "a locked worktree is never prunable");

    let state = git_engine::get_worktree_state(repo_path(&fixture), &worktree_path)
        .expect("state of a locked missing worktree must resolve");
    assert!(state.worktree.locked);
    assert!(!state.worktree.is_current);
    assert!(state.status.entries.is_empty());
}

#[test]
fn checkout_refuses_a_branch_held_by_a_locked_worktree_with_a_deleted_directory() {
    let fixture = build_fixture("locked-deleted-checkout");
    let worktree_path = locked_worktree_with_deleted_directory(&fixture);
    let previous_head = fixture.repo.head().expect("main HEAD must resolve").target();

    let error = git_engine::checkout_branch(
        repo_path(&fixture),
        &CheckoutRequest { target: FEATURE_BRANCH.to_string() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("a locked worktree still owns its branch");

    assert!(
        matches!(
            &error,
            Error::Git { operation: "checkout_refused", detail }
                if detail.contains(FEATURE_BRANCH) && detail.contains(&worktree_path)
        ),
        "unexpected checkout refusal: {error}"
    );
    assert_eq!(fixture.repo.head().expect("main HEAD must resolve").target(), previous_head);
}

#[test]
fn remove_worktree_with_branch_refuses_an_unmerged_branch() {
    let fixture = build_fixture("remove-unmerged");
    let worktree_path = add_feature_worktree(&fixture);
    commit_ahead_of_main(&worktree_path);

    let consequence = git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
    )
    .expect("consequence must be computable");
    assert_population(consequence.blockers.len(), EXPECTED_BLOCKER_COUNT, "unmerged blockers");
    assert!(matches!(
        &consequence.blockers[0],
        ConsequenceBlocker::BranchUnmerged { branch_name, checked_ref }
            if branch_name == FEATURE_BRANCH
                && checked_ref == HEAD_CHECKED_REF
    ));

    let err = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("removing an unmerged branch must be refused");
    assert!(matches!(err, Error::BranchMutationRefused { .. }), "unexpected error: {err}");
    assert!(Path::new(&worktree_path).exists(), "the worktree must survive a refusal");
    assert!(
        fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_ok(),
        "the branch must survive a refusal"
    );
}

#[test]
fn worktree_removal_accepts_a_head_reachable_from_its_upstream() {
    let fixture = build_fixture("remove-upstream-merged");
    let worktree_path = add_feature_worktree(&fixture);
    commit_ahead_of_main(&worktree_path);
    let tip = feature_tip(&fixture);
    let main_tip = fixture.repo.head().unwrap().target().unwrap();
    assert_ne!(main_tip, tip);
    let commit = fixture.repo.find_commit(tip).unwrap();
    fixture.repo.branch(UPSTREAM_BRANCH, &commit, false).unwrap();
    fixture
        .repo
        .find_branch(FEATURE_BRANCH, BranchType::Local)
        .unwrap()
        .set_upstream(Some(UPSTREAM_BRANCH))
        .unwrap();

    let consequence = git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
    )
    .unwrap();
    assert_population(consequence.deleted_refs.len(), EXPECTED_DELETED_REF_COUNT, "deleted refs");
    assert!(consequence.blockers.is_empty());
    git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(!Path::new(&worktree_path).exists());
    assert!(fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_err());
}

#[test]
fn consequence_preview_agrees_with_the_executed_removal() {
    let fixture = build_fixture("consequence-clean");
    let worktree_path = add_feature_worktree(&fixture);

    let consequence = git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
    )
    .expect("consequence must be computable");
    assert_population(
        consequence.removed_worktree_paths.len(),
        EXPECTED_REMOVED_WORKTREE_COUNT,
        "removed worktree paths",
    );
    assert_population(consequence.deleted_refs.len(), EXPECTED_DELETED_REF_COUNT, "deleted refs");
    assert_eq!(consequence.removed_worktree_paths[0], worktree_path);
    assert_eq!(consequence.deleted_refs[0], format!("refs/heads/{FEATURE_BRANCH}"));
    assert!(consequence.discarded_paths.is_empty(), "a clean worktree discards no paths");
    assert!(consequence.discarded_commits.is_empty(), "a merged branch discards no commits");
    assert!(!consequence.truncated, "a clean worktree cannot truncate");
    assert!(consequence.blockers.is_empty(), "a removable worktree must report no blockers");
    assert!(matches!(
        &consequence.operation,
        DestructiveOperation::RemoveWorktreeWithBranch { worktree_path: previewed, branch_name }
            if previewed == &worktree_path && branch_name == FEATURE_BRANCH
    ));

    git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("the previewed removal must succeed");

    for previewed in &consequence.removed_worktree_paths {
        assert!(!Path::new(previewed).exists(), "previewed worktree {previewed} must be gone");
    }
    for previewed in &consequence.deleted_refs {
        assert!(
            fixture.repo.find_reference(previewed).is_err(),
            "previewed ref {previewed} must be gone"
        );
    }
}

#[test]
fn remove_worktree_with_branch_reports_partial_success_when_branch_delete_fails() {
    let fixture = build_fixture("remove-partial");
    let worktree_path = add_feature_worktree(&fixture);

    let base = fixture
        .repo
        .head()
        .expect("main head must be readable")
        .peel_to_commit()
        .expect("main head must peel to a commit");
    commit_on_main(&fixture, MAIN_AHEAD_FILE, "ahead\n");
    let diverge_oid =
        commit_divergent_branch(&fixture.repo, &base, DIVERGE_BRANCH, DIVERGE_FILE, "diverge\n");
    let diverge_commit =
        fixture.repo.find_commit(diverge_oid).expect("divergent commit must be findable");
    let annotated = fixture
        .repo
        .find_annotated_commit(diverge_commit.id())
        .expect("divergent commit must be annotatable");
    fixture.repo.merge(&[&annotated], None, None).expect("merge must start on the main repository");
    assert_eq!(
        fixture.repo.state(),
        RepositoryState::Merge,
        "main repository must be mid-merge before removal is attempted"
    );
    assert!(
        fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_ok(),
        "the feature branch must exist before removal"
    );

    let err = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("branch deletion must fail while the main repository is mid-merge");
    assert!(
        matches!(
            &err,
            Error::WorktreeRemovalPartiallySucceeded { worktree_path: reported_path, branch_name, .. }
                if reported_path == &worktree_path && branch_name == FEATURE_BRANCH
        ),
        "unexpected error: {err}"
    );
    assert!(!Path::new(&worktree_path).exists(), "the worktree directory must be removed");
    assert!(
        fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_ok(),
        "the branch must survive when its deletion fails"
    );
}

#[test]
fn removing_a_worktree_in_an_operation_needs_and_accepts_a_confirmed_loss() {
    for (marker, content) in [("MERGE_HEAD", "HEAD\n"), ("sequencer/todo", "pick HEAD subject\n")] {
        let fixture = build_fixture("remove-worktree-conflicted");
        let checkout = add_feature_worktree(&fixture);
        let linked = Repository::open(&checkout).unwrap();
        std::fs::write(Path::new(&checkout).join(README_FILE), "half resolved\n").unwrap();
        let head = linked.head().unwrap().target().unwrap();
        let marker = linked.path().join(marker);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(marker, content.replace("HEAD", &head.to_string())).unwrap();

        let error = crate::common::remove_worktree(repo_path(&fixture), &checkout, 1).unwrap_err();
        let Error::Discard { reason: shared_errors::DiscardRejection::SaveRequired { paths, .. } } =
            error
        else {
            panic!("a paused operation must ask for a confirmed loss: {error:?}");
        };
        assert_eq!(paths, [README_FILE]);
        let mut staged = None;
        git_engine::stage_worktree_removal(
            repo_path(&fixture),
            &checkout,
            1,
            Some(&paths),
            &mut staged,
        )
        .unwrap();
        staged.unwrap().delete().unwrap();
        assert!(!Path::new(&checkout).exists());
    }
}

#[test]
fn removing_local_changes_requires_a_backup_restorable_in_the_surviving_checkout() {
    let fixture = build_fixture("remove-worktree-ledger");
    let checkout = add_feature_worktree(&fixture);
    let linked = Repository::open(&checkout).unwrap();
    let tracked = Path::new(&checkout).join(README_FILE);
    let untracked = Path::new(&checkout).join(DIRTY_FILE);
    std::fs::write(&tracked, "staged edit\n").unwrap();
    test_support::stage(&linked, README_FILE);
    std::fs::write(&tracked, "unstaged edit\n").unwrap();
    std::fs::write(&untracked, "untracked edit\n").unwrap();
    let markers = fixture.repo.commondir().join("gitvane/discards");
    std::fs::create_dir_all(markers.parent().unwrap()).unwrap();
    std::fs::write(&markers, "blocked").unwrap();

    assert!(crate::common::remove_worktree(repo_path(&fixture), &checkout, 1).is_err());
    assert_eq!(std::fs::read_to_string(&tracked).unwrap(), "unstaged edit\n");
    assert_eq!(std::fs::read_to_string(&untracked).unwrap(), "untracked edit\n");
    assert!(Path::new(&checkout).join(".git").exists());
    std::fs::remove_file(markers).unwrap();
    drop(linked);

    crate::common::remove_worktree(repo_path(&fixture), &checkout, 1).unwrap();
    assert!(!Path::new(&checkout).exists());
    let listing = git_engine::list_discards(repo_path(&fixture)).unwrap();
    assert_eq!(listing.entries.len(), 1);
    let restored =
        git_engine::restore_discard(repo_path(&fixture), &listing.entries[0].id).unwrap();
    assert_eq!(restored.status, shared_types::DiscardRestoreStatus::Applied);
    assert_eq!(std::fs::read_to_string(fixture.path.join(README_FILE)).unwrap(), "unstaged edit\n");
    assert_eq!(std::fs::read_to_string(fixture.path.join(DIRTY_FILE)).unwrap(), "untracked edit\n");
    let reopened = Repository::open(&fixture.path).unwrap();
    let entry = reopened.index().unwrap().get_path(Path::new(README_FILE), 0).unwrap();
    assert_eq!(reopened.find_blob(entry.id).unwrap().content(), b"staged edit\n");
    let checkout = add_feature_worktree(&fixture);
    let tracked = Path::new(&checkout).join(README_FILE);
    const OVERSIZED_BYTES: u64 = 50 * 1024 * 1024 + 1;
    std::fs::File::create(&tracked).unwrap().set_len(OVERSIZED_BYTES).unwrap();
    let error = crate::common::remove_worktree(repo_path(&fixture), &checkout, 1).unwrap_err();
    assert!(
        matches!(error, Error::Discard { reason: shared_errors::DiscardRejection::SaveRequired { ref paths, ref reason } }
        if paths == &[README_FILE.to_owned()] && reason.contains("too large"))
    );
    assert_eq!(std::fs::metadata(&tracked).unwrap().len(), OVERSIZED_BYTES);
    let mut staged = None;
    let error = git_engine::stage_worktree_removal(
        repo_path(&fixture),
        &checkout,
        1,
        Some(&[DIRTY_FILE.to_owned()]),
        &mut staged,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::Discard { reason: shared_errors::DiscardRejection::SaveRequired { .. } }
    ));
    assert_eq!(std::fs::metadata(&tracked).unwrap().len(), OVERSIZED_BYTES);
    git_engine::stage_worktree_removal(
        repo_path(&fixture),
        &checkout,
        1,
        Some(&[README_FILE.to_owned()]),
        &mut staged,
    )
    .unwrap();
    staged.unwrap().delete().unwrap();
    assert!(!Path::new(&checkout).exists());
}

#[test]
fn remove_worktree_with_branch_force_overrides_locked_and_dirty_blockers() {
    let fixture = build_fixture("remove-with-branch-forced");
    let worktree_path = add_feature_worktree(&fixture);
    git_engine::set_worktree_lock(
        repo_path(&fixture),
        &lock_request(&worktree_path, true, Some(LOCK_REASON)),
    )
    .expect("worktree must lock");
    std::fs::write(Path::new(&worktree_path).join(DIRTY_FILE), "untracked\n")
        .expect("untracked file must be writable");

    let refused = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(refused.is_err(), "an unforced removal must still be blocked");

    let removed = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        2,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("a doubled force must override both the lock and the dirty blockers");
    assert_eq!(removed.worktree.path, worktree_path);
    assert!(!Path::new(&worktree_path).exists(), "the worktree directory must be gone");
    assert!(
        fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_err(),
        "the branch must be gone"
    );
}

fn add_lagging_worktree(fixture: &Fixture) -> String {
    git_engine::add_worktree(
        repo_path(fixture),
        LAGGING_WORKTREE_NAME,
        LAGGING_WORKTREE_PATH,
        LAGGING_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap()
    .worktree
    .path
}

fn feature_tip(fixture: &Fixture) -> git2::Oid {
    fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).unwrap().get().target().unwrap()
}

#[test]
fn worktree_removal_accepts_a_remote_branch_from_a_lagging_linked_checkout() {
    let fixture = build_fixture("remove-remote-linked");
    let worktree_path = add_feature_worktree(&fixture);
    let lagging_path = add_lagging_worktree(&fixture);
    commit_ahead_of_main(&worktree_path);
    let tip = feature_tip(&fixture);
    fixture.repo.reference(REMOTE_BRANCH_REF, tip, false, "PROJ-3019").unwrap();
    let lagging = Repository::open(&lagging_path).unwrap();
    assert_ne!(lagging.head().unwrap().target(), Some(tip));

    let preview = git_engine::preview_worktree_removal_with_branch(
        &lagging_path,
        &removal_request(&worktree_path),
    )
    .unwrap();
    assert!(preview.removed_worktree_paths.len() >= MINIMUM_POPULATION);
    assert!(preview.blockers.is_empty());
    git_engine::remove_worktree_with_branch(
        &lagging_path,
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert!(!Path::new(&worktree_path).exists());
    assert!(fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_err());
    assert_eq!(fixture.repo.find_reference(REMOTE_BRANCH_REF).unwrap().target(), Some(tip));
    assert!(Path::new(&lagging_path).exists());
}

const SUBMODULE_PATH: &str = "vendor/module";
const SUBMODULE_ORIGIN: &str = "submodule-origin";
const SECOND_WORKTREE: &str = "second-worktree";
const SECOND_BRANCH: &str = "second-branch";
const LOCAL_ONLY_BRANCH: &str = "local-only";
const GIT_IDENTITY: [&str; 6] = [
    "-c",
    "user.name=Test",
    "-c",
    "user.email=test@example.test",
    "-c",
    "protocol.file.allow=always",
];

fn git(directory: &Path, arguments: &[&str]) {
    let output = process::Command::new("git")
        .args(GIT_IDENTITY)
        .args(arguments)
        .current_dir(directory)
        .output()
        .expect("git must run");
    assert!(
        output.status.success(),
        "git {arguments:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fixture_with_submodule(name: &str) -> (Fixture, ScratchDirectory) {
    let fixture = build_fixture(name);
    let origin = build_scratch_directory(&format!("{name}-{SUBMODULE_ORIGIN}"));
    git(&origin.path, &["init", "-b", "main"]);
    std::fs::write(origin.path.join(README_FILE), "module\n").expect("origin file must write");
    git(&origin.path, &["add", README_FILE]);
    git(&origin.path, &["commit", "-m", "module"]);
    git(&fixture.path, &["submodule", "add", &path_string(&origin.path), SUBMODULE_PATH]);
    git(&fixture.path, &["commit", "-m", "add module"]);
    (fixture, origin)
}

fn add_worktree_with_absorbed_submodule(fixture: &Fixture, name: &str, branch: &str) -> String {
    let path = git_engine::add_worktree(
        repo_path(fixture),
        name,
        name,
        branch,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created")
    .worktree
    .path;
    git(Path::new(&path), &["submodule", "update", "--init"]);
    path
}

#[test]
fn remove_worktree_submodule_check_never_runs_the_fsmonitor_command() {
    let (fixture, origin) = fixture_with_submodule("submodule-fsmonitor-removal");
    let path =
        add_worktree_with_absorbed_submodule(&fixture, FEATURE_WORKTREE_NAME, FEATURE_BRANCH);
    let module = Path::new(&path).join(SUBMODULE_PATH);
    let marker = origin.path.join("fsmonitor-ran");
    git(&module, &["config", "core.fsmonitor", &format!("touch {}", marker.display())]);
    assert!(module.join(README_FILE).is_file());
    crate::common::remove_worktree(repo_path(&fixture), &path, 0)
        .expect("clean submodule must not block removal");
    assert!(!Path::new(&path).exists());
    assert!(!marker.exists());
}

#[test]
fn remove_worktree_allows_clean_pushed_absorbed_submodule_and_refuses_unpushed_one() {
    let (fixture, _origin) = fixture_with_submodule("absorbed-submodule-removal");

    let first =
        add_worktree_with_absorbed_submodule(&fixture, FEATURE_WORKTREE_NAME, FEATURE_BRANCH);
    let first_admin = fixture.path.join(".git/worktrees").join(FEATURE_WORKTREE_NAME);
    assert!(first_admin.join("modules").is_dir(), "submodule gitdir must be absorbed");
    crate::common::remove_worktree(repo_path(&fixture), &first, 0)
        .expect("clean pushed absorbed submodule must not block removal");
    assert!(!Path::new(&first).exists());
    assert!(!first_admin.exists());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_err());

    let second = add_worktree_with_absorbed_submodule(&fixture, SECOND_WORKTREE, SECOND_BRANCH);
    let module = Path::new(&second).join(SUBMODULE_PATH);
    git(&module, &["commit", "--allow-empty", "-m", "unpushed"]);
    git(&module, &["branch", LOCAL_ONLY_BRANCH]);
    git(&module, &["checkout", "--detach", "HEAD~1"]);
    let error = crate::common::remove_worktree(repo_path(&fixture), &second, 0)
        .expect_err("an unpushed submodule commit must prevent removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert!(module.join(README_FILE).is_file());
    assert!(fixture.repo.find_worktree(SECOND_WORKTREE).is_ok());
}

fn relative_path(from: &Path, to: &Path) -> String {
    let ascent = "../".repeat(from.canonicalize().unwrap().components().count() - 1);
    let target = to.canonicalize().unwrap();
    format!("{ascent}{}", path_string(target.strip_prefix("/").unwrap()))
}

#[test]
fn remove_worktree_allows_a_relative_submodule_origin_that_holds_the_commits() {
    let (fixture, origin) = fixture_with_submodule("relative-origin-removal");
    let path =
        add_worktree_with_absorbed_submodule(&fixture, FEATURE_WORKTREE_NAME, FEATURE_BRANCH);
    let module = Path::new(&path).join(SUBMODULE_PATH);
    git(&module, &["remote", "set-url", "origin", &relative_path(&module, &origin.path)]);
    crate::common::remove_worktree(repo_path(&fixture), &path, 0)
        .expect("a relative origin that holds the commits is a second copy");
    assert!(!Path::new(&path).exists());
}

#[test]
fn remove_worktree_refuses_relative_submodule_origins_that_prove_nothing() {
    let mut refused = 0;
    for (name, inside) in
        [("relative-origin-without-commits", false), ("relative-origin-inside-worktree", true)]
    {
        let (fixture, origin) = fixture_with_submodule(name);
        let path =
            add_worktree_with_absorbed_submodule(&fixture, FEATURE_WORKTREE_NAME, FEATURE_BRANCH);
        let module = Path::new(&path).join(SUBMODULE_PATH);
        git(&module, &["commit", "--allow-empty", "-m", "unpushed"]);
        git(&module, &["update-ref", "refs/remotes/origin/work", "HEAD"]);
        let target = if inside {
            std::fs::write(fixture.path.join(".git/info/exclude"), "doomed.git/\n").unwrap();
            git(Path::new(&path), &["init", "--bare", "doomed.git"]);
            let doomed = Path::new(&path).join("doomed.git");
            git(&module, &["push", &path_string(&doomed), "HEAD:refs/heads/work"]);
            doomed
        } else {
            origin.path.clone()
        };
        git(&module, &["remote", "set-url", "origin", &relative_path(&module, &target)]);
        git(&module, &["checkout", "--detach", "HEAD~1"]);
        let error = crate::common::remove_worktree(repo_path(&fixture), &path, 0)
            .expect_err("the commits have no second copy outside the worktree");
        assert!(matches!(error, Error::Worktree { operation: "remove", detail }
            if detail.contains("unpushed commits")));
        assert!(module.join(README_FILE).is_file());
        refused += 1;
    }
    assert_eq!(refused, 2);
}

#[test]
fn remove_worktree_allows_submodule_with_release_tags_outside_every_branch() {
    let (fixture, origin) = fixture_with_submodule("release-tag-submodule-removal");
    git(&origin.path, &["checkout", "-b", "release"]);
    git(&origin.path, &["commit", "--allow-empty", "-m", "release only"]);
    git(&origin.path, &["tag", RELEASE_TAG]);
    git(&origin.path, &["checkout", "main"]);
    git(&origin.path, &["branch", "-D", "release"]);
    let module = fixture.path.join(SUBMODULE_PATH);
    git(&module, &["fetch", "--tags"]);

    let first =
        add_worktree_with_absorbed_submodule(&fixture, FEATURE_WORKTREE_NAME, FEATURE_BRANCH);
    let tags = Repository::open(Path::new(&first).join(SUBMODULE_PATH))
        .expect("submodule must open")
        .tag_names(None)
        .expect("tags must list")
        .len();
    assert_eq!(tags, 1, "the clone must carry the release tag");
    crate::common::remove_worktree(repo_path(&fixture), &first, 0)
        .expect("a fetched release tag the main module also holds must not block removal");
    assert!(!Path::new(&first).exists());

    let second = add_worktree_with_absorbed_submodule(&fixture, SECOND_WORKTREE, SECOND_BRANCH);
    let module = Path::new(&second).join(SUBMODULE_PATH);
    git(&module, &["commit", "--allow-empty", "-m", "unpushed"]);
    git(&module, &["tag", "local-work"]);
    git(&module, &["checkout", "--detach", "HEAD~1"]);
    let error = crate::common::remove_worktree(repo_path(&fixture), &second, 0)
        .expect_err("a local tag holding unpushed work must prevent removal");
    assert_tags_need_confirmation(error, "local-work");
    assert!(module.join(README_FILE).is_file());
}

fn assert_tags_need_confirmation(error: Error, tag: &str) {
    let expected = NestedReason::TagsOnly { count: 1, names: vec![tag.to_owned()] }.to_string();
    assert!(
        matches!(&error, Error::Discard {
            reason: shared_errors::DiscardRejection::SaveRequired { paths, reason },
        } if paths == &[SUBMODULE_PATH.to_owned()] && reason == &expected),
        "unexpected error: {error:?}"
    );
}

fn remove_confirmed(fixture: &Fixture, path: &str) -> Result<(), Error> {
    let mut staged = None;
    git_engine::stage_worktree_removal(repo_path(fixture), path, 0, Some(&[]), &mut staged)?;
    staged.map_or(Ok(()), git_engine::StagedWorktreeRemoval::delete)
}

#[test]
fn remove_worktree_asks_to_confirm_upstream_tags_without_a_main_submodule_checkout() {
    let (fixture, origin) = fixture_with_submodule("uninitialised-main-tag-removal");
    git(&origin.path, &["checkout", "-b", "release"]);
    git(&origin.path, &["commit", "--allow-empty", "-m", "release only"]);
    git(&origin.path, &["tag", RELEASE_TAG]);
    git(&origin.path, &["checkout", "main"]);
    git(&origin.path, &["branch", "-D", "release"]);
    git(&fixture.path, &["submodule", "deinit", "-f", SUBMODULE_PATH]);
    std::fs::remove_dir_all(fixture.path.join(".git/modules").join(SUBMODULE_PATH)).unwrap();

    let first =
        add_worktree_with_absorbed_submodule(&fixture, FEATURE_WORKTREE_NAME, FEATURE_BRANCH);
    let error = crate::common::remove_worktree(repo_path(&fixture), &first, 0)
        .expect_err("tags no remote branch reaches must be confirmed");
    assert_tags_need_confirmation(error, RELEASE_TAG);
    remove_confirmed(&fixture, &first).expect("a confirmation covers tags");
    assert!(!Path::new(&first).exists());

    let second = add_worktree_with_absorbed_submodule(&fixture, SECOND_WORKTREE, SECOND_BRANCH);
    let module = Path::new(&second).join(SUBMODULE_PATH);
    git(&module, &["commit", "--allow-empty", "-m", "unpushed"]);
    git(&module, &["branch", LOCAL_ONLY_BRANCH]);
    git(&module, &["checkout", "--detach", "HEAD~1"]);
    let error =
        remove_confirmed(&fixture, &second).expect_err("a confirmation must not cover own commits");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("unpushed commits")));
    assert!(module.join(README_FILE).is_file());
}

#[test]
fn remove_worktree_refuses_commits_held_only_by_unproven_remote_tracking_refs() {
    let mut refused = 0;
    for (name, tracking) in [
        ("unconfigured-remote-submodule", "refs/remotes/handmade/work"),
        ("forged-tracking-submodule", "refs/remotes/origin/work"),
    ] {
        let (fixture, _origin) = fixture_with_submodule(name);
        let path =
            add_worktree_with_absorbed_submodule(&fixture, FEATURE_WORKTREE_NAME, FEATURE_BRANCH);
        let module = Path::new(&path).join(SUBMODULE_PATH);
        git(&module, &["commit", "--allow-empty", "-m", "unpushed"]);
        git(&module, &["update-ref", tracking, "HEAD"]);
        git(&module, &["checkout", "--detach", "HEAD~1"]);
        let error = crate::common::remove_worktree(repo_path(&fixture), &path, 0)
            .expect_err("a tracking ref the remote does not back is no proof");
        assert!(matches!(error, Error::Worktree { operation: "remove", detail }
            if detail.contains("unpushed commits")));
        assert!(module.join(README_FILE).is_file());
        refused += 1;
    }
    assert_eq!(refused, 2);
}

#[test]
fn remove_worktree_refuses_a_local_remote_that_is_removed_together_with_the_worktree() {
    let (fixture, _origin) = fixture_with_submodule("doomed-remote-submodule");
    let path =
        add_worktree_with_absorbed_submodule(&fixture, FEATURE_WORKTREE_NAME, FEATURE_BRANCH);
    let module = Path::new(&path).join(SUBMODULE_PATH);
    let admin = fixture.path.join(".git/worktrees").join(FEATURE_WORKTREE_NAME);
    git(&admin, &["init", "--bare", "doomed.git"]);
    let doomed = path_string(&admin.join("doomed.git"));
    git(&module, &["commit", "--allow-empty", "-m", "unpushed"]);
    git(&module, &["push", &doomed, "HEAD~1:refs/heads/main", "HEAD:refs/heads/work"]);
    git(&module, &["remote", "set-url", "origin", &doomed]);
    git(&module, &["update-ref", "refs/remotes/origin/work", "HEAD"]);
    git(&module, &["checkout", "--detach", "HEAD~1"]);
    let error = crate::common::remove_worktree(repo_path(&fixture), &path, 0)
        .expect_err("a remote inside the removed directories is no proof");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("unpushed commits")));
    assert!(module.join(README_FILE).is_file());
}

const STAGED_FILE: &str = "staged.txt";
const INNER_MODULE: &str = "modules/inner";

fn worktree_with_deinitialised_submodule(
    fixture: &Fixture,
    prepare: fn(&Path),
) -> (String, PathBuf) {
    let path = add_worktree_with_absorbed_submodule(fixture, FEATURE_WORKTREE_NAME, FEATURE_BRANCH);
    let module = Path::new(&path).join(SUBMODULE_PATH);
    prepare(&module);
    git(Path::new(&path), &["submodule", "deinit", "-f", SUBMODULE_PATH]);
    let gitdir = fixture
        .path
        .join(".git/worktrees")
        .join(FEATURE_WORKTREE_NAME)
        .join("modules")
        .join(SUBMODULE_PATH);
    assert!(gitdir.join("HEAD").is_file(), "deinit must keep the module gitdir");
    assert!(
        std::fs::read_dir(&module).expect("module dir must list").next().is_none(),
        "deinit must empty the checkout so the gitdir is unaccounted"
    );
    (path, gitdir)
}

fn assert_removal_refused(fixture: &Fixture, path: &str, gitdir: &Path) {
    let error = crate::common::remove_worktree(repo_path(fixture), path, 0)
        .expect_err("an unaccounted module gitdir that is not provably clean must prevent removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert!(gitdir.join("HEAD").is_file());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
}

#[test]
fn remove_worktree_allows_clean_pushed_unaccounted_module_gitdir() {
    let (fixture, _origin) = fixture_with_submodule("unaccounted-clean-removal");
    let (path, gitdir) = worktree_with_deinitialised_submodule(&fixture, |_| {});
    crate::common::remove_worktree(repo_path(&fixture), &path, 0)
        .expect("a clean pushed unaccounted module gitdir must not block removal");
    assert!(!Path::new(&path).exists());
    assert!(!gitdir.exists());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_err());
}

#[test]
fn remove_worktree_refuses_unaccounted_module_gitdir_with_unpushed_commit() {
    let (fixture, _origin) = fixture_with_submodule("unaccounted-unpushed-removal");
    let (path, gitdir) = worktree_with_deinitialised_submodule(&fixture, |module| {
        git(module, &["commit", "--allow-empty", "-m", "unpushed"]);
    });
    assert_removal_refused(&fixture, &path, &gitdir);
}

#[test]
fn remove_worktree_refuses_unaccounted_module_gitdir_with_staged_change() {
    let (fixture, _origin) = fixture_with_submodule("unaccounted-staged-removal");
    let (path, gitdir) = worktree_with_deinitialised_submodule(&fixture, |module| {
        std::fs::write(module.join(STAGED_FILE), "staged\n").expect("staged file must write");
        git(module, &["add", STAGED_FILE]);
    });
    assert_removal_refused(&fixture, &path, &gitdir);
}

#[test]
fn remove_worktree_refuses_nested_modules_dir_with_unpushed_work() {
    let (fixture, _origin) = fixture_with_submodule("unaccounted-nested-removal");
    let (path, gitdir) = worktree_with_deinitialised_submodule(&fixture, |_| {});
    let inner = Repository::init_bare(gitdir.join(INNER_MODULE)).expect("inner module must init");
    let tree = inner
        .find_tree(inner.treebuilder(None).expect("tree builder").write().expect("tree writes"))
        .expect("empty tree must be findable");
    let signature = test_signature();
    inner
        .commit(Some("HEAD"), &signature, &signature, "nested unpushed", &tree, &[])
        .expect("nested commit must succeed");
    assert_removal_refused(&fixture, &path, &gitdir);
    assert!(gitdir.join(INNER_MODULE).join("HEAD").is_file());
}

#[test]
fn remove_worktree_refuses_unaccounted_module_gitdir_whose_core_worktree_escapes_the_checkout() {
    let (fixture, _origin) = fixture_with_submodule("unaccounted-escaping-core-worktree");
    let (path, gitdir) = worktree_with_deinitialised_submodule(&fixture, |_| {});
    let outside = build_scratch_directory("unaccounted-escaping-core-worktree-outside");
    Repository::init(outside.path.join(INNER_MODULE)).expect("outside repository must init");
    git(&gitdir, &["config", "--file", "config", "core.worktree", &path_string(&outside.path)]);
    let error = crate::common::remove_worktree(repo_path(&fixture), &path, 0)
        .expect_err("a core.worktree outside the checkout must prevent removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains(&NestedReason::WorkdirMismatch.to_string())));
    assert!(gitdir.join("HEAD").is_file());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
}

#[test]
fn removing_a_worktree_keeps_its_backup_when_an_old_ledger_entry_is_unreadable() {
    let fixture = build_fixture("remove-worktree-unreadable-ledger");
    let checkout = add_feature_worktree(&fixture);
    std::fs::write(Path::new(&checkout).join(README_FILE), "local change\n").unwrap();
    let old = fixture.repo.head().unwrap().target().unwrap();
    let old_ref = format!("refs/ngg/discard/{old}");
    fixture.repo.reference(&old_ref, old, false, "unreadable discard").unwrap();
    let markers = fixture.repo.commondir().join("gitvane/discards");
    std::fs::create_dir_all(&markers).unwrap();
    std::fs::write(markers.join(old.to_string()), b"").unwrap();
    let before = git_engine::list_discards(repo_path(&fixture)).unwrap();
    assert_eq!(before.unreadable_entries.len(), 1);
    crate::common::remove_worktree(repo_path(&fixture), &checkout, 1).unwrap();
    assert!(!Path::new(&checkout).exists());
    assert!(fixture.repo.find_reference(&old_ref).is_ok());
    let listing = git_engine::list_discards(repo_path(&fixture)).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.unreadable_entries.len(), 1);
    let restored =
        git_engine::restore_discard(repo_path(&fixture), &listing.entries[0].id).unwrap();
    assert_eq!(restored.status, shared_types::DiscardRestoreStatus::Applied);
    assert_eq!(std::fs::read_to_string(fixture.path.join(README_FILE)).unwrap(), "local change\n");
}

#[test]
fn a_squash_landed_worktree_branch_is_removable_and_its_commits_are_counted() {
    let fixture = build_fixture("remove-landed");
    let worktree_path = add_feature_worktree(&fixture);
    let linked = Repository::open(&worktree_path).unwrap();
    for (repo, message) in [(&linked, "work"), (&fixture.repo, "work (#7)")] {
        test_support::commit_path(repo, AHEAD_FILE, "ahead\n", message, &test_signature());
    }
    let preview = git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
    )
    .unwrap();
    assert_eq!((preview.discarded_commits.len(), preview.landed.len()), (1, 1));
    git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_err());
}
