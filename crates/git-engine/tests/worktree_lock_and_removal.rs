use std::{
    path::{Path, PathBuf},
    process,
};

use git2::{BranchType, Repository, RepositoryState, Signature, WorktreeLockStatus};
use shared_errors::{Error, NestedReason};
use shared_types::{
    CheckoutRequest, ConsequenceBlocker, DestructiveOperation, WorktreeLockRequest,
    WorktreeRemoveWithBranchRequest,
};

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
const REGULAR_FILE_MODE: i32 = 0o100_644;
const LOCK_REASON: &str = "held while the review sandbox is running";
const EXCESSIVE_LOCK_REASON_LENGTH: usize = 513;
const EXPECTED_PRIMARY_WORKTREE_COUNT: usize = 1;
const EXPECTED_WORKTREE_COUNT_AFTER_ADD: usize = 2;
const EXPECTED_DIRTY_STATUS_ENTRY_COUNT: usize = 2;
const EXPECTED_BLOCKER_COUNT: usize = 1;
const EXPECTED_DELETED_REF_COUNT: usize = 1;
const EXPECTED_REMOVED_WORKTREE_COUNT: usize = 1;
const MINIMUM_POPULATION: usize = 1;
const LOCKED_MISSING_WORKTREE_COUNT: usize = 1;

struct Fixture {
    path: PathBuf,
    repo: Repository,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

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

fn test_signature() -> Signature<'static> {
    Signature::now("Test Author", "author@example.test").expect("signature must be constructible")
}

fn build_fixture(name: &str) -> Fixture {
    let path = scratch_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");
    std::fs::write(path.join(README_FILE), "fixture\n").expect("fixture file must be writable");

    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new(README_FILE)).expect("fixture file must be stageable");
    index.write().expect("index must be writable");
    let tree_oid = index.write_tree().expect("tree must be writable from index");
    let tree = repo.find_tree(tree_oid).expect("written tree must be findable");
    let signature = test_signature();
    repo.commit(Some("HEAD"), &signature, &signature, "initial commit", &tree, &[])
        .expect("initial commit must succeed");
    drop(tree);
    drop(index);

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
    let workdir = repo.workdir().expect("linked worktree must have a workdir").to_path_buf();
    std::fs::write(workdir.join(AHEAD_FILE), "ahead\n").expect("ahead file must be writable");
    let mut index = repo.index().expect("linked index must be readable");
    index.add_path(Path::new(AHEAD_FILE)).expect("ahead file must be stageable");
    index.write().expect("linked index must be writable");
    let tree_oid = index.write_tree().expect("linked tree must be writable");
    let tree = repo.find_tree(tree_oid).expect("linked tree must be findable");
    let parent = repo
        .head()
        .expect("linked head must be readable")
        .peel_to_commit()
        .expect("linked head must peel to a commit");
    let signature = test_signature();
    repo.commit(Some("HEAD"), &signature, &signature, "ahead commit", &tree, &[&parent])
        .expect("ahead commit must succeed");
}

fn commit_on_main(fixture: &Fixture, file_name: &str, contents: &str) {
    std::fs::write(fixture.path.join(file_name), contents).expect("main file must be writable");
    let mut index = fixture.repo.index().expect("main index must be readable");
    index.add_path(Path::new(file_name)).expect("main file must be stageable");
    index.write().expect("main index must be writable");
    let tree_oid = index.write_tree().expect("main tree must be writable");
    let tree = fixture.repo.find_tree(tree_oid).expect("main tree must be findable");
    let parent = fixture
        .repo
        .head()
        .expect("main head must be readable")
        .peel_to_commit()
        .expect("main head must peel to a commit");
    let signature = test_signature();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "main advance commit", &tree, &[&parent])
        .expect("main advance commit must succeed");
}

fn commit_divergent_branch(
    repo: &Repository,
    base: &git2::Commit<'_>,
    branch_name: &str,
    file_name: &str,
    contents: &str,
) -> git2::Oid {
    let blob_oid = repo.blob(contents.as_bytes()).expect("divergent blob must be writable");
    let base_tree = base.tree().expect("base tree must be readable");
    let mut builder = repo.treebuilder(Some(&base_tree)).expect("tree builder must be creatable");
    builder
        .insert(file_name, blob_oid, REGULAR_FILE_MODE)
        .expect("divergent blob must be insertable");
    let tree_oid = builder.write().expect("divergent tree must be writable");
    let tree = repo.find_tree(tree_oid).expect("divergent tree must be findable");
    let signature = test_signature();
    let full_ref = format!("refs/heads/{branch_name}");
    repo.commit(Some(&full_ref), &signature, &signature, "divergent commit", &tree, &[base])
        .expect("divergent commit must succeed")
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
fn lock_reason_is_persisted_and_read_back() {
    let fixture = build_fixture("lock-reason");
    let worktree_path = add_feature_worktree(&fixture);

    let locked = git_engine::set_worktree_lock(
        repo_path(&fixture),
        &lock_request(&worktree_path, true, Some(LOCK_REASON)),
    )
    .expect("worktree must lock with a reason");
    assert!(locked.worktree.locked);

    let stored = stored_lock_reason(&fixture).expect("lock reason must be stored");
    assert_eq!(stored.trim(), LOCK_REASON, "stored lock reason must match the request");
    assert_eq!(locked.worktree.lock_reason.as_deref(), Some(stored.as_str()));

    let listed = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population(listed.len(), EXPECTED_WORKTREE_COUNT_AFTER_ADD, "listed worktrees");
    let linked = listed
        .iter()
        .find(|worktree| worktree.path == worktree_path)
        .expect("locked worktree must be listed");
    assert!(linked.locked);
    assert_eq!(linked.lock_reason.as_deref(), Some(stored.as_str()));
    assert_eq!(listed[0].lock_reason, None);
}

#[test]
fn lock_reason_over_the_length_cap_is_refused() {
    let fixture = build_fixture("lock-reason-cap");
    let worktree_path = add_feature_worktree(&fixture);
    let reason = "x".repeat(EXCESSIVE_LOCK_REASON_LENGTH);

    let err = git_engine::set_worktree_lock(
        repo_path(&fixture),
        &lock_request(&worktree_path, true, Some(&reason)),
    )
    .expect_err("an over-long lock reason must be refused");
    assert!(matches!(err, Error::WorktreeLockRefused { .. }), "unexpected error: {err}");
    assert!(stored_lock_reason(&fixture).is_none(), "a refused lock must not lock the worktree");
}

#[test]
fn locking_an_already_locked_worktree_is_refused() {
    let fixture = build_fixture("already-locked");
    let worktree_path = add_feature_worktree(&fixture);
    git_engine::set_worktree_lock(
        repo_path(&fixture),
        &lock_request(&worktree_path, true, Some(LOCK_REASON)),
    )
    .expect("worktree must lock");

    let err = git_engine::set_worktree_lock(
        repo_path(&fixture),
        &lock_request(&worktree_path, true, Some("a different reason")),
    )
    .expect_err("locking an already-locked worktree must be refused");
    assert!(matches!(err, Error::WorktreeLockRefused { .. }), "unexpected error: {err}");

    let stored = stored_lock_reason(&fixture).expect("original lock reason must survive");
    assert_eq!(stored.trim(), LOCK_REASON, "a refused lock must not overwrite the stored reason");
}

#[test]
fn unlocking_an_unlocked_worktree_is_refused() {
    let fixture = build_fixture("not-locked");
    let worktree_path = add_feature_worktree(&fixture);
    assert!(stored_lock_reason(&fixture).is_none(), "a fresh worktree must not be locked");

    let err = git_engine::set_worktree_lock(
        repo_path(&fixture),
        &lock_request(&worktree_path, false, None),
    )
    .expect_err("unlocking an unlocked worktree must be refused");
    assert!(matches!(err, Error::WorktreeLockRefused { .. }), "unexpected error: {err}");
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
fn remove_worktree_with_branch_refuses_a_path_outside_the_repository() {
    let fixture = build_fixture("remove-outside");
    add_feature_worktree(&fixture);
    let outside = build_scratch_directory("remove-outside-target");

    let err = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&path_string(&outside.path)),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("a path outside the repository must be refused");
    assert!(matches!(err, Error::Worktree { .. }), "unexpected error: {err}");
    assert!(outside.path.exists(), "the outside directory must be untouched");

    let worktrees = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population(
        worktrees.len(),
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
        "worktrees after refusal",
    );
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
fn consequence_preview_reports_dirty_paths_and_the_dirty_blocker() {
    let fixture = build_fixture("consequence-dirty");
    let worktree_path = add_feature_worktree(&fixture);
    let linked = PathBuf::from(&worktree_path);
    std::fs::write(linked.join(README_FILE), "changed\n").expect("tracked file must be writable");
    std::fs::write(linked.join(DIRTY_FILE), "untracked\n")
        .expect("untracked file must be writable");

    let consequence = git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
    )
    .expect("consequence must be computable");
    assert_population(
        consequence.discarded_paths.len(),
        EXPECTED_DIRTY_STATUS_ENTRY_COUNT,
        "discarded paths",
    );
    assert!(
        consequence.discarded_paths.iter().any(|path| path == README_FILE),
        "the modified tracked file must be named"
    );
    assert!(
        consequence.discarded_paths.iter().any(|path| path == DIRTY_FILE),
        "the untracked file must be named"
    );
    assert!(!consequence.truncated, "two dirty entries cannot reach the cap");
    assert_population(consequence.blockers.len(), EXPECTED_BLOCKER_COUNT, "dirty blockers");
    assert!(matches!(consequence.blockers[0], ConsequenceBlocker::DirtyWorktree));

    let err = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("removing a dirty worktree must be refused");
    assert!(matches!(err, Error::BranchMutationRefused { .. }), "unexpected error: {err}");
    assert_eq!(
        std::fs::read_to_string(linked.join(DIRTY_FILE)).expect("untracked file must survive"),
        "untracked\n"
    );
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
fn remove_worktree_with_branch_blocker_message_is_human_readable_not_debug_formatted() {
    let fixture = build_fixture("remove-locked-message");
    let worktree_path = add_feature_worktree(&fixture);
    git_engine::set_worktree_lock(
        repo_path(&fixture),
        &lock_request(&worktree_path, true, Some(LOCK_REASON)),
    )
    .expect("worktree must lock");

    let err = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("removing a locked worktree must be refused");
    let message = err.to_string();
    assert!(message.contains("locked"), "message must describe the blocker in words: {message}");
    assert!(
        !message.contains("WorktreeLocked"),
        "message must not leak the Debug-formatted enum variant name: {message}"
    );
    assert!(
        !message.contains('[') && !message.contains(']'),
        "message must not leak Debug-formatted Vec syntax: {message}"
    );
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

fn assert_feature_survives(fixture: &Fixture, worktree_path: &str, tip: git2::Oid) {
    let worktrees = git_engine::list_worktrees(repo_path(fixture)).unwrap();
    assert!(worktrees.len() >= EXPECTED_WORKTREE_COUNT_AFTER_ADD);
    assert!(worktrees.iter().any(|worktree| worktree.path == worktree_path));
    assert!(Path::new(worktree_path).exists());
    assert_eq!(feature_tip(fixture), tip);
}

#[test]
fn worktree_removal_accepts_a_remote_branch_from_a_lagging_linked_checkout() {
    let fixture = build_fixture("remove-remote-linked");
    let worktree_path = add_feature_worktree(&fixture);
    let lagging_path = add_lagging_worktree(&fixture);
    commit_ahead_of_main(&worktree_path);
    let tip = feature_tip(&fixture);
    fixture.repo.reference(REMOTE_BRANCH_REF, tip, false, "NGG-3019").unwrap();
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

#[test]
fn worktree_removal_refuses_when_neither_head_nor_a_remote_branch_contains_the_target() {
    let fixture = build_fixture("remove-uncontained-linked");
    let worktree_path = add_feature_worktree(&fixture);
    let lagging_path = add_lagging_worktree(&fixture);
    commit_ahead_of_main(&worktree_path);
    let tip = feature_tip(&fixture);

    let preview = git_engine::preview_worktree_removal_with_branch(
        &lagging_path,
        &removal_request(&worktree_path),
    )
    .unwrap();
    assert_population(preview.blockers.len(), EXPECTED_BLOCKER_COUNT, "unmerged blockers");
    assert!(matches!(&preview.blockers[0], ConsequenceBlocker::BranchUnmerged { .. }));
    git_engine::remove_worktree_with_branch(
        &lagging_path,
        &removal_request(&worktree_path),
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("an uncontained branch must preserve the worktree");
    assert_feature_survives(&fixture, &worktree_path, tip);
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
const DETACHED_WORKTREE: &str = "detached-worktree";
const DETACHED_BRANCH: &str = "detached-branch";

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
    git_engine::remove_worktree(repo_path(&fixture), &path, 0)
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
    git_engine::remove_worktree(repo_path(&fixture), &first, 0)
        .expect("clean pushed absorbed submodule must not block removal");
    assert!(!Path::new(&first).exists());
    assert!(!first_admin.exists());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_err());

    let second = add_worktree_with_absorbed_submodule(&fixture, SECOND_WORKTREE, SECOND_BRANCH);
    let module = Path::new(&second).join(SUBMODULE_PATH);
    git(&module, &["commit", "--allow-empty", "-m", "unpushed"]);
    git(&module, &["branch", LOCAL_ONLY_BRANCH]);
    git(&module, &["checkout", "--detach", "HEAD~1"]);
    let error = git_engine::remove_worktree(repo_path(&fixture), &second, 0)
        .expect_err("an unpushed submodule commit must prevent removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert!(module.join(README_FILE).is_file());
    assert!(fixture.repo.find_worktree(SECOND_WORKTREE).is_ok());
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
    git_engine::remove_worktree(repo_path(&fixture), &first, 0)
        .expect("a fetched release tag the main module also holds must not block removal");
    assert!(!Path::new(&first).exists());

    let second = add_worktree_with_absorbed_submodule(&fixture, SECOND_WORKTREE, SECOND_BRANCH);
    let module = Path::new(&second).join(SUBMODULE_PATH);
    git(&module, &["commit", "--allow-empty", "-m", "unpushed"]);
    git(&module, &["tag", "local-work"]);
    git(&module, &["checkout", "--detach", "HEAD~1"]);
    let error = git_engine::remove_worktree(repo_path(&fixture), &second, 0)
        .expect_err("a local tag holding unpushed work must prevent removal");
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
        let error = git_engine::remove_worktree(repo_path(&fixture), &path, 0)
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
    let error = git_engine::remove_worktree(repo_path(&fixture), &path, 0)
        .expect_err("a remote inside the removed directories is no proof");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("unpushed commits")));
    assert!(module.join(README_FILE).is_file());
}

#[test]
fn preview_reports_blocker_for_unpushed_detached_submodule_head() {
    let (fixture, _origin) = fixture_with_submodule("absorbed-submodule-preview");
    let path = add_worktree_with_absorbed_submodule(&fixture, DETACHED_WORKTREE, DETACHED_BRANCH);
    let module = Path::new(&path).join(SUBMODULE_PATH);
    git(&module, &["checkout", "--detach"]);
    git(&module, &["commit", "--allow-empty", "-m", "unpushed"]);
    git(Path::new(&path), &["add", SUBMODULE_PATH]);
    git(Path::new(&path), &["commit", "-m", "bump module"]);
    let request = WorktreeRemoveWithBranchRequest {
        worktree_path: path.clone(),
        branch_name: DETACHED_BRANCH.to_string(),
    };

    let preview = git_engine::preview_worktree_removal_with_branch(repo_path(&fixture), &request)
        .expect("a refused submodule state must preview as a blocker");
    assert!(
        preview
            .blockers
            .iter()
            .any(|blocker| matches!(blocker, ConsequenceBlocker::NestedRepository { .. }))
    );
    let error = git_engine::remove_worktree(repo_path(&fixture), &path, 0)
        .expect_err("an unpushed detached submodule head must prevent removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository") && detail.contains(&path)));
    assert!(module.join(README_FILE).is_file());
}

fn commit_all(repo: &Repository, message: &str) -> git2::Oid {
    let mut index = repo.index().expect("index must be readable");
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).expect("files must stage");
    index.write().expect("index must write");
    let tree = repo.find_tree(index.write_tree().expect("tree must write")).expect("tree");
    let signature = test_signature();
    let parents: Vec<git2::Commit<'_>> =
        repo.head().ok().and_then(|head| head.peel_to_commit().ok()).into_iter().collect();
    let parent_refs: Vec<&git2::Commit<'_>> = parents.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &parent_refs)
        .expect("commit must succeed")
}

fn git2_fixture_with_pinned_submodule(name: &str) -> (Fixture, ScratchDirectory) {
    let fixture = build_fixture(name);
    let origin = build_scratch_directory(&format!("{name}-{SUBMODULE_ORIGIN}"));
    let origin_repo = Repository::init(&origin.path).expect("origin must init");
    std::fs::write(origin.path.join(README_FILE), "module\n").expect("origin file must write");
    commit_all(&origin_repo, "module");
    let mut submodule = fixture
        .repo
        .submodule(&path_string(&origin.path), Path::new(SUBMODULE_PATH), true)
        .expect("submodule must register");
    submodule.clone(None).expect("submodule must clone");
    submodule.add_finalize().expect("submodule must finalize");
    drop(submodule);
    commit_all(&fixture.repo, "add module");
    (fixture, origin)
}

fn initialise_submodule_in_worktree(path: &str) -> PathBuf {
    let linked = Repository::open(path).expect("linked worktree must open");
    let mut submodule = linked.find_submodule(SUBMODULE_PATH).expect("submodule must be listed");
    submodule.init(false).expect("submodule must init");
    submodule.update(true, None).expect("submodule must update");
    Path::new(path).join(SUBMODULE_PATH)
}

#[test]
fn remove_worktree_allows_initialised_submodule_at_pinned_commit_and_refuses_extra_commit() {
    let (fixture, _origin) = git2_fixture_with_pinned_submodule("pinned-submodule-removal");

    let pinned =
        add_worktree_with_absorbed_submodule_git2(&fixture, FEATURE_WORKTREE_NAME, FEATURE_BRANCH);
    let pinned_module = initialise_submodule_in_worktree(&pinned);
    assert!(pinned_module.join(README_FILE).is_file(), "submodule must be populated");
    git_engine::remove_worktree(repo_path(&fixture), &pinned, 0)
        .expect("a submodule at the pinned commit must not block removal");
    assert!(!Path::new(&pinned).exists());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_err());

    let diverged =
        add_worktree_with_absorbed_submodule_git2(&fixture, SECOND_WORKTREE, SECOND_BRANCH);
    let diverged_module = initialise_submodule_in_worktree(&diverged);
    let module_repo = Repository::open(&diverged_module).expect("submodule must open");
    commit_all(&module_repo, "local only");
    let error = git_engine::remove_worktree(repo_path(&fixture), &diverged, 0)
        .expect_err("a submodule with a local commit must prevent removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert!(diverged_module.join(README_FILE).is_file());
    assert!(fixture.repo.find_worktree(SECOND_WORKTREE).is_ok());
}

#[test]
fn remove_worktree_refuses_submodule_at_pinned_commit_without_remote_tracking_refs() {
    let (fixture, _origin) = git2_fixture_with_pinned_submodule("pinned-submodule-no-remote");
    let worktree =
        add_worktree_with_absorbed_submodule_git2(&fixture, FEATURE_WORKTREE_NAME, FEATURE_BRANCH);
    let module = initialise_submodule_in_worktree(&worktree);
    let module_repo = Repository::open(&module).expect("submodule must open");
    let remote_refs: Vec<String> = module_repo
        .references_glob("refs/remotes/*")
        .expect("remote refs must list")
        .map(|reference| {
            reference.expect("reference must read").name().expect("utf8 name").to_owned()
        })
        .collect();
    let population = remote_refs.len();
    assert!(population >= 1, "submodule clone must carry remote-tracking refs");
    for name in &remote_refs {
        module_repo.find_reference(name).expect("reference").delete().expect("reference deletes");
    }
    let error = git_engine::remove_worktree(repo_path(&fixture), &worktree, 0)
        .expect_err("a pinned commit without remote proof must prevent removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert!(module.join(README_FILE).is_file());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
}

fn add_worktree_with_absorbed_submodule_git2(
    fixture: &Fixture,
    name: &str,
    branch: &str,
) -> String {
    git_engine::add_worktree(
        repo_path(fixture),
        name,
        name,
        branch,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created")
    .worktree
    .path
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
    let error = git_engine::remove_worktree(repo_path(fixture), path, 0)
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
    git_engine::remove_worktree(repo_path(&fixture), &path, 0)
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
    let error = git_engine::remove_worktree(repo_path(&fixture), &path, 0)
        .expect_err("a core.worktree outside the checkout must prevent removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains(&NestedReason::WorkdirMismatch.to_string())));
    assert!(gitdir.join("HEAD").is_file());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
}
