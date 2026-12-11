use git2::{ErrorCode, Repository};
use shared_errors::{Error, Result, ReviewRepositoryRejection};
use shared_types::CommitNode;

use crate::commit_graph::commit_node_from;
use crate::managed_review::{
    ManagedReviewControl, ManagedReviewRequest, ManagedReviewRoot, range_oids,
    with_managed_review_repository_controlled,
};
use crate::repository::git_err;

const OPEN_MANAGED_REPOSITORY_OPERATION: &str = "open_managed_review_repository";
const FIND_COMMIT_OPERATION: &str = "find_managed_review_commit";

pub fn managed_review_commit_nodes(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
) -> Result<Vec<CommitNode>> {
    with_managed_review_repository_controlled(root, request, true, control, |path| {
        let repository = Repository::open(path)
            .map_err(|error| git_err(OPEN_MANAGED_REPOSITORY_OPERATION, error))?;
        range_oids(&repository, request, control)?
            .into_iter()
            .rev()
            .map(|oid| match repository.find_commit(oid) {
                Ok(commit) => commit_node_from(&commit),
                Err(error) if error.code() == ErrorCode::NotFound => Err(Error::ReviewRepository {
                    reason: ReviewRepositoryRejection::MissingCommit,
                }),
                Err(error) => Err(git_err(FIND_COMMIT_OPERATION, error)),
            })
            .collect()
    })
}
