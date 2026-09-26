use std::collections::HashMap;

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
    let mut cached = HashMap::new();
    let mut counts = Vec::with_capacity(pairs.len());
    for &(local, upstream) in pairs {
        if local == upstream {
            counts.push((0, 0));
            continue;
        }
        if let Some(&count) = cached.get(&(local, upstream)) {
            counts.push(count);
            continue;
        }
        let (ahead, behind) = match repo.graph_ahead_behind(local, upstream) {
            Ok(counts) => counts,
            Err(err) if err.code() == ErrorCode::NotFound => {
                let base = repo
                    .merge_base(local, upstream)
                    .map_err(|base_err| git_err("branches_common_base", base_err))?;
                (count_to_base(repo, local, base)?, count_to_base(repo, upstream, base)?)
            }
            Err(err) => return Err(git_err("branches_ahead_behind", err)),
        };
        let ahead = u32::try_from(ahead).map_err(|err| Error::Git {
            operation: "branches_ahead_count",
            detail: err.to_string(),
        })?;
        let behind = u32::try_from(behind).map_err(|err| Error::Git {
            operation: "branches_behind_count",
            detail: err.to_string(),
        })?;
        let count = (ahead, behind);
        cached.insert((local, upstream), count);
        counts.push(count);
    }
    Ok(counts)
}

fn count_to_base(repo: &Repository, tip: Oid, base: Oid) -> Result<usize, Error> {
    let mut walk = repo.revwalk().map_err(|err| git_err("branches_revwalk", err))?;
    walk.push(tip).map_err(|err| git_err("branches_push", err))?;
    walk.hide(base).map_err(|err| git_err("branches_hide", err))?;
    walk.try_fold(0_usize, |count, oid| {
        oid.map_err(|err| git_err("branches_walk", err))?;
        count.checked_add(1).ok_or_else(|| Error::Git {
            operation: "branches_count",
            detail: format!("commit count overflows for tip {tip}"),
        })
    })
}
