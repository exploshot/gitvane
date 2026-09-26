use std::collections::HashMap;

use git2::{Branch, BranchType, ErrorCode, ObjectType, Oid, Repository, Sort};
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
    let counts = batch_ahead_behind(repo, &pairs)?;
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

fn batch_ahead_behind(repo: &Repository, pairs: &[(Oid, Oid)]) -> Result<Vec<(u32, u32)>, Error> {
    if pairs.is_empty() {
        return Ok(Vec::new());
    }

    let mut tip_indices = HashMap::new();
    let mut tips = Vec::new();
    for (local, upstream) in pairs {
        for tip in [*local, *upstream] {
            if !tip_indices.contains_key(&tip) {
                tip_indices.insert(tip, tips.len());
                tips.push(tip);
            }
        }
    }

    let pair_indices: Vec<_> = pairs
        .iter()
        .map(|(local, upstream)| {
            let local_index = tip_indices.get(local).ok_or_else(|| Error::Git {
                operation: "branches_reachability",
                detail: format!("missing local tip {local}"),
            })?;
            let upstream_index = tip_indices.get(upstream).ok_or_else(|| Error::Git {
                operation: "branches_reachability",
                detail: format!("missing upstream tip {upstream}"),
            })?;
            Ok((*local_index, *upstream_index))
        })
        .collect::<Result<_, Error>>()?;

    let word_bits = u64::BITS as usize;
    let word_count = tips.len().div_ceil(word_bits);
    let mut full_reachability = vec![u64::MAX; word_count];
    let last_word = full_reachability.last_mut().ok_or_else(|| Error::Git {
        operation: "branches_reachability",
        detail: "branch tip set is empty".to_string(),
    })?;
    let last_word_bits = tips.len() % word_bits;
    if last_word_bits != 0 {
        *last_word = (1_u64 << last_word_bits) - 1;
    }
    let mut pending = HashMap::new();
    let mut walk = repo.revwalk().map_err(|err| git_err("branches_revwalk", err))?;
    walk.set_sorting(Sort::TOPOLOGICAL).map_err(|err| git_err("branches_revwalk_sort", err))?;
    for (index, tip) in tips.iter().enumerate() {
        let mut reachability = vec![0_u64; word_count];
        reachability[index / word_bits] |= 1_u64 << (index % word_bits);
        pending.insert(*tip, reachability);
        walk.push(*tip).map_err(|err| git_err("branches_revwalk_push", err))?;
    }

    let mut counts = vec![(0_usize, 0_usize); pairs.len()];
    for entry in walk {
        let oid = entry.map_err(|err| git_err("branches_revwalk_next", err))?;
        let reachability = pending.remove(&oid).ok_or_else(|| Error::Git {
            operation: "branches_reachability",
            detail: format!("missing reachability for commit {oid}"),
        })?;

        if reachability != full_reachability {
            for (index, (local_index, upstream_index)) in pair_indices.iter().enumerate() {
                let local_reaches = reachability[local_index / word_bits]
                    & (1_u64 << (local_index % word_bits))
                    != 0;
                let upstream_reaches = reachability[upstream_index / word_bits]
                    & (1_u64 << (upstream_index % word_bits))
                    != 0;
                if local_reaches && !upstream_reaches {
                    counts[index].0 += 1;
                } else if upstream_reaches && !local_reaches {
                    counts[index].1 += 1;
                }
            }
        }

        let commit = repo.find_commit(oid).map_err(|err| git_err("branches_find_commit", err))?;
        for parent in commit.parent_ids() {
            let parent_reachability =
                pending.entry(parent).or_insert_with(|| vec![0_u64; word_count]);
            for (parent_word, current_word) in parent_reachability.iter_mut().zip(&reachability) {
                *parent_word |= current_word;
            }
        }
    }

    counts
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
        .collect()
}
