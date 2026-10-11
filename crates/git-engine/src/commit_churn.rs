use git2::Oid;
use shared_errors::{Error, Result};
use shared_types::CommitNode;

use crate::history_stream::CommitHistorySnapshot;
use crate::repository::{git_err, open_captured_repository};

const OPERATION: &str = "commit_churn";
const COUNT_OVERFLOW: &str = "commit churn exceeds the supported range";

pub enum LineStatisticsPolicy {
    NonMergeCommits,
}

pub const LINE_STATISTICS_POLICY: LineStatisticsPolicy = LineStatisticsPolicy::NonMergeCommits;

pub fn commit_churn<C>(
    snapshot: &CommitHistorySnapshot,
    nodes: &[CommitNode],
    mut checkpoint: C,
) -> Result<Vec<(u64, u64)>>
where
    C: FnMut() -> Result<()>,
{
    checkpoint()?;
    let repository = open_captured_repository(snapshot.repository_id(), OPERATION)?;
    let mut churn = Vec::with_capacity(nodes.len());
    for node in nodes {
        checkpoint()?;
        let oid = Oid::from_str(&node.sha).map_err(|error| git_err(OPERATION, error))?;
        let commit = repository.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        if matches!(LINE_STATISTICS_POLICY, LineStatisticsPolicy::NonMergeCommits)
            && commit.parent_count() > 1
        {
            churn.push((0, 0));
            continue;
        }
        let tree = commit.tree().map_err(|error| git_err(OPERATION, error))?;
        let previous = if commit.parent_count() == 0 {
            None
        } else {
            Some(
                commit
                    .parent(0)
                    .map_err(|error| git_err(OPERATION, error))?
                    .tree()
                    .map_err(|error| git_err(OPERATION, error))?,
            )
        };
        let diff = repository
            .diff_tree_to_tree(previous.as_ref(), Some(&tree), None)
            .map_err(|error| git_err(OPERATION, error))?;
        let stats = diff.stats().map_err(|error| git_err(OPERATION, error))?;
        let additions = u64::try_from(stats.insertions())
            .map_err(|_| Error::Validation { reason: COUNT_OVERFLOW.to_owned() })?;
        let deletions = u64::try_from(stats.deletions())
            .map_err(|_| Error::Validation { reason: COUNT_OVERFLOW.to_owned() })?;
        churn.push((additions, deletions));
    }
    checkpoint()?;
    Ok(churn)
}
