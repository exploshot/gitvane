use git2::{BranchType, Repository};
use shared_errors::Error;
use test_support::{commit_path, signature};

use super::{STALE_BRANCH, remove_checked_branch};
use crate::GitEnvironmentPolicy;

#[test]
fn a_branch_that_moves_after_the_merge_check_is_not_deleted() {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let author = signature("Branch delete", "branch@example.test");
    let merged = commit_path(&repository, "file", "merged", "merged", &author);
    let unmerged = commit_path(&repository, "file", "unmerged", "unmerged", &author);
    repository.branch("topic", &repository.find_commit(merged).unwrap(), false).unwrap();
    let checked = repository.find_branch("topic", BranchType::Local).unwrap();
    repository.reference("refs/heads/topic", unmerged, true, "concurrent commit").unwrap();

    let refused =
        remove_checked_branch(&repository, &checked, "topic", GitEnvironmentPolicy::ScrubInherited);

    assert!(matches!(
        refused,
        Err(Error::BranchMutationRefused { detail, .. }) if detail == STALE_BRANCH
    ));
    assert_eq!(repository.refname_to_id("refs/heads/topic").unwrap(), unmerged);
    assert_eq!(repository.reflog("refs/heads/topic").unwrap().len(), 2);
}
