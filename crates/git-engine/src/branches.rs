use std::collections::{HashMap, HashSet, VecDeque};

use git2::{Branch, BranchType, ErrorCode, ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{BranchRef, RefKind};

use crate::repository::{git_err, open_repository};

#[derive(Clone, Copy)]
enum Divergence<'a> {
    Skip,
    All,
    Branch(&'a str),
}

impl Divergence<'_> {
    fn wants(self, branch_name: &str) -> bool {
        match self {
            Self::Skip => false,
            Self::All => true,
            Self::Branch(wanted) => wanted == branch_name,
        }
    }
}

pub fn list_branches(repo_path: &str) -> Result<Vec<BranchRef>, Error> {
    list_refs(repo_path, Divergence::All)
}

pub fn list_branch_refs(repo_path: &str) -> Result<Vec<BranchRef>, Error> {
    list_refs(repo_path, Divergence::Skip)
}

pub fn list_branches_with_divergence_of(
    repo_path: &str,
    branch_name: &str,
) -> Result<Vec<BranchRef>, Error> {
    list_refs(repo_path, Divergence::Branch(branch_name))
}

fn list_refs(repo_path: &str, divergence: Divergence) -> Result<Vec<BranchRef>, Error> {
    let repo = open_repository(repo_path)?;

    let mut refs = Vec::new();
    collect_local_branches(&repo, &mut refs, divergence)?;
    collect_remote_branches(&repo, &mut refs)?;
    collect_tags(&repo, &mut refs)?;
    Ok(refs)
}

pub fn list_branch_refs_bounded(repo_path: &str, limit: usize) -> Result<Vec<BranchRef>, Error> {
    let repo = open_repository(repo_path)?;
    let mut refs = Vec::with_capacity(limit);
    collect_local_branch_refs(&repo, &mut refs, limit)?;
    if refs.len() < limit {
        collect_remote_branch_refs(&repo, &mut refs, limit)?;
    }
    Ok(refs)
}

fn collect_local_branch_refs(
    repo: &Repository,
    out: &mut Vec<BranchRef>,
    limit: usize,
) -> Result<(), Error> {
    let branches =
        repo.branches(Some(BranchType::Local)).map_err(|err| git_err("branches_local", err))?;
    for entry in branches.take(limit) {
        let (branch, _) = entry.map_err(|err| git_err("branches_local_next", err))?;
        let Some((name, full_name, target)) = branch_identity(&branch)? else {
            continue;
        };
        out.push(BranchRef {
            name,
            full_name,
            kind: RefKind::LocalBranch,
            remote_name: None,
            target_sha: target.to_string(),
            is_head: branch.is_head(),
            upstream: None,
            ahead: 0,
            behind: 0,
        });
        if out.len() == limit {
            break;
        }
    }
    Ok(())
}

fn collect_remote_branch_refs(
    repo: &Repository,
    out: &mut Vec<BranchRef>,
    limit: usize,
) -> Result<(), Error> {
    let branches =
        repo.branches(Some(BranchType::Remote)).map_err(|err| git_err("branches_remote", err))?;
    for entry in branches.take(limit.saturating_sub(out.len())) {
        let (branch, _) = entry.map_err(|err| git_err("branches_remote_next", err))?;
        let Some((name, full_name, target)) = branch_identity(&branch)? else {
            continue;
        };
        let remote_name = match repo.branch_remote_name(&full_name) {
            Ok(name) => Some(
                name.as_str().map_err(|err| git_err("branch_remote_name_utf8", err))?.to_string(),
            ),
            Err(err) if err.code() == ErrorCode::NotFound => None,
            Err(err) => return Err(git_err("branch_remote_name", err)),
        };
        out.push(BranchRef {
            name,
            full_name,
            kind: RefKind::RemoteBranch,
            remote_name,
            target_sha: target.to_string(),
            is_head: false,
            upstream: None,
            ahead: 0,
            behind: 0,
        });
        if out.len() == limit {
            break;
        }
    }
    Ok(())
}

fn collect_local_branches(
    repo: &Repository,
    out: &mut Vec<BranchRef>,
    divergence: Divergence,
) -> Result<(), Error> {
    let branches =
        repo.branches(Some(BranchType::Local)).map_err(|err| git_err("branches_local", err))?;
    let mut upstream_pairs = Vec::new();

    for entry in branches {
        let (branch, _) = entry.map_err(|err| git_err("branches_local_next", err))?;
        let Some((name, full_name, target)) = branch_identity(&branch)? else {
            continue;
        };

        let (upstream, upstream_target) = local_branch_upstream_info(&branch)?;
        if let Some(upstream_target) = upstream_target
            && divergence.wants(&name)
        {
            upstream_pairs.push((out.len(), target, upstream_target));
        }

        out.push(BranchRef {
            name,
            full_name,
            kind: RefKind::LocalBranch,
            remote_name: None,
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
        let remote_name = match repo.branch_remote_name(&full_name) {
            Ok(name) => Some(
                name.as_str().map_err(|err| git_err("branch_remote_name_utf8", err))?.to_string(),
            ),
            Err(err) if err.code() == ErrorCode::NotFound => None,
            Err(err) => return Err(git_err("branch_remote_name", err)),
        };

        out.push(BranchRef {
            name,
            full_name,
            kind: RefKind::RemoteBranch,
            remote_name,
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
            remote_name: None,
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

    let tips: Vec<_> =
        active.iter().flat_map(|(_, (local, upstream))| [*local, *upstream]).collect();
    let word_bits = u64::BITS as usize;
    let word_count = tips.len().div_ceil(word_bits);
    let endpoints: Vec<_> = (0..active.len()).map(|index| (index * 2, index * 2 + 1)).collect();

    let mut connections = vec![Vec::new(); tips.len()];
    let mut shared_bases: HashMap<Oid, Vec<u64>> = HashMap::new();
    let mut pair_bases = vec![Vec::new(); active.len()];
    let mut incomplete_counts = HashMap::new();
    let mut known_histories = HashMap::new();
    for (pair_index, &(local, upstream)) in endpoints.iter().enumerate() {
        connections[local].push((pair_index, upstream, true));
        connections[upstream].push((pair_index, local, false));
        let bases = match repo.merge_bases(tips[local], tips[upstream]) {
            Ok(bases) => bases,
            Err(err) if err.code() == ErrorCode::NotFound => continue,
            Err(err) if err.code() == ErrorCode::GenericError => {
                for tip in [tips[local], tips[upstream]] {
                    if let std::collections::hash_map::Entry::Vacant(entry) =
                        known_histories.entry(tip)
                    {
                        entry.insert(load_known_history(repo, tip));
                    }
                }
                let local_history =
                    known_histories.get(&tips[local]).ok_or_else(|| Error::Git {
                        operation: "branches_known_history",
                        detail: format!("missing local history {}", tips[local]),
                    })?;
                let upstream_history =
                    known_histories.get(&tips[upstream]).ok_or_else(|| Error::Git {
                        operation: "branches_known_history",
                        detail: format!("missing upstream history {}", tips[upstream]),
                    })?;
                incomplete_counts
                    .insert(pair_index, count_known_difference(local_history, upstream_history)?);
                continue;
            }
            Err(err) => return Err(git_err("branches_merge_bases", err)),
        };
        for base in bases.iter() {
            pair_bases[pair_index].push(*base);
            let mask = shared_bases.entry(*base).or_insert_with(|| vec![0_u64; word_count]);
            for tip in [local, upstream] {
                mask[tip / word_bits] |= 1_u64 << (tip % word_bits);
            }
        }
    }

    let reachability = collect_reachability(
        repo,
        &tips,
        word_count,
        &connections,
        &shared_bases,
        &pair_bases,
        &incomplete_counts,
    )?;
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
        if asymmetric && let Some(err) = missing {
            return Err(git_err("branches_find_commit", err));
        }
    }

    let mut active_counts: Vec<_> = counts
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
    for (pair_index, count) in incomplete_counts {
        let pair = active_counts.get_mut(pair_index).ok_or_else(|| Error::Git {
            operation: "branches_count",
            detail: format!("missing branch pair at index {pair_index}"),
        })?;
        *pair = count;
    }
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

struct KnownHistory {
    reached: HashSet<Oid>,
    missing: HashMap<Oid, git2::Error>,
}

fn load_known_history(repo: &Repository, tip: Oid) -> KnownHistory {
    let mut reached = HashSet::new();
    let mut missing = HashMap::new();
    let mut pending = vec![tip];
    while let Some(oid) = pending.pop() {
        if !reached.insert(oid) {
            continue;
        }
        match repo.find_commit(oid) {
            Ok(commit) => pending.extend(commit.parent_ids()),
            Err(err) => {
                missing.insert(oid, err);
            }
        }
    }
    KnownHistory { reached, missing }
}

fn count_known_difference(
    local: &KnownHistory,
    upstream: &KnownHistory,
) -> Result<(u32, u32), Error> {
    let mut counts = [0_usize; 2];
    for (index, (side, opposite)) in [(local, upstream), (upstream, local)].into_iter().enumerate()
    {
        for oid in side.reached.difference(&opposite.reached) {
            if let Some(err) = side.missing.get(oid) {
                return Err(Error::Git {
                    operation: "branches_find_commit",
                    detail: err.to_string(),
                });
            }
            counts[index] = counts[index].checked_add(1).ok_or_else(|| Error::Git {
                operation: "branches_count",
                detail: "commit count overflows".to_string(),
            })?;
        }
    }
    Ok((
        u32::try_from(counts[0]).map_err(|err| Error::Git {
            operation: "branches_ahead_count",
            detail: err.to_string(),
        })?,
        u32::try_from(counts[1]).map_err(|err| Error::Git {
            operation: "branches_behind_count",
            detail: err.to_string(),
        })?,
    ))
}

fn collect_reachability(
    repo: &Repository,
    tips: &[Oid],
    word_count: usize,
    connections: &[Vec<(usize, usize, bool)>],
    shared_bases: &HashMap<Oid, Vec<u64>>,
    pair_bases: &[Vec<Oid>],
    incomplete_counts: &HashMap<usize, (u32, u32)>,
) -> Result<HashMap<Oid, Reachability>, Error> {
    let word_bits = u64::BITS as usize;
    let mut shared_bases = shared_bases.clone();
    let mut merge_boundaries: HashMap<(Oid, Oid), Vec<Oid>> = HashMap::new();
    let mut states = HashMap::new();
    let mut ready = VecDeque::new();
    let mut queued = HashSet::new();
    for (index, tip) in tips.iter().enumerate() {
        if incomplete_counts.contains_key(&(index / 2)) {
            continue;
        }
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

    while let Some(oid) = ready.pop_front() {
        queued.remove(&oid);
        let state = states.get_mut(&oid).ok_or_else(|| Error::Git {
            operation: "branches_reachability",
            detail: format!("missing ready commit {oid}"),
        })?;
        if let Some(mask) = shared_bases.get(&oid) {
            for (word, shared) in state.mask.iter_mut().zip(mask) {
                *word |= *shared;
            }
        }
        let active = state.mask.iter().enumerate().any(|(word_index, &bits)| {
            let mut remaining = bits;
            while remaining != 0 {
                let tip_index = word_index * word_bits + remaining.trailing_zeros() as usize;
                remaining &= remaining - 1;
                if connections[tip_index].iter().any(|&(_, opposite, _)| {
                    state.mask[opposite / word_bits] & (1_u64 << (opposite % word_bits)) == 0
                }) {
                    return true;
                }
            }
            false
        });
        if !active {
            continue;
        }
        if !state.loaded {
            match repo.find_commit(oid) {
                Ok(commit) => state.parents = commit.parent_ids().collect(),
                Err(err) => state.missing = Some(err),
            }
            state.loaded = true;
        }
        let parents = state.parents.clone();
        let mask = state.mask.clone();
        if parents.len() > 1 {
            for (word_index, &bits) in mask.iter().enumerate() {
                let mut remaining = bits;
                while remaining != 0 {
                    let tip_index = word_index * word_bits + remaining.trailing_zeros() as usize;
                    remaining &= remaining - 1;
                    let pair_index = tip_index / 2;
                    let opposite = tip_index ^ 1;
                    if mask[opposite / word_bits] & (1_u64 << (opposite % word_bits)) != 0 {
                        continue;
                    }
                    for base in &pair_bases[pair_index] {
                        for parent in &parents {
                            let boundaries = match merge_boundaries.entry((*base, *parent)) {
                                std::collections::hash_map::Entry::Occupied(entry) => {
                                    entry.into_mut()
                                }
                                std::collections::hash_map::Entry::Vacant(entry) => {
                                    let bases = match repo.merge_bases(*base, *parent) {
                                        Ok(bases) => bases.iter().copied().collect(),
                                        Err(err) if err.code() == ErrorCode::NotFound => Vec::new(),
                                        Err(err) => {
                                            return Err(git_err("branches_merge_boundary", err));
                                        }
                                    };
                                    entry.insert(bases)
                                }
                            };
                            for &boundary in boundaries.iter() {
                                let boundary_mask = shared_bases
                                    .entry(boundary)
                                    .or_insert_with(|| vec![0_u64; word_count]);
                                for index in [tip_index, opposite] {
                                    boundary_mask[index / word_bits] |=
                                        1_u64 << (index % word_bits);
                                }
                                mark_existing_shared(&mut states, boundary, boundary_mask);
                            }
                        }
                    }
                }
            }
        }
        for parent in parents {
            let state = states.entry(parent).or_insert_with(|| Reachability {
                mask: vec![0_u64; word_count],
                parents: Vec::new(),
                missing: None,
                loaded: false,
            });
            let mut changed = false;
            for (parent_word, word) in state.mask.iter_mut().zip(&mask) {
                changed |= *parent_word & *word != *word;
                *parent_word |= *word;
            }
            if changed && queued.insert(parent) {
                ready.push_back(parent);
            }
        }
    }

    Ok(states)
}

fn mark_existing_shared(states: &mut HashMap<Oid, Reachability>, boundary: Oid, mask: &[u64]) {
    let mut pending = vec![boundary];
    while let Some(oid) = pending.pop() {
        let Some(state) = states.get_mut(&oid) else {
            continue;
        };
        let mut changed = false;
        for (word, shared) in state.mask.iter_mut().zip(mask) {
            changed |= *word & *shared != *shared;
            *word |= *shared;
        }
        if changed {
            pending.extend(&state.parents);
        }
    }
}
