use std::collections::HashMap;

use git2::{Oid, Sort};
use shared_errors::Error;
use shared_types::{BranchRef, BranchRemoteContainment, RefKind};

use crate::branches::{list_branch_refs, list_branches_with_checkpoint};
use crate::repository::{git_err, open_repository};
use crate::revision::resolve_revision;

const OPERATION: &str = "branch_containment";
const WORD_BITS: usize = u64::BITS as usize;
const CHECKPOINT_INTERVAL: usize = 4096;

pub fn list_branch_remote_containment(
    repo_path: &str,
) -> Result<Vec<BranchRemoteContainment>, Error> {
    let refs = list_branch_refs(repo_path)?;
    let remotes: Vec<&BranchRef> =
        refs.iter().filter(|branch| matches!(branch.kind, RefKind::RemoteBranch)).collect();
    let locals: Vec<&BranchRef> =
        refs.iter().filter(|branch| matches!(branch.kind, RefKind::LocalBranch)).collect();
    let head_masks = head_reach_masks(repo_path, &remotes, &locals)?;
    locals
        .into_iter()
        .map(|branch| {
            let oid = parse_oid(&branch.target_sha)?;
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
    let target = parse_oid(&resolve_revision(repo_path, revision)?)?;
    let branches: Vec<BranchRef> = list_branches_with_checkpoint(repo_path, checkpoint)?
        .into_iter()
        .filter(|branch| !matches!(branch.kind, RefKind::Tag))
        .collect();
    let mask = target_reach_mask(repo_path, &branches, target, checkpoint)?;
    Ok(branches
        .into_iter()
        .enumerate()
        .filter(|(index, _)| mask[index / WORD_BITS] >> (index % WORD_BITS) & 1 == 1)
        .map(|(_, branch)| branch)
        .collect())
}

fn target_reach_mask(
    repo_path: &str,
    branches: &[BranchRef],
    target: Oid,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<u64>, Error> {
    let words = branches.len().div_ceil(WORD_BITS);
    let repo = open_repository(repo_path)?;
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.set_sorting(Sort::TOPOLOGICAL).map_err(|error| git_err(OPERATION, error))?;
    let mut pending: HashMap<Oid, Vec<u64>> = HashMap::new();
    for (index, branch) in branches.iter().enumerate() {
        let tip = crate::validation::parse_repository_oid(&repo, &branch.target_sha)
            .map_err(|error| git_err(OPERATION, error))?;
        walk.push(tip).map_err(|error| git_err(OPERATION, error))?;
        pending.entry(tip).or_insert_with(|| vec![0; words])[index / WORD_BITS] |=
            1 << (index % WORD_BITS);
    }
    for (visited, oid) in walk.enumerate() {
        if visited % CHECKPOINT_INTERVAL == 0 {
            checkpoint()?;
        }
        let oid = oid.map_err(|error| git_err(OPERATION, error))?;
        let Some(mask) = pending.remove(&oid) else {
            continue;
        };
        if oid == target {
            return Ok(mask);
        }
        let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        for parent in commit.parent_ids() {
            let inherited = pending.entry(parent).or_insert_with(|| vec![0; words]);
            for (word, bits) in inherited.iter_mut().zip(&mask) {
                *word |= bits;
            }
        }
    }
    Ok(vec![0; words])
}

fn parse_oid(sha: &str) -> Result<Oid, Error> {
    crate::validation::parse_oid(sha).map_err(|error| git_err(OPERATION, error))
}

fn head_reach_masks(
    repo_path: &str,
    remotes: &[&BranchRef],
    locals: &[&BranchRef],
) -> Result<HashMap<Oid, Vec<u64>>, Error> {
    let mut head_masks = HashMap::new();
    if remotes.is_empty() || locals.is_empty() {
        return Ok(head_masks);
    }
    let heads = locals
        .iter()
        .map(|branch| parse_oid(&branch.target_sha))
        .collect::<Result<std::collections::HashSet<_>, _>>()?;
    let repo = open_repository(repo_path)?;
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.set_sorting(Sort::TOPOLOGICAL).map_err(|error| git_err(OPERATION, error))?;
    let words = remotes.len().div_ceil(WORD_BITS);
    let mut pending: HashMap<Oid, Vec<u64>> = HashMap::new();
    for (index, remote) in remotes.iter().enumerate() {
        let tip = crate::validation::parse_repository_oid(&repo, &remote.target_sha)
            .map_err(|error| git_err(OPERATION, error))?;
        walk.push(tip).map_err(|error| git_err(OPERATION, error))?;
        pending.entry(tip).or_insert_with(|| vec![0; words])[index / WORD_BITS] |=
            1 << (index % WORD_BITS);
    }
    for oid in walk {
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
        }
    }
    Ok(head_masks)
}
