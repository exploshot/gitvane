use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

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

const TIP_MASK_BITS: usize = u64::BITS as usize;

struct TipWalk<'repo> {
    repo: &'repo Repository,
    full_mask: Vec<u64>,
    masks: HashMap<Oid, Vec<u64>>,
    parents: HashMap<Oid, Vec<Oid>>,
    queue: BinaryHeap<(i64, Reverse<u64>, Oid)>,
    queued: HashMap<Oid, bool>,
    open: usize,
    sequence: u64,
}

impl<'repo> TipWalk<'repo> {
    fn new(repo: &'repo Repository, tip_count: usize) -> Self {
        let mask_words = tip_count.div_ceil(TIP_MASK_BITS);
        let full_mask = (0..mask_words)
            .map(|word_index| {
                let bits = tip_count - word_index * TIP_MASK_BITS;
                if bits >= TIP_MASK_BITS {
                    u64::MAX
                } else {
                    (1_u64 << bits) - 1
                }
            })
            .collect();
        Self {
            repo,
            full_mask,
            masks: HashMap::new(),
            parents: HashMap::new(),
            queue: BinaryHeap::new(),
            queued: HashMap::new(),
            open: 0,
            sequence: 0,
        }
    }

    fn is_full(&self, mask: &[u64]) -> bool {
        mask == self.full_mask.as_slice()
    }

    fn merge(&mut self, oid: Oid, bits: &[u64]) -> Result<(), Error> {
        let mut pending = vec![(oid, bits.to_vec())];
        while let Some((oid, bits)) = pending.pop() {
            let empty = vec![0; self.full_mask.len()];
            let mask = self.masks.entry(oid).or_insert(empty);
            let before = mask.clone();
            for (target, source) in mask.iter_mut().zip(&bits) {
                *target |= source;
            }
            if *mask == before {
                continue;
            }
            let merged = mask.clone();
            let full = self.is_full(&merged);
            if let Some(parents) = self.parents.get(&oid) {
                pending.extend(parents.iter().map(|parent| (*parent, merged.clone())));
                continue;
            }
            match self.queued.get(&oid).copied() {
                Some(was_full) => {
                    if !was_full && full {
                        self.open -= 1;
                        self.queued.insert(oid, true);
                    }
                }
                None => self.enqueue(oid, full)?,
            }
        }
        Ok(())
    }

    fn enqueue(&mut self, oid: Oid, full: bool) -> Result<(), Error> {
        let commit = self.repo.find_commit(oid).map_err(|err| git_err("branches_commit", err))?;
        self.sequence += 1;
        self.queue.push((commit.time().seconds(), Reverse(self.sequence), oid));
        self.queued.insert(oid, full);
        if !full {
            self.open += 1;
        }
        Ok(())
    }

    fn run(&mut self) -> Result<(), Error> {
        while self.open > 0 {
            let Some((_, _, oid)) = self.queue.pop() else {
                return Err(Error::Git {
                    operation: "branches_walk",
                    detail: format!("{} open commits missing from the walk queue", self.open),
                });
            };
            let full = self.queued.remove(&oid).ok_or_else(|| Error::Git {
                operation: "branches_walk",
                detail: format!("dequeued commit {oid} was not queued"),
            })?;
            if !full {
                self.open -= 1;
            }
            let commit =
                self.repo.find_commit(oid).map_err(|err| git_err("branches_commit", err))?;
            let parents: Vec<Oid> = commit.parent_ids().collect();
            self.parents.insert(oid, parents.clone());
            let mask = self.masks.get(&oid).cloned().ok_or_else(|| Error::Git {
                operation: "branches_reachability",
                detail: format!("missing reachability for commit {oid}"),
            })?;
            for parent in parents {
                self.merge(parent, &mask)?;
            }
        }
        Ok(())
    }
}

fn batched_ahead_behind(repo: &Repository, pairs: &[(Oid, Oid)]) -> Result<Vec<(u32, u32)>, Error> {
    let mut tips = Vec::new();
    let mut tip_indices = HashMap::new();
    for &(local, upstream) in pairs {
        if local == upstream {
            continue;
        }
        for oid in [local, upstream] {
            if let std::collections::hash_map::Entry::Vacant(entry) = tip_indices.entry(oid) {
                entry.insert(tips.len());
                tips.push(oid);
            }
        }
    }
    if tips.is_empty() {
        return Ok(vec![(0, 0); pairs.len()]);
    }

    let mut walk = TipWalk::new(repo, tips.len());
    for (index, oid) in tips.iter().copied().enumerate() {
        let mut bits = vec![0; walk.full_mask.len()];
        bits[index / TIP_MASK_BITS] |= 1 << (index % TIP_MASK_BITS);
        walk.merge(oid, &bits)?;
    }
    walk.run()?;

    let pair_indices: Vec<_> = pairs
        .iter()
        .map(|(local, upstream)| {
            if local == upstream {
                return Ok(None);
            }
            let local_index = tip_indices.get(local).copied().ok_or_else(|| Error::Git {
                operation: "branches_tip_index",
                detail: format!("missing local tip {local}"),
            })?;
            let upstream_index = tip_indices.get(upstream).copied().ok_or_else(|| Error::Git {
                operation: "branches_tip_index",
                detail: format!("missing upstream tip {upstream}"),
            })?;
            Ok(Some((local_index, upstream_index)))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let mut counts = vec![(0_u32, 0_u32); pairs.len()];
    for (oid, mask) in &walk.masks {
        if walk.is_full(mask) {
            continue;
        }
        for (indices, (ahead, behind)) in pair_indices.iter().zip(&mut counts) {
            let Some((local, upstream)) = indices else {
                continue;
            };
            let local_reaches =
                mask[*local / TIP_MASK_BITS] & (1_u64 << (*local % TIP_MASK_BITS)) != 0;
            let upstream_reaches =
                mask[*upstream / TIP_MASK_BITS] & (1_u64 << (*upstream % TIP_MASK_BITS)) != 0;
            if local_reaches && !upstream_reaches {
                *ahead = ahead.checked_add(1).ok_or_else(|| Error::Git {
                    operation: "branches_ahead_count",
                    detail: format!("ahead count overflows for commit {oid}"),
                })?;
            } else if upstream_reaches && !local_reaches {
                *behind = behind.checked_add(1).ok_or_else(|| Error::Git {
                    operation: "branches_behind_count",
                    detail: format!("behind count overflows for commit {oid}"),
                })?;
            }
        }
    }
    Ok(counts)
}
