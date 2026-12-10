use git2::{ErrorCode, Oid, Repository};
use shared_errors::{Error, Result, ReviewRepositoryRejection};
use shared_types::CommitNode;

use crate::commit_graph::commit_node;
use crate::managed_review::{
    ManagedReviewControl, ManagedReviewRequest, ManagedReviewRoot,
    with_managed_review_repository_controlled,
};
use crate::repository::git_err;

const OPEN_MANAGED_REPOSITORY_OPERATION: &str = "open_managed_review_repository";
const FIND_COMMIT_OPERATION: &str = "find_managed_review_commit";
const PARSE_COMMIT_OID_OPERATION: &str = "parse_managed_review_commit";
const MAX_SNAPSHOT_COMMITS: usize = 1000;
const COMMIT_COUNT_EXCEEDED: &str = "managed review commit list exceeds its bound";

pub fn managed_review_commit_nodes(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
    commit_oids: &[String],
) -> Result<Vec<CommitNode>> {
    if commit_oids.len() > MAX_SNAPSHOT_COMMITS {
        return Err(Error::Validation { reason: COMMIT_COUNT_EXCEEDED.to_owned() });
    }
    with_managed_review_repository_controlled(root, request, false, control, |path| {
        let repository = Repository::open(path)
            .map_err(|error| git_err(OPEN_MANAGED_REPOSITORY_OPERATION, error))?;
        commit_oids
            .iter()
            .map(|oid| {
                let parsed = Oid::from_str(oid)
                    .map_err(|error| git_err(PARSE_COMMIT_OID_OPERATION, error))?;
                match repository.find_commit(parsed) {
                    Ok(_) => commit_node(&repository, parsed),
                    Err(error) if error.code() == ErrorCode::NotFound => {
                        Err(Error::ReviewRepository {
                            reason: ReviewRepositoryRejection::MissingCommit,
                        })
                    }
                    Err(error) => Err(git_err(FIND_COMMIT_OPERATION, error)),
                }
            })
            .collect()
    })
}
