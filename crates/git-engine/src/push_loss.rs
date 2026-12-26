use crate::repository::git_err;
use git2::{ErrorCode, Oid, Repository, Sort};
use shared_errors::Error;
use shared_types::text_safety::bounded_line;
use shared_types::{RemoteCommitLoss, RemoteOnlyCommit};
use std::{
    collections::{BTreeSet, HashSet},
    time::{Duration, Instant},
};

pub const PUSH_LOSS_LIST_LIMIT: usize = 50;
pub const PUSH_LOSS_EXPANDED_LIMIT: usize = 1000;
pub const PUSH_LOSS_MAX_COMMITS: usize = 4096;
const TEXT_CHARS: usize = 200;
const DEADLINE: Duration = Duration::from_secs(2);
const OP: &str = "compare_remote_commits";
const MISSING_TEXT: &str = "commit summary is absent";

pub(crate) fn remote_commit_loss(
    repo: &Repository,
    mut known: Vec<Oid>,
    local: Oid,
    remote: Oid,
    list_limit: usize,
) -> Result<RemoteCommitLoss, Error> {
    let odb = repo.odb().map_err(|error| git_err(OP, error))?;
    known.retain(|oid| odb.exists(*oid));
    let boundaries = crate::purge_repack::shallow_boundaries(repo)?;
    match compare(repo, &known, &boundaries, local, remote, list_limit) {
        Ok(Some(result)) => Ok(result),
        Ok(None) => Ok(RemoteCommitLoss::Unknown),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(RemoteCommitLoss::Unknown),
        Err(error) => Err(git_err(OP, error)),
    }
}

fn compare(
    repo: &Repository,
    known: &[Oid],
    boundaries: &HashSet<Oid>,
    local: Oid,
    remote: Oid,
    list_limit: usize,
) -> Result<Option<RemoteCommitLoss>, git2::Error> {
    let started = Instant::now();
    let (Some(remote_only), Some(mut listed)) =
        (reachable(repo, remote, &[local], started)?, reachable(repo, remote, known, started)?)
    else {
        return Ok(None);
    };
    if listed.iter().any(|oid| boundaries.contains(oid)) {
        return Ok(Some(RemoteCommitLoss::Cut { at_least: listed.len() }));
    }
    let lost = listed.iter().copied().collect::<BTreeSet<_>>();
    let total = remote_only.len();
    listed.extend(remote_only.into_iter().filter(|oid| !lost.contains(oid)));
    let commits = listed
        .into_iter()
        .take(list_limit.min(PUSH_LOSS_EXPANDED_LIMIT))
        .map(|oid| {
            let commit = repo.find_commit(oid)?;
            Ok(RemoteOnlyCommit {
                oid: oid.to_string(),
                subject: bounded(commit.summary_bytes().ok_or_else(missing_text)?),
                author: bounded(commit.author().name_bytes()),
                time: commit.time().seconds(),
                would_be_lost: lost.contains(&oid),
            })
        })
        .collect::<Result<Vec<_>, git2::Error>>()?;
    Ok(Some(RemoteCommitLoss::Known { commits, total, lost_total: lost.len() }))
}

fn bounded(text: &[u8]) -> String {
    bounded_line(&String::from_utf8_lossy(text), TEXT_CHARS)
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
        if commits.len() > PUSH_LOSS_MAX_COMMITS {
            break;
        }
        if started.elapsed() >= DEADLINE {
            return Ok(None);
        }
        commits.push(oid?);
    }
    Ok(Some(commits))
}
