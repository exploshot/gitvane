use git2::{ErrorCode, Oid, Repository};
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
const PARSE_SYNCED_COMMIT_OPERATION: &str = "parse_managed_review_synced_commit";
const WALK_COMMITS_OPERATION: &str = "walk_managed_review_commits";

#[derive(Debug, Clone)]
pub struct ManagedReviewCommitDelta {
    pub nodes: Vec<CommitNode>,
    pub replace: bool,
}

pub fn managed_review_commit_nodes_since(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
    from: Option<&str>,
) -> Result<ManagedReviewCommitDelta> {
    with_managed_review_repository_controlled(root, request, true, control, |path| {
        let repository = Repository::open(path)
            .map_err(|error| git_err(OPEN_MANAGED_REPOSITORY_OPERATION, error))?;
        let ancestor = match from {
            Some(raw) => fast_forward_origin(&repository, request, raw)?,
            None => None,
        };
        let oids = match ancestor {
            Some(ancestor) => commits_after(&repository, request, ancestor, control)?,
            None => range_oids(&repository, request, control)?.into_iter().rev().collect(),
        };
        let nodes = oids
            .into_iter()
            .map(|oid| match repository.find_commit(oid) {
                Ok(commit) => commit_node_from(&commit),
                Err(error) if error.code() == ErrorCode::NotFound => Err(Error::ReviewRepository {
                    reason: ReviewRepositoryRejection::MissingCommit,
                }),
                Err(error) => Err(git_err(FIND_COMMIT_OPERATION, error)),
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(ManagedReviewCommitDelta { nodes, replace: ancestor.is_none() })
    })
}

fn fast_forward_origin(
    repository: &Repository,
    request: &ManagedReviewRequest,
    raw: &str,
) -> Result<Option<Oid>> {
    let from = crate::validation::parse_repository_oid(repository, raw)
        .map_err(|error| git_err(PARSE_SYNCED_COMMIT_OPERATION, error))?;
    match repository.find_commit(from) {
        Ok(_) => {}
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(FIND_COMMIT_OPERATION, error)),
    }
    if from == request.head {
        return Ok(Some(from));
    }
    let descends = repository
        .graph_descendant_of(request.head, from)
        .map_err(|error| git_err(WALK_COMMITS_OPERATION, error))?;
    Ok(descends.then_some(from))
}

fn commits_after(
    repository: &Repository,
    request: &ManagedReviewRequest,
    from: Oid,
    control: &ManagedReviewControl,
) -> Result<Vec<Oid>> {
    let mut walk = repository.revwalk().map_err(|error| git_err(WALK_COMMITS_OPERATION, error))?;
    walk.push(request.head).map_err(|error| git_err(WALK_COMMITS_OPERATION, error))?;
    walk.hide(request.base).map_err(|error| git_err(WALK_COMMITS_OPERATION, error))?;
    walk.hide(from).map_err(|error| git_err(WALK_COMMITS_OPERATION, error))?;
    let mut oids = Vec::new();
    for item in walk {
        control.check()?;
        oids.push(item.map_err(|error| git_err(WALK_COMMITS_OPERATION, error))?);
    }
    oids.reverse();
    Ok(oids)
}
