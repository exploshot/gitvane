use git2::{BranchType, ErrorCode, Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::BranchFastForwardRequest;
use std::{path::Path, process::Command};

#[path = "../src/branch_fast_forward_tip.rs"]
mod branch_fast_forward_tip;

const BRANCH: &str = "topic";
const TARGET: &str = "base";
const AUTHOR: &str = "Fixture";
const EMAIL: &str = "fixture@example.invalid";
const FILE: &str = "file";
const ADVANCED_MESSAGE: &str = "advanced";
const REFLOG_MESSAGE: &str = "gitvane: fast-forward branch";
const CORRUPT_HEAD: &str = "not a symbolic ref or object ID";
const BRANCH_REF: &str = "refs/heads/topic";
const LINKED_WORKTREE: &str = "linked";
const WORKTREE_ADMIN_DIR: &str = "worktrees";
const HEAD_FILE: &str = "HEAD";
const UNKNOWN_HEAD_DETAIL: &str = "HEAD cannot be determined";
const CONCURRENT_MOVE_MESSAGE: &str = "concurrent move";
const UNBORN_HEAD_REF: &str = "refs/heads/unborn";
const SCAN_FAILURE_DETAIL: &str = "worktree scan failed";
const DIRTY_CONTENT: &str = "uncommitted";
const BLOCKED_ADMIN_ROOT: &str = "not a directory";

fn fixture() -> (tempfile::TempDir, Repository, Oid, Oid) {
    let root = tempfile::tempdir().unwrap();
    let repo = Repository::init(root.path()).unwrap();
    let seed = commit(&repo, None, "seed");
    repo.branch(BRANCH, &repo.find_commit(seed).unwrap(), false).unwrap();
    let advanced = commit(&repo, Some(seed), ADVANCED_MESSAGE);
    repo.branch(TARGET, &repo.find_commit(advanced).unwrap(), false).unwrap();
    (root, repo, seed, advanced)
}

fn commit(repo: &Repository, parent: Option<Oid>, message: &str) -> Oid {
    std::fs::write(repo.workdir().unwrap().join(FILE), message).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(FILE)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = parent.map(|oid| repo.find_commit(oid).unwrap());
    repo.commit(
        if parent.is_none() { Some("HEAD") } else { None },
        &signature,
        &signature,
        message,
        &tree,
        &parent.iter().collect::<Vec<_>>(),
    )
    .unwrap()
}

fn request(target: Option<&str>, expected: Option<Oid>) -> BranchFastForwardRequest {
    BranchFastForwardRequest {
        branch_name: BRANCH.to_owned(),
        target: target.map(str::to_owned),
        expected_tip_oid: expected.map(|oid| oid.to_string()),
    }
}

fn tip(repo: &Repository) -> Oid {
    repo.find_branch(BRANCH, BranchType::Local).unwrap().get().target().unwrap()
}

#[test]
fn fast_forward_to_configured_upstream_writes_reflog() {
    let (root, repo, seed, advanced) = fixture();
    repo.find_branch(BRANCH, BranchType::Local).unwrap().set_upstream(Some(TARGET)).unwrap();
    let outcome =
        git_engine::fast_forward_branch(root.path().to_str().unwrap(), &request(None, None))
            .unwrap();
    assert_eq!(outcome.previous_oid, seed.to_string());
    assert_eq!(outcome.target_oid, advanced.to_string());
    assert!(!outcome.up_to_date);
    assert_eq!(tip(&repo), advanced);
    let reflog = repo.reflog("refs/heads/topic").unwrap();
    let entry = reflog.get(0).unwrap();
    assert_eq!(entry.message().unwrap(), Some(REFLOG_MESSAGE));
}

#[test]
fn fast_forward_to_explicit_target() {
    let (root, repo, _, advanced) = fixture();
    let outcome = git_engine::fast_forward_branch(
        root.path().to_str().unwrap(),
        &request(Some(TARGET), None),
    )
    .unwrap();
    assert_eq!(outcome.target_oid, advanced.to_string());
    assert_eq!(tip(&repo), advanced);
}

#[test]
fn equal_tip_is_up_to_date() {
    let (root, repo, seed, _) = fixture();
    let outcome = git_engine::fast_forward_branch(
        root.path().to_str().unwrap(),
        &request(Some(&seed.to_string()), None),
    )
    .unwrap();
    assert!(outcome.up_to_date);
    assert_eq!(tip(&repo), seed);
}

#[test]
fn divergent_target_is_refused() {
    let (root, repo, seed, advanced) = fixture();
    let divergent = commit(&repo, Some(seed), "divergent");
    repo.reference("refs/heads/topic", advanced, true, "fixture").unwrap();
    let error = git_engine::fast_forward_branch(
        root.path().to_str().unwrap(),
        &request(Some(&divergent.to_string()), None),
    )
    .unwrap_err();
    assert!(matches!(error, Error::BranchFastForwardRefused { .. }));
    assert_eq!(tip(&repo), advanced);
}

#[test]
fn checked_out_main_worktree_is_refused_with_path() {
    let (root, repo, _, _) = fixture();
    repo.set_head("refs/heads/topic").unwrap();
    let error = git_engine::fast_forward_branch(
        root.path().to_str().unwrap(),
        &request(Some(TARGET), None),
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::BranchFastForwardRefused { detail, .. } if detail.contains(root.path().to_str().unwrap()))
    );
}

#[test]
fn checked_out_clean_linked_worktree_is_fast_forwarded_in_place() {
    let (root, repo, _, advanced) = fixture();
    let linked = root.path().join(LINKED_WORKTREE);
    let output = Command::new("git")
        .args(["worktree", "add"])
        .arg(&linked)
        .arg(BRANCH)
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    git_engine::fast_forward_branch(root.path().to_str().unwrap(), &request(Some(TARGET), None))
        .unwrap();
    assert_eq!(tip(&repo), advanced);
    assert_eq!(std::fs::read_to_string(linked.join(FILE)).unwrap(), ADVANCED_MESSAGE);
}

#[test]
fn checked_out_dirty_linked_worktree_is_refused_with_path() {
    let (root, repo, seed, _) = fixture();
    let linked = root.path().join(LINKED_WORKTREE);
    let output = Command::new("git")
        .args(["worktree", "add"])
        .arg(&linked)
        .arg(BRANCH)
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    std::fs::write(linked.join(FILE), DIRTY_CONTENT).unwrap();
    let error = git_engine::fast_forward_branch(
        root.path().to_str().unwrap(),
        &request(Some(TARGET), None),
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::BranchFastForwardRefused { detail, .. } if detail.contains(linked.to_str().unwrap()))
    );
    assert_eq!(tip(&repo), seed);
}

#[test]
fn corrupt_linked_worktree_head_is_refused_with_path() {
    let (root, repo, seed, _) = fixture();
    let linked = root.path().join(LINKED_WORKTREE);
    let output = Command::new("git")
        .args(["worktree", "add"])
        .arg(&linked)
        .arg(BRANCH)
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let head = repo.commondir().join(WORKTREE_ADMIN_DIR).join(LINKED_WORKTREE).join(HEAD_FILE);
    std::fs::write(head, CORRUPT_HEAD).unwrap();
    let error = git_engine::fast_forward_branch(
        root.path().to_str().unwrap(),
        &request(Some(TARGET), None),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::BranchFastForwardRefused { detail, .. }
            if detail.contains(linked.to_str().unwrap())
                && detail.contains(UNKNOWN_HEAD_DETAIL)
    ));
    assert_eq!(tip(&repo), seed);
}

fn add_linked_worktree(root: &Path, branch: &str) -> std::path::PathBuf {
    let linked = root.join(LINKED_WORKTREE);
    let output = Command::new("git")
        .args(["worktree", "add"])
        .arg(&linked)
        .arg(branch)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    linked
}

#[test]
fn unavailable_registration_holding_another_branch_does_not_block_and_is_reported() {
    let (root, repo, _, advanced) = fixture();
    let linked = add_linked_worktree(root.path(), TARGET);
    std::fs::remove_dir_all(&linked).unwrap();
    let worktrees = git_engine::list_worktrees(root.path().to_str().unwrap()).unwrap();
    let unavailable: Vec<_> =
        worktrees.iter().filter(|worktree| worktree.unavailable_reason.is_some()).collect();
    assert_eq!(unavailable.len(), 1);
    assert_eq!(unavailable[0].path, linked.to_str().unwrap());
    assert_eq!(unavailable[0].branch_name.as_deref(), Some(TARGET));
    assert!(unavailable[0].prunable);
    let outcome = git_engine::fast_forward_branch(
        root.path().to_str().unwrap(),
        &request(Some(TARGET), None),
    )
    .unwrap();
    assert_eq!(outcome.unreadable_worktrees, vec![linked.to_str().unwrap().to_owned()]);
    assert_eq!(tip(&repo), advanced);
}

#[test]
fn unavailable_registration_holding_the_target_branch_is_refused() {
    let (root, repo, seed, _) = fixture();
    let linked = add_linked_worktree(root.path(), BRANCH);
    std::fs::remove_dir_all(&linked).unwrap();
    let worktrees = git_engine::list_worktrees(root.path().to_str().unwrap()).unwrap();
    assert!(worktrees.iter().any(|worktree| {
        worktree.path == linked.to_str().unwrap()
            && worktree.branch_name.as_deref() == Some(BRANCH)
            && worktree.unavailable_reason.is_some()
    }));
    let error = git_engine::fast_forward_branch(
        root.path().to_str().unwrap(),
        &request(Some(TARGET), None),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::BranchFastForwardRefused { branch_name, detail }
            if branch_name == BRANCH && detail.contains(linked.to_str().unwrap())
    ));
    assert_eq!(tip(&repo), seed);
}

#[test]
fn worktree_scan_failure_is_refused_with_cause() {
    let (root, repo, seed, _) = fixture();
    std::fs::write(repo.commondir().join(WORKTREE_ADMIN_DIR), BLOCKED_ADMIN_ROOT).unwrap();
    let scan_error = git_engine::list_worktrees(root.path().to_str().unwrap()).unwrap_err();
    let error = git_engine::fast_forward_branch(
        root.path().to_str().unwrap(),
        &request(Some(TARGET), None),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::BranchFastForwardRefused { branch_name, detail }
            if branch_name == BRANCH
                && detail.contains(SCAN_FAILURE_DETAIL)
                && detail.contains(&scan_error.to_string())
    ));
    assert_eq!(tip(&repo), seed);
}

#[test]
fn unborn_main_head_on_other_branch_allows_fast_forward() {
    let (root, repo, seed, advanced) = fixture();
    repo.set_head(UNBORN_HEAD_REF).unwrap();
    assert_eq!(repo.find_reference(UNBORN_HEAD_REF).err().unwrap().code(), ErrorCode::NotFound);
    let worktrees = git_engine::list_worktrees(root.path().to_str().unwrap()).unwrap();
    assert_eq!(worktrees.len(), 1);
    assert!(worktrees[0].branch_name.is_none());
    assert!(worktrees[0].head_oid.is_none());
    assert!(worktrees[0].unavailable_reason.is_none());
    let outcome = git_engine::fast_forward_branch(
        root.path().to_str().unwrap(),
        &request(Some(TARGET), None),
    )
    .unwrap();
    assert_eq!(outcome.previous_oid, seed.to_string());
    assert_eq!(outcome.target_oid, advanced.to_string());
    assert_eq!(tip(&repo), advanced);
}

#[test]
fn moved_ref_is_refused_by_up_to_date_confirmation() {
    let (_root, repo, seed, advanced) = fixture();
    repo.reference(BRANCH_REF, advanced, true, CONCURRENT_MOVE_MESSAGE).unwrap();
    let error =
        branch_fast_forward_tip::confirm_up_to_date(&repo, BRANCH_REF, BRANCH, seed).unwrap_err();
    assert!(matches!(
        error,
        Error::BranchFastForwardRefused { branch_name, detail }
            if branch_name == BRANCH && detail.contains("moved")
    ));
    assert_eq!(tip(&repo), advanced);
}

#[test]
fn missing_upstream_without_target_is_refused() {
    let (root, _, _, _) = fixture();
    let error =
        git_engine::fast_forward_branch(root.path().to_str().unwrap(), &request(None, None))
            .unwrap_err();
    assert!(
        matches!(error, Error::BranchFastForwardRefused { detail, .. } if detail.contains("no upstream"))
    );
}

#[test]
fn concurrent_move_is_refused_without_overwrite() {
    let (root, repo, seed, advanced) = fixture();
    repo.reference(BRANCH_REF, advanced, true, CONCURRENT_MOVE_MESSAGE).unwrap();
    let error = git_engine::fast_forward_branch(
        root.path().to_str().unwrap(),
        &request(Some(TARGET), Some(seed)),
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::BranchFastForwardRefused { detail, .. } if detail.contains("moved"))
    );
    assert_eq!(tip(&repo), advanced);
}
