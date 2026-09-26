use std::collections::{HashMap, VecDeque};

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
    if pairs.is_empty() {
        return Ok(Vec::new());
    }

    let mut indices = HashMap::new();
    let mut tips = Vec::new();
    for &(local, upstream) in pairs {
        for tip in [local, upstream] {
            if let std::collections::hash_map::Entry::Vacant(entry) = indices.entry(tip) {
                entry.insert(tips.len());
                tips.push(tip);
            }
        }
    }

    let word_bits = u64::BITS as usize;
    let word_count = tips.len().div_ceil(word_bits);
    let endpoints: Vec<_> = pairs
        .iter()
        .map(|(local, upstream)| {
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

    let reachability = collect_reachability(repo, &tips, &endpoints, word_count)?;
    let mut signatures = HashMap::new();
    for state in reachability.into_values() {
        if neutral_reachability(&state.mask, &endpoints, word_bits) {
            continue;
        }
        let count = signatures.entry(state.mask).or_insert(0_usize);
        *count = count.checked_add(1).ok_or_else(|| Error::Git {
            operation: "branches_count",
            detail: "commit count overflows".to_string(),
        })?;
    }

    endpoints
        .iter()
        .map(|(local_index, upstream_index)| {
            let mut ahead = 0_usize;
            let mut behind = 0_usize;
            for (mask, count) in &signatures {
                let local_reaches =
                    mask[*local_index / word_bits] & (1_u64 << (*local_index % word_bits)) != 0;
                let upstream_reaches = mask[*upstream_index / word_bits]
                    & (1_u64 << (*upstream_index % word_bits))
                    != 0;
                if local_reaches && !upstream_reaches {
                    ahead = ahead.checked_add(*count).ok_or_else(|| Error::Git {
                        operation: "branches_ahead_count",
                        detail: "commit count overflows".to_string(),
                    })?;
                } else if upstream_reaches && !local_reaches {
                    behind = behind.checked_add(*count).ok_or_else(|| Error::Git {
                        operation: "branches_behind_count",
                        detail: "commit count overflows".to_string(),
                    })?;
                }
            }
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
        .collect()
}

struct Reachability {
    mask: Vec<u64>,
    parents: Option<Vec<Oid>>,
    queued: bool,
    missing: Option<git2::Error>,
}

fn neutral_reachability(mask: &[u64], endpoints: &[(usize, usize)], word_bits: usize) -> bool {
    endpoints.iter().all(|(local, upstream)| {
        let local_reaches = mask[*local / word_bits] & (1_u64 << (*local % word_bits)) != 0;
        let upstream_reaches =
            mask[*upstream / word_bits] & (1_u64 << (*upstream % word_bits)) != 0;
        local_reaches == upstream_reaches
    })
}

fn collect_reachability(
    repo: &Repository,
    tips: &[Oid],
    endpoints: &[(usize, usize)],
    word_count: usize,
) -> Result<HashMap<Oid, Reachability>, Error> {
    let word_bits = u64::BITS as usize;
    let mut states = HashMap::new();
    let mut queue = VecDeque::new();
    let mut neutral_masks = HashMap::new();
    for (index, tip) in tips.iter().enumerate() {
        let state = states.entry(*tip).or_insert_with(|| Reachability {
            mask: vec![0_u64; word_count],
            parents: None,
            queued: false,
            missing: None,
        });
        state.mask[index / word_bits] |= 1_u64 << (index % word_bits);
        if !state.queued {
            state.queued = true;
            queue.push_back(*tip);
        }
    }

    while let Some(oid) = queue.pop_front() {
        let state = states.get_mut(&oid).ok_or_else(|| Error::Git {
            operation: "branches_reachability",
            detail: format!("missing queued commit {oid}"),
        })?;
        state.queued = false;
        let neutral = *neutral_masks
            .entry(state.mask.clone())
            .or_insert_with(|| neutral_reachability(&state.mask, endpoints, word_bits));
        if neutral && state.parents.is_none() {
            continue;
        }
        if state.parents.is_none() {
            match repo.find_commit(oid) {
                Ok(commit) => {
                    state.parents = Some(commit.parent_ids().collect());
                    state.missing = None;
                }
                Err(err) if err.code() == ErrorCode::NotFound => {
                    state.missing = Some(err);
                    continue;
                }
                Err(err) => return Err(git_err("branches_find_commit", err)),
            }
        }
        let parents = state.parents.as_ref().ok_or_else(|| Error::Git {
            operation: "branches_reachability",
            detail: format!("missing parsed parents for {oid}"),
        })?;
        let mask = state.mask.clone();
        let parents = parents.clone();
        for parent in parents {
            let state = states.entry(parent).or_insert_with(|| Reachability {
                mask: vec![0_u64; word_count],
                parents: None,
                queued: false,
                missing: None,
            });
            let mut changed = false;
            for (parent_word, word) in state.mask.iter_mut().zip(&mask) {
                let merged = *parent_word | *word;
                changed |= merged != *parent_word;
                *parent_word = merged;
            }
            if changed && !state.queued {
                state.queued = true;
                queue.push_back(parent);
            }
        }
    }

    for state in states.values_mut() {
        if !neutral_reachability(&state.mask, endpoints, word_bits) {
            if let Some(err) = state.missing.take() {
                return Err(git_err("branches_find_commit", err));
            }
        }
    }
    Ok(states)
}
