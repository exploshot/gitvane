use super::{OPERATION, merged_branch};
use git2::{Error as GitError, Repository};
use shared_errors::Error;

const LOOKUP_DETAIL: &str = "secondary parent lookup failed";

#[test]
fn secondary_parent_lookup_failure_propagates_as_git_error() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository: Repository = Repository::init(directory.path()).expect("repository");
    let lookup_error: GitError = GitError::from_str(LOOKUP_DETAIL);
    let secondary_parent: Result<git2::Oid, GitError> = Err(lookup_error);

    let result: Result<String, Error> = merged_branch(&repository, secondary_parent);

    assert!(matches!(
        result,
        Err(Error::Git { operation, detail })
            if operation == OPERATION && detail == LOOKUP_DETAIL
    ));
}
