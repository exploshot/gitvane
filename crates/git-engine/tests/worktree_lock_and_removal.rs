use std::{
    path::{Path, PathBuf},
    process,
};

use git2::{BranchType, Repository, RepositoryState, Signature, WorktreeLockStatus};
use shared_errors::Error;
use shared_types::{
    CheckoutRequest, ConsequenceBlocker, DestructiveOperation, WorktreeLockRequest,
    WorktreeRemoveWithBranchRequest,
};

const FEATURE_BRANCH: &str = "feature";
const INTEGRATION_BASE_CONFIG: &str = "gitvane.integrationBase";
const PHASE4_BRANCH: &str = "phase4";
const CONFIGURED_BASE_BRANCH: &str = "integrated";
const MISSING_BASE_BRANCH: &str = "missing-integration-base";
const BASE_ALIAS_REF: &str = "refs/heads/integration-alias";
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

fn build_integrated_fixture(name: &str) -> Fixture {
    let fixture = build_fixture(name);
    let head = fixture.repo.head().expect("integration branch must resolve");
    fixture
        .repo
        .config()
        .expect("repository config must load")
        .set_str(INTEGRATION_BASE_CONFIG, head.name().expect("integration branch must be named"))
        .expect("integration base must be configured");
    drop(head);
    fixture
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
    let fixture = build_integrated_fixture("remove-with-branch");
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
    let fixture = build_integrated_fixture("remove-current");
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
    )
    .expect_err("removing the current worktree must be refused");
    assert!(
        matches!(err, Error::Worktree { operation: "remove_worktree_with_branch", .. }),
        "unexpected error: {err}"
    );
    assert!(Path::new(&worktree_path).exists(), "the worktree must survive a refusal");
    assert!(
        fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_ok(),
        "the branch must survive a refusal"
    );
}

#[test]
fn remove_worktree_with_branch_refuses_a_locked_worktree() {
    let fixture = build_integrated_fixture("remove-locked");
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
    )
    .expect_err("removing a locked worktree must be refused");
    assert!(
        matches!(err, Error::Worktree { operation: "remove_worktree_with_branch", .. }),
        "unexpected error: {err}"
    );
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
    assert!(!state.is_current);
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
    let fixture = build_integrated_fixture("remove-unmerged");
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
                && checked_ref == fixture.repo.head().unwrap().name().unwrap()
    ));

    let err = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
    )
    .expect_err("removing an unmerged branch must be refused");
    assert!(
        matches!(err, Error::Worktree { operation: "remove_worktree_with_branch", .. }),
        "unexpected error: {err}"
    );
    assert!(Path::new(&worktree_path).exists(), "the worktree must survive a refusal");
    assert!(
        fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_ok(),
        "the branch must survive a refusal"
    );
}

#[test]
fn worktree_removal_uses_configured_base_before_phase4_head_and_upstream() {
    let fixture = build_fixture("remove-upstream-merged");
    let worktree_path = add_feature_worktree(&fixture);
    commit_ahead_of_main(&worktree_path);
    let tip = fixture
        .repo
        .find_branch(FEATURE_BRANCH, BranchType::Local)
        .unwrap()
        .get()
        .target()
        .unwrap();
    let main_tip = fixture.repo.head().unwrap().target().unwrap();
    assert_ne!(main_tip, tip);
    let commit = fixture.repo.find_commit(tip).unwrap();
    fixture.repo.branch(CONFIGURED_BASE_BRANCH, &commit, false).unwrap();
    let stale = fixture.repo.find_commit(main_tip).unwrap();
    fixture.repo.branch(PHASE4_BRANCH, &stale, false).unwrap();
    fixture
        .repo
        .config()
        .unwrap()
        .set_str(INTEGRATION_BASE_CONFIG, CONFIGURED_BASE_BRANCH)
        .unwrap();
    fixture
        .repo
        .find_branch(FEATURE_BRANCH, BranchType::Local)
        .unwrap()
        .set_upstream(Some(PHASE4_BRANCH))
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
    )
    .unwrap();
    assert!(!Path::new(&worktree_path).exists());
    assert!(fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_err());
}

#[test]
fn remove_worktree_with_branch_refuses_a_path_outside_the_repository() {
    let fixture = build_integrated_fixture("remove-outside");
    add_feature_worktree(&fixture);
    let outside = build_scratch_directory("remove-outside-target");

    let err = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&path_string(&outside.path)),
        0,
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
    let fixture = build_integrated_fixture("consequence-clean");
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
    let fixture = build_integrated_fixture("consequence-dirty");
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
    )
    .expect_err("removing a dirty worktree must be refused");
    assert!(
        matches!(err, Error::Worktree { operation: "remove_worktree_with_branch", .. }),
        "unexpected error: {err}"
    );
    assert_eq!(
        std::fs::read_to_string(linked.join(DIRTY_FILE)).expect("untracked file must survive"),
        "untracked\n"
    );
}

#[test]
fn remove_worktree_with_branch_reports_partial_success_when_branch_delete_fails() {
    let fixture = build_integrated_fixture("remove-partial");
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
    let fixture = build_integrated_fixture("remove-locked-message");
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
    let fixture = build_integrated_fixture("remove-with-branch-forced");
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
    );
    assert!(refused.is_err(), "an unforced removal must still be blocked");

    let removed = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        2,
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
fn worktree_removal_uses_phase4_from_a_lagging_linked_checkout() {
    let fixture = build_fixture("remove-phase4-linked");
    let worktree_path = add_feature_worktree(&fixture);
    let lagging_path = add_lagging_worktree(&fixture);
    commit_ahead_of_main(&worktree_path);
    let tip = feature_tip(&fixture);
    let commit = fixture.repo.find_commit(tip).unwrap();
    fixture.repo.branch(PHASE4_BRANCH, &commit, false).unwrap();
    let lagging = Repository::open(&lagging_path).unwrap();
    assert_ne!(lagging.head().unwrap().target(), Some(tip));

    let preview = git_engine::preview_worktree_removal_with_branch(
        &lagging_path,
        &removal_request(&worktree_path),
    )
    .unwrap();
    assert!(preview.removed_worktree_paths.len() >= MINIMUM_POPULATION);
    assert!(preview.blockers.is_empty());
    git_engine::remove_worktree_with_branch(&lagging_path, &removal_request(&worktree_path), 0)
        .unwrap();

    assert!(!Path::new(&worktree_path).exists());
    assert!(fixture.repo.find_branch(FEATURE_BRANCH, BranchType::Local).is_err());
    assert_eq!(
        fixture.repo.find_branch(PHASE4_BRANCH, BranchType::Local).unwrap().get().target(),
        Some(tip)
    );
    assert!(Path::new(&lagging_path).exists());
}

#[test]
fn worktree_removal_refuses_an_unspecified_base_when_primary_head_contains_the_target() {
    let fixture = build_fixture("remove-unspecified-base-linked");
    let worktree_path = add_feature_worktree(&fixture);
    let lagging_path = add_lagging_worktree(&fixture);
    let integration_tip = fixture.repo.head().unwrap().target().unwrap();
    let integration_commit = fixture.repo.find_commit(integration_tip).unwrap();
    fixture.repo.branch(CONFIGURED_BASE_BRANCH, &integration_commit, false).unwrap();
    commit_ahead_of_main(&worktree_path);
    let tip = feature_tip(&fixture);
    fixture.repo.head().unwrap().set_target(tip, "NGG-2136").unwrap();
    fixture.repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
    assert_ne!(integration_tip, tip);
    assert!(!fixture.repo.graph_descendant_of(integration_tip, tip).unwrap());
    assert_eq!(fixture.repo.head().unwrap().target(), Some(tip));
    assert_eq!(
        fixture
            .repo
            .find_branch(PHASE4_BRANCH, BranchType::Local)
            .err()
            .expect("phase4 is absent")
            .code(),
        git2::ErrorCode::NotFound
    );
    assert_eq!(
        fixture.repo.config().unwrap().get_string(INTEGRATION_BASE_CONFIG).unwrap_err().code(),
        git2::ErrorCode::NotFound
    );

    let preview_error = git_engine::preview_worktree_removal_with_branch(
        &lagging_path,
        &removal_request(&worktree_path),
    )
    .expect_err("an arbitrary primary HEAD cannot establish integration");
    assert!(matches!(
        preview_error,
        Error::Worktree { detail, .. } if detail.contains(INTEGRATION_BASE_CONFIG)
    ));
    assert_feature_survives(&fixture, &worktree_path, tip);
    let removal_error =
        git_engine::remove_worktree_with_branch(&lagging_path, &removal_request(&worktree_path), 0)
            .expect_err("an unspecified integration base must preserve the worktree and branch");
    assert!(matches!(
        removal_error,
        Error::Worktree { detail, .. } if detail.contains(INTEGRATION_BASE_CONFIG)
    ));
    assert_feature_survives(&fixture, &worktree_path, tip);
    assert_eq!(fixture.repo.head().unwrap().target(), Some(tip));
    assert_eq!(
        fixture.repo.find_branch(CONFIGURED_BASE_BRANCH, BranchType::Local).unwrap().get().target(),
        Some(integration_tip)
    );
    assert!(Path::new(&lagging_path).exists());
}

#[test]
fn worktree_removal_does_not_treat_tracking_upstream_as_integration_base() {
    let fixture = build_integrated_fixture("remove-upstream-is-not-base");
    let worktree_path = add_feature_worktree(&fixture);
    commit_ahead_of_main(&worktree_path);
    let tip = feature_tip(&fixture);
    let commit = fixture.repo.find_commit(tip).unwrap();
    fixture.repo.branch(CONFIGURED_BASE_BRANCH, &commit, false).unwrap();
    fixture
        .repo
        .find_branch(FEATURE_BRANCH, BranchType::Local)
        .unwrap()
        .set_upstream(Some(CONFIGURED_BASE_BRANCH))
        .unwrap();

    let preview = git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
    )
    .unwrap();
    assert!(preview.blockers.len() >= MINIMUM_POPULATION);
    assert!(matches!(
        &preview.blockers[0],
        ConsequenceBlocker::BranchUnmerged { checked_ref, .. }
            if checked_ref == fixture.repo.head().unwrap().name().unwrap()
    ));
    git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
    )
    .expect_err("a branch existing upstream is not necessarily integrated");
    assert_feature_survives(&fixture, &worktree_path, tip);
}

#[test]
fn worktree_removal_refuses_missing_configured_base_without_fallback() {
    let fixture = build_fixture("remove-missing-configured-base");
    let worktree_path = add_feature_worktree(&fixture);
    let tip = feature_tip(&fixture);
    let commit = fixture.repo.find_commit(tip).unwrap();
    fixture.repo.branch(PHASE4_BRANCH, &commit, false).unwrap();
    fixture.repo.config().unwrap().set_str(INTEGRATION_BASE_CONFIG, MISSING_BASE_BRANCH).unwrap();

    git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
    )
    .expect_err("an explicit missing base must not fall back to phase4");
    git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
    )
    .expect_err("an explicit missing base must preserve the worktree");
    assert_feature_survives(&fixture, &worktree_path, tip);
}

#[test]
fn worktree_removal_refuses_a_symbolic_alias_to_the_removed_branch() {
    let fixture = build_fixture("remove-base-is-candidate-alias");
    let worktree_path = add_feature_worktree(&fixture);
    let tip = feature_tip(&fixture);
    fixture
        .repo
        .reference_symbolic(
            BASE_ALIAS_REF,
            &format!("refs/heads/{FEATURE_BRANCH}"),
            false,
            "NGG-2136",
        )
        .unwrap();
    fixture.repo.config().unwrap().set_str(INTEGRATION_BASE_CONFIG, BASE_ALIAS_REF).unwrap();

    let preview_error = git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
    )
    .expect_err("the resolved integration base cannot be removed");
    assert!(matches!(preview_error, Error::BranchMutationRefused { .. }));
    let remove_error = git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
    )
    .expect_err("a self-referential base must not cause partial removal");
    assert!(matches!(remove_error, Error::BranchMutationRefused { .. }));
    assert_feature_survives(&fixture, &worktree_path, tip);
}

#[test]
fn worktree_removal_refuses_detached_primary_head_without_configured_base() {
    let fixture = build_fixture("remove-detached-primary-base");
    let worktree_path = add_feature_worktree(&fixture);
    let lagging_path = add_lagging_worktree(&fixture);
    let tip = feature_tip(&fixture);
    fixture.repo.set_head_detached(tip).unwrap();

    git_engine::remove_worktree_with_branch(&lagging_path, &removal_request(&worktree_path), 0)
        .expect_err("a caller branch cannot replace a detached primary integration base");
    assert_feature_survives(&fixture, &worktree_path, tip);
}

#[test]
fn worktree_removal_refuses_a_locked_integration_base_before_removing_checkout() {
    let fixture = build_fixture("remove-locked-base");
    let worktree_path = add_feature_worktree(&fixture);
    let tip = feature_tip(&fixture);
    let commit = fixture.repo.find_commit(tip).unwrap();
    fixture.repo.branch(PHASE4_BRANCH, &commit, false).unwrap();
    let mut base_lock = fixture.repo.transaction().unwrap();
    base_lock.lock_ref(&format!("refs/heads/{PHASE4_BRANCH}")).unwrap();

    git_engine::remove_worktree_with_branch(
        repo_path(&fixture),
        &removal_request(&worktree_path),
        0,
    )
    .expect_err("a moving integration base must block before removing the checkout");
    assert_feature_survives(&fixture, &worktree_path, tip);
}

#[test]
fn worktree_removal_refuses_configured_head_from_a_linked_checkout() {
    let fixture = build_fixture("remove-configured-caller-head");
    let worktree_path = add_feature_worktree(&fixture);
    let lagging_path = add_lagging_worktree(&fixture);
    let tip = feature_tip(&fixture);
    fixture.repo.config().unwrap().set_str(INTEGRATION_BASE_CONFIG, "HEAD").unwrap();

    git_engine::remove_worktree_with_branch(&lagging_path, &removal_request(&worktree_path), 0)
        .expect_err("configuration must identify a named base rather than the caller HEAD");
    assert_feature_survives(&fixture, &worktree_path, tip);
}
