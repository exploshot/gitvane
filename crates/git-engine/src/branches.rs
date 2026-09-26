use std::collections::{HashMap, HashSet, VecDeque};

use git2::{Branch, BranchType, ErrorCode, ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{BranchRef, RefKind};

use crate::repository::{git_err, open_repository};

pub fn list_branches(repo_path: &str) -> Result<Vec<BranchRef>, Error> {
    let repo = open_repository(repo_path)?;

    let mut refs = Vec::new();
    collect_local_branches(&repo, &mut refs)?;
    collect_remote_branches(&repo, &mut refs)?;
    collect_tags(&repo, &mut refs)?;
    Ok(refs)
}

fn collect_local_branches(repo: &Repository, out: &mut Vec<BranchRef>) -> Result<(), Error> {
    let branches =
        repo.branches(Some(BranchType::Local)).map_err(|err| git_err("branches_local", err))?;
    let mut upstream_pairs = Vec::new();

    for entry in branches {
        let (branch, _) = entry.map_err(|err| git_err("branches_local_next", err))?;
        let Some((name, full_name, target)) = branch_identity(&branch)? else {
            continue;
        };

        let (upstream, upstream_target) = local_branch_upstream_info(&branch)?;
        if let Some(upstream_target) = upstream_target {
            upstream_pairs.push((out.len(), target, upstream_target));
        }

        out.push(BranchRef {
            name,
            full_name,
            kind: RefKind::LocalBranch,
            target_sha: target.to_string(),
            is_head: branch.is_head(),
            upstream,
            ahead: 0,
            behind: 0,
        });
    }

    let pairs: Vec<_> =
        upstream_pairs.iter().map(|(_, local, upstream)| (*local, *upstream)).collect();
    let counts = batched_ahead_behind(repo, &pairs)?;
    for ((index, _, _), (ahead, behind)) in upstream_pairs.into_iter().zip(counts) {
        let branch = out.get_mut(index).ok_or_else(|| Error::Git {
            operation: "branches_assign_counts",
            detail: format!("missing listed branch at index {index}"),
        })?;
        branch.ahead = ahead;
        branch.behind = behind;
    }
    Ok(())
}

fn collect_remote_branches(repo: &Repository, out: &mut Vec<BranchRef>) -> Result<(), Error> {
    let branches =
        repo.branches(Some(BranchType::Remote)).map_err(|err| git_err("branches_remote", err))?;

    for entry in branches {
        let (branch, _) = entry.map_err(|err| git_err("branches_remote_next", err))?;
        let Some((name, full_name, target)) = branch_identity(&branch)? else {
            continue;
        };

        out.push(BranchRef {
            name,
            full_name,
            kind: RefKind::RemoteBranch,
            target_sha: target.to_string(),
            is_head: false,
            upstream: None,
            ahead: 0,
            behind: 0,
        });
    }
    Ok(())
}

fn collect_tags(repo: &Repository, out: &mut Vec<BranchRef>) -> Result<(), Error> {
    let tag_names = repo.tag_names(None).map_err(|err| git_err("tag_names", err))?;

    for name in tag_names.iter() {
        let name = name.map_err(|err| git_err("tag_name", err))?.ok_or_else(|| Error::Git {
            operation: "tag_name",
            detail: "tag name is missing".to_string(),
        })?;
        let full_name = format!("refs/tags/{name}");
        let reference =
            repo.find_reference(&full_name).map_err(|err| git_err("find_tag_reference", err))?;
        let object = reference.peel(ObjectType::Any).map_err(|err| git_err("tag_peel", err))?;
        let Some(commit) = object.as_commit() else {
            continue;
        };
        let target = commit.id();

        out.push(BranchRef {
            name: name.to_string(),
            full_name,
            kind: RefKind::Tag,
            target_sha: target.to_string(),
            is_head: false,
            upstream: None,
            ahead: 0,
            behind: 0,
        });
    }
    Ok(())
}

fn branch_identity(branch: &Branch) -> Result<Option<(String, String, Oid)>, Error> {
    let name = match branch.name() {
        Ok(Some(n)) => n.to_string(),
        Ok(None) => return Ok(None),
        Err(err) => return Err(git_err("branch_name", err)),
    };

    let reference = branch.get();
    let full_name = reference.name().map_err(|err| git_err("reference_name", err))?.to_string();

    let Some(target) = reference.target() else {
        return Ok(None);
    };

    Ok(Some((name, full_name, target)))
}

fn local_branch_upstream_info(branch: &Branch) -> Result<(Option<String>, Option<Oid>), Error> {
    let upstream_branch = match branch.upstream() {
        Ok(upstream) => upstream,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok((None, None)),
        Err(err) => return Err(git_err("branch_upstream", err)),
    };

    let upstream_name = match upstream_branch.name() {
        Ok(Some(n)) => Some(n.to_string()),
        Ok(None) => None,
        Err(err) => return Err(git_err("upstream_branch_name", err)),
    };

    Ok((upstream_name, upstream_branch.get().target()))
}

fn batched_ahead_behind(repo: &Repository, pairs: &[(Oid, Oid)]) -> Result<Vec<(u32, u32)>, Error> {
    let active: Vec<_> =
        pairs.iter().enumerate().filter(|(_, (local, upstream))| local != upstream).collect();
    if active.is_empty() {
        return Ok(vec![(0, 0); pairs.len()]);
    }

    let mut indices = HashMap::new();
    let mut tips = Vec::new();
    for &(_, &(local, upstream)) in &active {
        for tip in [local, upstream] {
            if let std::collections::hash_map::Entry::Vacant(entry) = indices.entry(tip) {
                entry.insert(tips.len());
                tips.push(tip);
            }
        }
    }

    let word_bits = u64::BITS as usize;
    let word_count = tips.len().div_ceil(word_bits);
    let endpoints: Vec<_> = active
        .iter()
        .map(|(_, (local, upstream))| {
            let local_index = indices.get(local).ok_or_else(|| Error::Git {
                operation: "branches_reachability",
                detail: format!("missing local tip {local}"),
            })?;
            let upstream_index = indices.get(upstream).ok_or_else(|| Error::Git {
                operation: "branches_reachability",
                detail: format!("missing upstream tip {upstream}"),
            })?;
            Ok((*local_index, *upstream_index))
        })
        .collect::<Result<_, Error>>()?;

    let mut connections = vec![Vec::new(); tips.len()];
    for (pair_index, &(local, upstream)) in endpoints.iter().enumerate() {
        connections[local].push((pair_index, upstream, true));
        connections[upstream].push((pair_index, local, false));
    }

    let reachability = collect_reachability(repo, &tips, word_count, &connections)?;
    let mut signatures = HashMap::new();
    for state in reachability.into_values() {
        let entry = signatures.entry(state.mask).or_insert((0_usize, None));
        entry.0 = entry.0.checked_add(1).ok_or_else(|| Error::Git {
            operation: "branches_count",
            detail: "commit count overflows".to_string(),
        })?;
        if entry.1.is_none() {
            entry.1 = state.missing;
        }
    }

    let mut counts = vec![(0_usize, 0_usize); active.len()];
    for (mask, (count, missing)) in signatures {
        let mut asymmetric = false;
        for (word_index, &bits) in mask.iter().enumerate() {
            let mut remaining = bits;
            while remaining != 0 {
                let tip_index = word_index * word_bits + remaining.trailing_zeros() as usize;
                remaining &= remaining - 1;
                for &(pair_index, opposite, is_local) in &connections[tip_index] {
                    if mask[opposite / word_bits] & (1_u64 << (opposite % word_bits)) != 0 {
                        continue;
                    }
                    asymmetric = true;
                    let pair = counts.get_mut(pair_index).ok_or_else(|| Error::Git {
                        operation: "branches_count",
                        detail: format!("missing branch pair at index {pair_index}"),
                    })?;
                    let side = if is_local { &mut pair.0 } else { &mut pair.1 };
                    *side = side.checked_add(count).ok_or_else(|| Error::Git {
                        operation: "branches_count",
                        detail: "commit count overflows".to_string(),
                    })?;
                }
            }
        }
        if asymmetric {
            if let Some(err) = missing {
                return Err(git_err("branches_find_commit", err));
            }
        }
    }

    let active_counts: Vec<_> = counts
        .into_iter()
        .map(|(ahead, behind)| {
            let ahead = u32::try_from(ahead).map_err(|err| Error::Git {
                operation: "branches_ahead_count",
                detail: err.to_string(),
            })?;
            let behind = u32::try_from(behind).map_err(|err| Error::Git {
                operation: "branches_behind_count",
                detail: err.to_string(),
            })?;
            Ok((ahead, behind))
        })
        .collect::<Result<_, Error>>()?;
    let mut result = vec![(0, 0); pairs.len()];
    for ((original_index, _), count) in active.into_iter().zip(active_counts) {
        result[original_index] = count;
    }
    Ok(result)
}

struct Reachability {
    mask: Vec<u64>,
    parents: Vec<Oid>,
    missing: Option<git2::Error>,
    loaded: bool,
}

fn collect_reachability(
    repo: &Repository,
    tips: &[Oid],
    word_count: usize,
    connections: &[Vec<(usize, usize, bool)>],
) -> Result<HashMap<Oid, Reachability>, Error> {
    let word_bits = u64::BITS as usize;
    let mut states = HashMap::new();
    let mut ready = VecDeque::new();
    let mut queued = HashSet::new();
    for (index, tip) in tips.iter().enumerate() {
        let state = states.entry(*tip).or_insert_with(|| Reachability {
            mask: vec![0_u64; word_count],
            parents: Vec::new(),
            missing: None,
            loaded: false,
        });
        state.mask[index / word_bits] |= 1_u64 << (index % word_bits);
        if queued.insert(*tip) {
            ready.push_back(*tip);
        }
    }

    loop {
        while let Some(oid) = ready.pop_front() {
            queued.remove(&oid);
            let state = states.get_mut(&oid).ok_or_else(|| Error::Git {
                operation: "branches_reachability",
                detail: format!("missing ready commit {oid}"),
            })?;
            let (active_mask, _) = reachability_masks(&state.mask, connections);
            if active_mask.iter().all(|word| *word == 0) {
                if !state.loaded {
                    match repo.find_commit(oid) {
                        Ok(commit) => state.parents = commit.parent_ids().collect(),
                        Err(err) if err.code() == ErrorCode::NotFound => state.missing = Some(err),
                        Err(err) => return Err(git_err("branches_find_commit", err)),
                    }
                    state.loaded = true;
                }
                continue;
            }
            if !state.loaded {
                match repo.find_commit(oid) {
                    Ok(commit) => state.parents = commit.parent_ids().collect(),
                    Err(err) if err.code() == ErrorCode::NotFound => state.missing = Some(err),
                    Err(err) => return Err(git_err("branches_find_commit", err)),
                }
                state.loaded = true;
            }
            let parents = state.parents.clone();
            for parent in parents {
                let state = states.entry(parent).or_insert_with(|| Reachability {
                    mask: vec![0_u64; word_count],
                    parents: Vec::new(),
                    missing: None,
                    loaded: false,
                });
                let mut changed = false;
                for (parent_word, word) in state.mask.iter_mut().zip(&active_mask) {
                    changed |= *parent_word & *word != *word;
                    *parent_word |= *word;
                }
                if changed && queued.insert(parent) {
                    ready.push_back(parent);
                }
            }
        }

        let mut shared: Vec<_> = states.keys().copied().collect();
        while let Some(oid) = shared.pop() {
            let state = states.get(&oid).ok_or_else(|| Error::Git {
                operation: "branches_reachability",
                detail: format!("missing shared commit {oid}"),
            })?;
            let (_, shared_mask) = reachability_masks(&state.mask, connections);
            let parents = state.parents.clone();
            for parent in parents {
                if let Some(state) = states.get_mut(&parent) {
                    let mut changed = false;
                    for (word, shared_word) in state.mask.iter_mut().zip(&shared_mask) {
                        changed |= *word & *shared_word != *shared_word;
                        *word |= *shared_word;
                    }
                    if changed {
                        shared.push(parent);
                        if queued.insert(parent) {
                            ready.push_back(parent);
                        }
                    }
                }
            }
        }
        if ready.is_empty() {
            break;
        }
    }

    Ok(states)
}

fn reachability_masks(
    mask: &[u64],
    connections: &[Vec<(usize, usize, bool)>],
) -> (Vec<u64>, Vec<u64>) {
    let word_bits = u64::BITS as usize;
    let mut active = vec![0; mask.len()];
    let mut shared = vec![0; mask.len()];
    for (word_index, &bits) in mask.iter().enumerate() {
        let mut remaining = bits;
        while remaining != 0 {
            let tip_index = word_index * word_bits + remaining.trailing_zeros() as usize;
            remaining &= remaining - 1;
            for &(_, opposite, _) in &connections[tip_index] {
                let opposite_bit = 1_u64 << (opposite % word_bits);
                if mask[opposite / word_bits] & opposite_bit == 0 {
                    active[word_index] |= 1_u64 << (tip_index % word_bits);
                } else {
                    shared[word_index] |= 1_u64 << (tip_index % word_bits);
                    shared[opposite / word_bits] |= opposite_bit;
                }
            }
        }
    }
    (active, shared)
}
