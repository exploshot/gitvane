use std::collections::HashMap;

use git2::{Oid, Repository, Sort};
use shared_errors::Error;
use shared_types::{BranchRef, BranchRemoteContainment, RefKind};

use crate::branches::{list_branch_refs, list_branches_with_checkpoint};
use crate::repository::{git_err, open_repository};
use crate::revision::resolve_revision;

const OPERATION: &str = "branch_containment";
const REMOTE_REFS_GLOB: &str = "refs/remotes/*";
pub(crate) const WORD_BITS: usize = u64::BITS as usize;
const CHECKPOINT_INTERVAL: usize = 4096;

pub fn list_branch_remote_containment(
    repo_path: &str,
) -> Result<Vec<BranchRemoteContainment>, Error> {
    let refs = list_branch_refs(repo_path)?;
    let remotes: Vec<&BranchRef> =
        refs.iter().filter(|branch| matches!(branch.kind, RefKind::RemoteBranch)).collect();
    let locals: Vec<&BranchRef> =
        refs.iter().filter(|branch| matches!(branch.kind, RefKind::LocalBranch)).collect();
    let repo = open_repository(repo_path)?;
    let heads = locals
        .iter()
        .map(|branch| parse_oid(&repo, &branch.target_sha))
        .collect::<Result<std::collections::HashSet<_>, _>>()?;
    let head_masks = reach_masks(&repo, &remotes, &heads, &|| Ok(()))?;
    locals
        .into_iter()
        .map(|branch| {
            let oid = parse_oid(&repo, &branch.target_sha)?;
            let contained_in_remotes = match head_masks.get(&oid) {
                Some(mask) => remotes
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| mask[index / WORD_BITS] >> (index % WORD_BITS) & 1 == 1)
                    .map(|(_, remote)| remote.name.clone())
                    .collect(),
                None => Vec::new(),
            };
            Ok(BranchRemoteContainment {
                name: branch.name.clone(),
                target_sha: branch.target_sha.clone(),
                upstream: branch.upstream.clone(),
                ahead: branch.ahead,
                behind: branch.behind,
                contained_in_remotes,
            })
        })
        .collect()
}

pub fn list_branches_containing(
    repo_path: &str,
    revision: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<BranchRef>, Error> {
    let repo = open_repository(repo_path)?;
    let target = parse_oid(&repo, &resolve_revision(repo_path, revision)?)?;
    let branches: Vec<BranchRef> = list_branches_with_checkpoint(repo_path, checkpoint)?
        .into_iter()
        .filter(|branch| !matches!(branch.kind, RefKind::Tag))
        .collect();
    let references = branches.iter().collect::<Vec<_>>();
    let masks =
        reach_masks(&repo, &references, &std::collections::HashSet::from([target]), checkpoint)?;
    Ok(branches
        .into_iter()
        .enumerate()
        .filter(|(index, _)| {
            masks
                .get(&target)
                .is_some_and(|mask| mask[index / WORD_BITS] >> (index % WORD_BITS) & 1 == 1)
        })
        .map(|(_, branch)| branch)
        .collect())
}

fn parse_oid(repo: &Repository, sha: &str) -> Result<Oid, Error> {
    crate::validation::parse_repository_oid(repo, sha).map_err(|error| git_err(OPERATION, error))
}

pub(crate) fn reach_masks(
    repo: &Repository,
    remotes: &[&BranchRef],
    heads: &std::collections::HashSet<Oid>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<HashMap<Oid, Vec<u64>>, Error> {
    let tips = remotes
        .iter()
        .map(|remote| parse_oid(repo, &remote.target_sha))
        .collect::<Result<Vec<_>, _>>()?;
    reach_tip_masks(repo, &tips, heads, &[], checkpoint)
}

pub(crate) fn reach_tip_masks(
    repo: &Repository,
    tips: &[Oid],
    heads: &std::collections::HashSet<Oid>,
    hidden: &[Oid],
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<HashMap<Oid, Vec<u64>>, Error> {
    let mut head_masks = HashMap::new();
    if tips.is_empty() || heads.is_empty() {
        return Ok(head_masks);
    }
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.set_sorting(Sort::TOPOLOGICAL).map_err(|error| git_err(OPERATION, error))?;
    let words = tips.len().div_ceil(WORD_BITS);
    let mut pending: HashMap<Oid, Vec<u64>> = HashMap::new();
    for (index, tip) in tips.iter().copied().enumerate() {
        walk.push(tip).map_err(|error| git_err(OPERATION, error))?;
        pending.entry(tip).or_insert_with(|| vec![0; words])[index / WORD_BITS] |=
            1 << (index % WORD_BITS);
    }
    for tip in hidden {
        walk.hide(*tip).map_err(|error| git_err(OPERATION, error))?;
    }
    for (visited, oid) in walk.enumerate() {
        if visited % CHECKPOINT_INTERVAL == 0 {
            checkpoint()?;
        }
        let oid = oid.map_err(|error| git_err(OPERATION, error))?;
        let Some(mask) = pending.remove(&oid) else {
            continue;
        };
        let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        for parent in commit.parent_ids() {
            let inherited = pending.entry(parent).or_insert_with(|| vec![0; words]);
            for (word, bits) in inherited.iter_mut().zip(&mask) {
                *word |= bits;
            }
        }
        if heads.contains(&oid) {
            head_masks.insert(oid, mask);
            if head_masks.len() == heads.len() {
                break;
            }
        }
    }
    Ok(head_masks)
}

pub(crate) fn unpublished_commits(
    repo_path: &str,
    branches: &[BranchRef],
    head_sha: &str,
) -> Result<std::collections::HashSet<Oid>, Error> {
    let repository = open_repository(repo_path)?;
    let hidden = branches
        .iter()
        .filter(|branch| matches!(branch.kind, RefKind::RemoteBranch))
        .map(|branch| parse_oid(&repository, &branch.target_sha))
        .collect::<Result<Vec<_>, _>>()?;
    range_walk(&repository, parse_oid(&repository, head_sha)?, &[], &hidden, OPERATION)?
        .map(|oid| oid.map_err(|error| git_err(OPERATION, error)))
        .collect()
}

pub(crate) fn range_walk<'a>(
    repository: &'a Repository,
    head: Oid,
    base: &[Oid],
    hidden: &[Oid],
    operation: &'static str,
) -> Result<git2::Revwalk<'a>, Error> {
    let mut walk = repository.revwalk().map_err(|error| git_err(operation, error))?;
    walk.push(head).map_err(|error| git_err(operation, error))?;
    for tip in base.iter().chain(hidden) {
        repository.find_commit(*tip).map_err(|error| git_err(operation, error))?;
        walk.hide(*tip).map_err(|error| git_err(operation, error))?;
    }
    Ok(walk)
}

pub(crate) fn dropped_commits(
    repo: &Repository,
    heads: &[Oid],
    hidden: &[Oid],
) -> Result<std::collections::HashSet<Oid>, Error> {
    if heads.is_empty() || heads.iter().all(|head| hidden.contains(head)) {
        return Ok(std::collections::HashSet::new());
    }
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    for head in heads {
        walk.push(*head).map_err(|error| git_err(OPERATION, error))?;
    }
    for tip in hidden {
        walk.hide(*tip).map_err(|error| git_err(OPERATION, error))?;
    }
    let mut dropped = std::collections::HashSet::new();
    for oid in walk {
        dropped.insert(oid.map_err(|error| git_err(OPERATION, error))?);
    }
    Ok(dropped)
}

pub(crate) fn published_ranges(
    repo: &Repository,
    heads: &[Oid],
    hidden: &[Oid],
) -> Result<Vec<String>, Error> {
    let dropped = dropped_commits(repo, heads, hidden)?;
    if dropped.is_empty() {
        return Ok(Vec::new());
    }
    let mut remotes = Vec::new();
    for reference in
        repo.references_glob(REMOTE_REFS_GLOB).map_err(|error| git_err(OPERATION, error))?
    {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        if reference.symbolic_target().map_err(|error| git_err(OPERATION, error))?.is_some() {
            continue;
        }
        let tip = match reference.peel_to_commit() {
            Ok(commit) => commit.id(),
            Err(error)
                if matches!(
                    error.code(),
                    git2::ErrorCode::NotFound
                        | git2::ErrorCode::InvalidSpec
                        | git2::ErrorCode::Peel
                ) =>
            {
                continue;
            }
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        remotes
            .push((reference.name().map_err(|error| git_err(OPERATION, error))?.to_owned(), tip));
    }
    let tips: Vec<_> = remotes.iter().map(|(_, tip)| *tip).collect();
    let masks = reach_tip_masks(repo, &tips, &dropped, hidden, &|| Ok(()))?;
    Ok(remotes
        .into_iter()
        .enumerate()
        .map(|(index, (name, _))| {
            let count = masks
                .values()
                .filter(|mask| mask[index / WORD_BITS] >> (index % WORD_BITS) & 1 == 1)
                .count();
            (name, count)
        })
        .filter(|(_, count)| *count > 0)
        .map(|(name, count)| format!("{name} ({count})"))
        .collect())
}
