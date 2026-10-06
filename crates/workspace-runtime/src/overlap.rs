use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{
    ChangedFileRanges, ChangedLineRange, OverlapRelation, OverlapTruncated, OverlapUnavailable,
    OverlapUnavailableReason, Stack, Worktree, WorktreeOverlap, WorktreeOverlapReport,
};

const MAX_ACTIVE_WORKTREES: usize = 128;
const INVALID_WORKTREE: &str = "worktree is not registered with the repository";
const GENERATION_ENCODING: &str = "overlap generation cannot be encoded";

#[derive(Default)]
pub struct OverlapIndex {
    previous: Option<WorktreeOverlapReport>,
}

impl OverlapIndex {
    pub fn evaluate(
        &mut self,
        repo_path: &str,
        worktrees: &[Worktree],
        stacks: &[Stack],
    ) -> Result<WorktreeOverlapReport, Error> {
        if worktrees.len() > MAX_ACTIVE_WORKTREES {
            return Err(Error::Validation {
                reason: "active worktree count exceeds the overlap bound".to_owned(),
            });
        }
        let registered: BTreeMap<String, Worktree> = git_engine::list_worktrees(repo_path)?
            .into_iter()
            .map(|worktree| (worktree.path.clone(), worktree))
            .collect();
        for worktree in worktrees {
            if !registered
                .get(&worktree.path)
                .is_some_and(|record| record.branch_name == worktree.branch_name)
            {
                return Err(Error::Validation { reason: INVALID_WORKTREE.to_owned() });
            }
        }
        let mut overlaps = Vec::new();
        let mut changes = BTreeMap::new();
        let mut unavailable = Vec::new();
        let mut branch_heads = BTreeMap::new();
        for owner in worktrees {
            let reason = if !Path::new(&owner.path).exists() {
                Some(OverlapUnavailableReason::Missing)
            } else if owner.unavailable_reason.is_some() {
                Some(OverlapUnavailableReason::CannotOpen)
            } else if owner.branch_name.is_none() {
                Some(OverlapUnavailableReason::MissingBranch)
            } else {
                None
            };
            if let Some(reason) = reason {
                unavailable.push(OverlapUnavailable { owner: owner.path.clone(), reason });
                continue;
            }
            let Some(branch) = &owner.branch_name else {
                continue;
            };
            let target = format!("refs/heads/{branch}");
            match git_engine::resolve_revision(repo_path, &target) {
                Ok(head) => {
                    branch_heads.insert(owner.path.clone(), head);
                }
                Err(_) => mark_unavailable(owner, &mut unavailable),
            }
        }
        let mut base: Option<String> = None;
        for owner in worktrees {
            let Some(head) = branch_heads.get(&owner.path) else {
                continue;
            };
            match &base {
                None => base = Some(head.clone()),
                Some(current) => match git_engine::resolve_merge_base(repo_path, current, head) {
                    Ok(common) => base = Some(common),
                    Err(_) => mark_unavailable(owner, &mut unavailable),
                },
            }
        }
        let mut truncated = BTreeMap::<String, OverlapTruncated>::new();
        if let Some(base) = &base {
            for owner in worktrees {
                if !branch_heads.contains_key(&owner.path)
                    || unavailable.iter().any(|entry| entry.owner == owner.path)
                {
                    continue;
                }
                if let Some(files) = load(owner, base, &mut unavailable) {
                    record_truncation(&owner.path, &files, &mut truncated);
                    changes.insert(owner.path.clone(), files);
                }
            }
        }
        let mut seen = BTreeSet::new();
        for (position, left) in worktrees.iter().enumerate() {
            for right in worktrees.iter().skip(position + 1) {
                if left.path == right.path {
                    continue;
                }
                let pair = if left.path < right.path { (left, right) } else { (right, left) };
                if !seen.insert((pair.0.path.clone(), pair.1.path.clone())) {
                    continue;
                }
                let relation = relation(pair.0, pair.1, stacks);
                let (Some(left_files), Some(right_files)) =
                    (changes.get(&pair.0.path), changes.get(&pair.1.path))
                else {
                    continue;
                };
                for left_file in &left_files.files {
                    for right_file in &right_files.files {
                        if left_file.path != right_file.path {
                            continue;
                        }
                        let (left_ranges, right_ranges) = intersecting(left_file, right_file);
                        if !left_ranges.is_empty()
                            || !right_ranges.is_empty()
                            || left_file.whole_file
                            || right_file.whole_file
                        {
                            overlaps.push(WorktreeOverlap {
                                left_owner: pair.0.path.clone(),
                                right_owner: pair.1.path.clone(),
                                path: left_file.path.clone(),
                                left_ranges,
                                right_ranges,
                                whole_file: left_file.whole_file || right_file.whole_file,
                                relation,
                            });
                        }
                    }
                }
            }
        }
        overlaps.sort_by(|a, b| {
            (&a.left_owner, &a.right_owner, &a.path).cmp(&(&b.left_owner, &b.right_owner, &b.path))
        });
        unavailable.sort_by(|a, b| a.owner.cmp(&b.owner));
        unavailable.dedup_by(|a, b| a.owner == b.owner);
        let truncated: Vec<_> = truncated.into_values().collect();
        let bytes = serde_json::to_vec(&(&changes, &overlaps, &unavailable, &truncated))
            .map_err(|_| Error::Validation { reason: GENERATION_ENCODING.to_owned() })?;
        let generation = format!("{:x}", Sha256::digest(bytes));
        if let Some(previous) = &self.previous {
            if previous.generation == generation {
                return Ok(previous.clone());
            }
        }
        let report = WorktreeOverlapReport { generation, overlaps, unavailable, truncated };
        self.previous = Some(report.clone());
        Ok(report)
    }
}

fn relation(left: &Worktree, right: &Worktree, stacks: &[Stack]) -> OverlapRelation {
    let (Some(left), Some(right)) = (&left.branch_name, &right.branch_name) else {
        return OverlapRelation::Unrelated;
    };
    let mut result = OverlapRelation::Unrelated;
    for stack in stacks {
        for (child, parent) in [(left.as_str(), right.as_str()), (right.as_str(), left.as_str())] {
            if stack
                .edges
                .iter()
                .any(|edge| edge.child_branch == child && edge.parent_branch == parent)
            {
                if stack.edges.iter().filter(|edge| edge.child_branch == child).count() > 1 {
                    return OverlapRelation::JoinParent;
                }
                result = OverlapRelation::ParentChild;
            }
        }
        if result == OverlapRelation::Unrelated
            && stack.edges.iter().any(|first| {
                first.child_branch == left.as_str()
                    && stack.edges.iter().any(|second| {
                        second.child_branch == right.as_str()
                            && first.parent_branch == second.parent_branch
                    })
            })
        {
            result = OverlapRelation::Sibling;
        }
    }
    result
}

fn load(
    owner: &Worktree,
    base: &str,
    unavailable: &mut Vec<OverlapUnavailable>,
) -> Option<shared_types::WorktreeChangedRanges> {
    if owner.unavailable_reason.is_some() {
        return None;
    }
    if !Path::new(&owner.path).exists() {
        unavailable.push(OverlapUnavailable {
            owner: owner.path.clone(),
            reason: OverlapUnavailableReason::Missing,
        });
        return None;
    }
    match git_engine::changed_ranges(&owner.path, base) {
        Ok(files) => Some(files),
        Err(_) => {
            mark_unavailable(owner, unavailable);
            None
        }
    }
}

fn mark_unavailable(owner: &Worktree, unavailable: &mut Vec<OverlapUnavailable>) {
    let reason = if Path::new(&owner.path).exists() {
        OverlapUnavailableReason::CannotOpen
    } else {
        OverlapUnavailableReason::Missing
    };
    unavailable.push(OverlapUnavailable { owner: owner.path.clone(), reason });
}

fn record_truncation(
    owner: &str,
    files: &shared_types::WorktreeChangedRanges,
    truncated: &mut BTreeMap<String, OverlapTruncated>,
) {
    let paths: Vec<_> = files
        .files
        .iter()
        .filter(|file| file.ranges_truncated)
        .map(|file| file.path.clone())
        .collect();
    if files.files_truncated || !paths.is_empty() {
        let entry = truncated.entry(owner.to_owned()).or_insert_with(|| OverlapTruncated {
            owner: owner.to_owned(),
            files: false,
            paths: Vec::new(),
        });
        entry.files |= files.files_truncated;
        entry.paths.extend(paths);
        entry.paths.sort();
        entry.paths.dedup();
    }
}

fn intersecting(
    left: &ChangedFileRanges,
    right: &ChangedFileRanges,
) -> (Vec<ChangedLineRange>, Vec<ChangedLineRange>) {
    if left.whole_file || right.whole_file {
        return (left.ranges.clone(), right.ranges.clone());
    }
    let mut left_hits = BTreeSet::new();
    let mut right_hits = BTreeSet::new();
    for left_range in &left.ranges {
        for right_range in &right.ranges {
            if left_range.start < right_range.end && right_range.start < left_range.end {
                left_hits.insert((left_range.start, left_range.end));
                right_hits.insert((right_range.start, right_range.end));
            }
        }
    }
    (
        left_hits.into_iter().map(|(start, end)| ChangedLineRange { start, end }).collect(),
        right_hits.into_iter().map(|(start, end)| ChangedLineRange { start, end }).collect(),
    )
}
