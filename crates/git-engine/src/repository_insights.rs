use std::collections::BTreeSet;

use git2::{ErrorCode, Sort};
use shared_errors::Error;
use shared_types::repository_insights::CouplingCommit;

use crate::repository::{FirstParentTreeError, first_parent_tree, git_err, open_repository};

const PATH_ENCODING: &str = "commit contains a path that is not UTF-8";
const HEAD_OPERATION: &str = "coupling_head";
const WALK_OPERATION: &str = "coupling_walk";
const COMMIT_OPERATION: &str = "coupling_commit";
const TREE_OPERATION: &str = "coupling_tree";
const DIFF_OPERATION: &str = "coupling_diff";
const PERIOD_OPERATION: &str = "period_bounds";
pub const COUPLING_WINDOW: usize = 500;
pub const COUPLING_FILE_CAP: usize = 64;

pub struct CouplingWalk {
    pub head: String,
    pub incremental: bool,
    pub commits: Vec<CouplingCommit>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PeriodBounds {
    pub head: String,
    pub base: Option<String>,
}

pub fn period_bounds(
    repo_path: &str,
    from: i64,
    through: i64,
) -> Result<Option<PeriodBounds>, Error> {
    let repo = open_repository(repo_path)?;
    if repo.is_empty().map_err(|error| git_err(PERIOD_OPERATION, error))? {
        return Ok(None);
    }
    let cut = crate::purge_repack::shallow_boundaries(&repo)?;
    let tip = repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|error| git_err(PERIOD_OPERATION, error))?;
    let mut next = Some(tip);
    let mut head = None;
    let mut base = None;
    while let Some(commit) = next {
        let time = commit.time().seconds();
        if time < from {
            base = Some(commit.id().to_string());
            break;
        }
        if time <= through && head.is_none() {
            head = Some(commit.id().to_string());
        }
        if cut.contains(&commit.id()) {
            base = Some(commit.id().to_string());
            break;
        }
        next = match commit.parent_count() {
            0 => None,
            _ => Some(commit.parent(0).map_err(|error| git_err(PERIOD_OPERATION, error))?),
        };
    }
    Ok(head.map(|head| PeriodBounds { head, base }))
}

pub fn coupling_head(repo_path: &str) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    if repo.is_empty().map_err(|error| git_err(HEAD_OPERATION, error))? {
        return Ok(None);
    }
    let head = repo
        .head()
        .map_err(|error| git_err(HEAD_OPERATION, error))?
        .peel_to_commit()
        .map_err(|error| git_err(HEAD_OPERATION, error))?;
    Ok(Some(head.id().to_string()))
}

pub fn coupling_commits(
    repo_path: &str,
    head: Option<&str>,
    since: Option<&str>,
) -> Result<CouplingWalk, Error> {
    let repo = open_repository(repo_path)?;
    let Some(head) = head else {
        return Ok(CouplingWalk { head: String::new(), incremental: false, commits: Vec::new() });
    };
    let head_oid = crate::validation::parse_repository_oid(&repo, head)
        .map_err(|error| git_err(HEAD_OPERATION, error))?;
    let head_commit = repo.find_commit(head_oid).map_err(|error| git_err(HEAD_OPERATION, error))?;
    let head_oid = head_commit.id();
    let previous = since
        .map(|value| {
            crate::validation::parse_repository_oid(&repo, value)
                .map_err(|error| git_err(WALK_OPERATION, error))
        })
        .transpose()?;
    let incremental = match previous {
        Some(previous) if previous == head_oid => true,
        Some(previous) => match repo.find_commit(previous) {
            Ok(_) => repo
                .graph_descendant_of(head_oid, previous)
                .map_err(|error| git_err(WALK_OPERATION, error))?,
            Err(error) if error.code() == ErrorCode::NotFound => false,
            Err(error) => return Err(git_err(WALK_OPERATION, error)),
        },
        None => false,
    };
    if previous == Some(head_oid) {
        return Ok(CouplingWalk { head: head_oid.to_string(), incremental, commits: Vec::new() });
    }
    let mut walk = repo.revwalk().map_err(|error| git_err(WALK_OPERATION, error))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
        .map_err(|error| git_err(WALK_OPERATION, error))?;
    walk.push(head_oid).map_err(|error| git_err(WALK_OPERATION, error))?;
    if incremental && let Some(previous) = previous {
        walk.hide(previous).map_err(|error| git_err(WALK_OPERATION, error))?;
    }
    let mut commits = Vec::new();
    for oid in walk.take(COUPLING_WINDOW + 1) {
        let oid = oid.map_err(|error| git_err(WALK_OPERATION, error))?;
        let commit = repo.find_commit(oid).map_err(|error| git_err(COMMIT_OPERATION, error))?;
        if commit.parent_count() > 1 {
            commits.push(CouplingCommit { oid: oid.to_string(), files: Vec::new() });
            continue;
        }
        let tree = commit.tree().map_err(|error| git_err(TREE_OPERATION, error))?;
        let parent_tree = first_parent_tree(&commit).map_err(|error| match error {
            FirstParentTreeError::Parent(error) => git_err(COMMIT_OPERATION, error),
            FirstParentTreeError::Tree(error) => git_err(TREE_OPERATION, error),
        })?;
        let diff = repo
            .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)
            .map_err(|error| git_err(DIFF_OPERATION, error))?;
        let mut files = BTreeSet::new();
        for delta in diff.deltas() {
            for path in [delta.old_file().path(), delta.new_file().path()].into_iter().flatten() {
                let path = path
                    .to_str()
                    .ok_or_else(|| Error::Validation { reason: PATH_ENCODING.to_owned() })?;
                files.insert(path.to_owned());
            }
            if files.len() > COUPLING_FILE_CAP {
                break;
            }
        }
        commits.push(CouplingCommit { oid: oid.to_string(), files: files.into_iter().collect() });
    }
    Ok(CouplingWalk { head: head_oid.to_string(), incremental, commits })
}
