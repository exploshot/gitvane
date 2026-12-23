use crate::{repository::git_err, stack_repository::branch_positions};
use git2::{ErrorCode, Oid, Repository, Sort};
use shared_errors::Error;
use shared_types::{RemoteCommitLoss, RemoteOnlyCommit};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

pub const PUSH_LOSS_LIST_LIMIT: usize = 50;
pub const PUSH_LOSS_MAX_COMMITS: usize = 4096;
const DEADLINE: Duration = Duration::from_secs(2);
const OP: &str = "compare_remote_commits";
const MISSING_TEXT: &str = "commit summary is absent";

pub fn remote_commit_loss(
    repo: &Repository,
    branch: &str,
    local: Oid,
    remote: Oid,
) -> Result<RemoteCommitLoss, Error> {
    let odb = repo.odb().map_err(|error| git_err(OP, error))?;
    let mut known = branch_positions(repo, branch, local)?;
    known.retain(|oid| odb.exists(*oid));
    match compare(repo, &known, local, remote) {
        Ok(Some(result)) => Ok(result),
        Ok(None) => Ok(RemoteCommitLoss::Unknown),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(RemoteCommitLoss::Unknown),
        Err(error) => Err(git_err(OP, error)),
    }
}

fn compare(
    repo: &Repository,
    known: &[Oid],
    local: Oid,
    remote: Oid,
) -> Result<Option<RemoteCommitLoss>, git2::Error> {
    let started = Instant::now();
    let (Some(remote_only), Some(unseen), Some(local_only)) = (
        reachable(repo, remote, &[local], started)?,
        reachable(repo, remote, known, started)?,
        reachable(repo, local, &[remote], started)?,
    ) else {
        return Ok(None);
    };
    let unseen = unseen.into_iter().collect::<BTreeSet<_>>();
    let mut patches = BTreeSet::new();
    if !unseen.is_empty() {
        for oid in local_only {
            if started.elapsed() >= DEADLINE {
                return Ok(None);
            }
            patches.extend(patch_id(repo, oid)?);
        }
    }
    let total = remote_only.len();
    let mut commits = Vec::new();
    let mut lost_total = 0;
    for oid in remote_only {
        if started.elapsed() >= DEADLINE {
            return Ok(None);
        }
        let lost = unseen.contains(&oid)
            && !patch_id(repo, oid)?.is_some_and(|patch| patches.contains(&patch));
        lost_total += usize::from(lost);
        if commits.len() < PUSH_LOSS_LIST_LIMIT {
            let commit = repo.find_commit(oid)?;
            commits.push(RemoteOnlyCommit {
                oid: oid.to_string(),
                subject: String::from_utf8_lossy(commit.summary_bytes().ok_or_else(missing_text)?)
                    .into_owned(),
                author: String::from_utf8_lossy(commit.author().name_bytes()).into_owned(),
                time: commit.time().seconds(),
                would_be_lost: lost,
            });
        }
    }
    Ok(Some(RemoteCommitLoss::Known { commits, total, lost_total }))
}

fn missing_text() -> git2::Error {
    git2::Error::from_str(MISSING_TEXT)
}

fn reachable(
    repo: &Repository,
    from: Oid,
    hidden: &[Oid],
    started: Instant,
) -> Result<Option<Vec<Oid>>, git2::Error> {
    let mut walk = repo.revwalk()?;
    walk.set_sorting(Sort::TIME)?;
    walk.push(from)?;
    for oid in hidden {
        walk.hide(*oid)?;
    }
    let mut commits = Vec::new();
    for oid in walk {
        if commits.len() == PUSH_LOSS_MAX_COMMITS || started.elapsed() >= DEADLINE {
            return Ok(None);
        }
        commits.push(oid?);
    }
    Ok(Some(commits))
}

fn patch_id(repo: &Repository, oid: Oid) -> Result<Option<Oid>, git2::Error> {
    let commit = repo.find_commit(oid)?;
    if commit.parent_count() > 1 {
        return Ok(None);
    }
    let tree = commit.tree()?;
    let parent = (commit.parent_count() == 1).then(|| commit.parent(0)?.tree()).transpose()?;
    let diff = repo.diff_tree_to_tree(parent.as_ref(), Some(&tree), None)?;
    if diff.deltas().len() == 0 {
        return Ok(None);
    }
    diff.patchid(None).map(Some)
}
