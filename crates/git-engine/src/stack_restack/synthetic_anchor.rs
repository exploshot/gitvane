use std::collections::BTreeMap;

use git2::{ErrorCode, Oid, Repository};
use shared_errors::{Error, StackRejection};
use shared_types::{
    StackMergeBaseCollapse, StackMergeDetection, StackMergeKind, StackMergeProviderHint,
    StackSyntheticAnchorVerdict,
};

use super::replay::{line_commits, missing_line, RestackLine, FIRST_PARENT, SINGLE_PARENT};
use crate::repository::git_err;
use crate::stack_graph::rejected;
use crate::stack_merge_detection::StackMergeDetector;

const OPERATION: &str = "stack_restack_synthetic_anchor";
const TRANSPORT_EMPTY: &str = "synthetic anchor transport carries no anchor tree";
const TRANSPORT_OUT_OF_RANGE: &str = "synthetic anchor transport ran past the replayed commits";
const ANCHOR_SLOTS: usize = 1;
const NEXT_COMMIT: usize = 1;

pub(super) struct Anchors<'p> {
    detector: StackMergeDetector,
    trunk_branch: &'p str,
    trunk_tip: Oid,
    resolved: BTreeMap<String, Option<Oid>>,
    collapses: BTreeMap<String, StackMergeBaseCollapse>,
}

impl<'p> Anchors<'p> {
    pub fn open(
        repo_path: &str,
        trunk_branch: &'p str,
        trunk_tip: Oid,
        max_walk_commits: usize,
    ) -> Result<Self, Error> {
        Ok(Self {
            detector: StackMergeDetector::open(repo_path, max_walk_commits)?,
            trunk_branch,
            trunk_tip,
            resolved: BTreeMap::new(),
            collapses: BTreeMap::new(),
        })
    }

    pub fn take_collapses(&mut self) -> BTreeMap<String, StackMergeBaseCollapse> {
        std::mem::take(&mut self.collapses)
    }

    pub fn transport<'c>(
        &mut self,
        repository: &Repository,
        lines: &[RestackLine],
        line: &RestackLine,
        commits: &'c [Oid],
    ) -> Result<Option<Transport<'c>>, Error> {
        Ok(self.anchor(repository, lines, line)?.map(|anchor| Transport::new(commits, anchor)))
    }

    fn anchor(
        &mut self,
        repository: &Repository,
        lines: &[RestackLine],
        line: &RestackLine,
    ) -> Result<Option<Oid>, Error> {
        if let Some(resolved) = self.resolved.get(&line.branch_name) {
            return Ok(*resolved);
        }
        let anchor = if line.parent_branch == self.trunk_branch {
            self.upstream_equivalent(repository, &line.branch_name, line.fork)?
        } else {
            let parent = lines
                .iter()
                .find(|candidate| candidate.branch_name == line.parent_branch)
                .ok_or_else(missing_line)?;
            match self.anchor(repository, lines, parent)? {
                Some(parent_anchor) if line.fork == parent.original_tip => {
                    if let Some(collapse) = self.collapses.get(&parent.branch_name).cloned() {
                        self.collapses.insert(line.branch_name.clone(), collapse);
                    }
                    let commits = line_commits(repository, lines, parent)?;
                    let mut transport = Transport::new(&commits, parent_anchor);
                    transport.tree_after(repository, commits.len())?
                }
                Some(_) | None => None,
            }
        };
        self.resolved.insert(line.branch_name.clone(), anchor);
        Ok(anchor)
    }

    fn upstream_equivalent(
        &mut self,
        repository: &Repository,
        branch_name: &str,
        fork: Oid,
    ) -> Result<Option<Oid>, Error> {
        if fork == self.trunk_tip {
            return Ok(None);
        }
        let split = match repository.merge_base(fork, self.trunk_tip) {
            Ok(split) => split,
            Err(err) if err.code() == ErrorCode::NotFound => return Ok(None),
            Err(err) => return Err(git_err(OPERATION, err)),
        };
        let detection_fork = if split == fork {
            let commit = repository.find_commit(fork).map_err(|err| git_err(OPERATION, err))?;
            if commit.parent_count() == 0 {
                return Ok(None);
            }
            commit.parent_id(0).map_err(|err| git_err(OPERATION, err))?
        } else {
            split
        };
        let fork_oid = fork.to_string();
        let detection = match self.detector.detect(
            &fork_oid,
            &detection_fork.to_string(),
            &self.trunk_tip.to_string(),
            StackMergeProviderHint::Unknown,
        ) {
            Ok(detection) => detection,
            Err(Error::Stack {
                reason: StackRejection::AncestryWalkBoundExceeded { descendant_oid, max_commits },
            }) => {
                return Err(rejected(StackRejection::RestackSyntheticAnchorBoundExceeded {
                    branch_name: branch_name.to_string(),
                    descendant_oid,
                    max_commits,
                }))
            }
            Err(error) => return Err(error),
        };
        let matched = match &detection {
            StackMergeDetection::Merged { merge_kind: StackMergeKind::Squash, matched } => matched,
            // see NGG-404: only squash detection proves tree equivalence.
            StackMergeDetection::Merged { merge_kind: StackMergeKind::Rebase, .. } => {
                self.record_collapse(
                    branch_name,
                    &fork_oid,
                    split,
                    None,
                    StackSyntheticAnchorVerdict::DeclinedUpstreamRebaseMerged,
                );
                return Ok(None);
            }
            StackMergeDetection::Merged { merge_kind: StackMergeKind::MergeCommit, .. } => {
                self.record_collapse(
                    branch_name,
                    &fork_oid,
                    split,
                    None,
                    StackSyntheticAnchorVerdict::DeclinedUpstreamMergeCommitMerged,
                );
                return Ok(None);
            }
            StackMergeDetection::NotMerged => return Ok(None),
            StackMergeDetection::PartiallyMerged { .. } => {
                self.record_collapse(
                    branch_name,
                    &fork_oid,
                    split,
                    None,
                    StackSyntheticAnchorVerdict::DeclinedUpstreamPartiallyMerged,
                );
                return Ok(None);
            }
        };
        let Some(pairing) = matched.iter().find(|pairing| pairing.branch_commit_oid == fork_oid)
        else {
            self.record_collapse(
                branch_name,
                &fork_oid,
                split,
                None,
                StackSyntheticAnchorVerdict::DeclinedForkPatchUnpaired,
            );
            return Ok(None);
        };
        let upstream =
            Oid::from_str(&pairing.upstream_commit_oid).map_err(|err| git_err(OPERATION, err))?;
        if upstream != split {
            self.record_collapse(
                branch_name,
                &fork_oid,
                split,
                Some(upstream),
                StackSyntheticAnchorVerdict::Recovered,
            );
        }
        let commit = repository.find_commit(upstream).map_err(|err| git_err(OPERATION, err))?;
        Ok(Some(commit.tree_id()))
    }

    fn record_collapse(
        &mut self,
        branch_name: &str,
        fork_oid: &str,
        graph_merge_base: Oid,
        recovered: Option<Oid>,
        anchor_verdict: StackSyntheticAnchorVerdict,
    ) {
        self.collapses.insert(
            branch_name.to_string(),
            StackMergeBaseCollapse {
                fork_oid: fork_oid.to_string(),
                graph_merge_base_oid: graph_merge_base.to_string(),
                recovered_anchor_oid: recovered.map(|oid| oid.to_string()),
                anchor_verdict,
            },
        );
    }
}

pub(super) struct Transport<'c> {
    commits: &'c [Oid],
    trees: Vec<Oid>,
    diverged: bool,
}

impl<'c> Transport<'c> {
    fn new(commits: &'c [Oid], anchor: Oid) -> Self {
        Self { commits, trees: vec![anchor], diverged: false }
    }

    pub fn replay(
        &mut self,
        repository: &Repository,
        position: usize,
        base_tree: Oid,
    ) -> Result<Option<Oid>, Error> {
        let Some(before) = self.tree_after(repository, position)? else {
            return Ok(None);
        };
        let Some(after) = self.tree_after(repository, position + NEXT_COMMIT)? else {
            return Ok(None);
        };
        let ancestor = repository.find_tree(before).map_err(|err| git_err(OPERATION, err))?;
        let ours = repository.find_tree(base_tree).map_err(|err| git_err(OPERATION, err))?;
        let theirs = repository.find_tree(after).map_err(|err| git_err(OPERATION, err))?;
        let mut index = repository
            .merge_trees(&ancestor, &ours, &theirs, None)
            .map_err(|err| git_err(OPERATION, err))?;
        if index.has_conflicts() {
            return Ok(None);
        }
        Ok(Some(index.write_tree_to(repository).map_err(|err| git_err(OPERATION, err))?))
    }

    fn tree_after(&mut self, repository: &Repository, count: usize) -> Result<Option<Oid>, Error> {
        while self.trees.len() <= count && !self.diverged {
            let current = *self
                .trees
                .last()
                .ok_or_else(|| Error::Validation { reason: TRANSPORT_EMPTY.to_string() })?;
            let picked = self
                .commits
                .get(self.trees.len() - ANCHOR_SLOTS)
                .ok_or_else(|| Error::Validation { reason: TRANSPORT_OUT_OF_RANGE.to_string() })?;
            match transport_commit(repository, *picked, current)? {
                Some(tree) => self.trees.push(tree),
                None => self.diverged = true,
            }
        }
        Ok(self.trees.get(count).copied())
    }
}

fn transport_commit(
    repository: &Repository,
    picked: Oid,
    current: Oid,
) -> Result<Option<Oid>, Error> {
    let picked = repository.find_commit(picked).map_err(|err| git_err(OPERATION, err))?;
    if picked.parent_count() != SINGLE_PARENT {
        return Ok(None);
    }
    let ancestor = picked
        .parent(FIRST_PARENT)
        .and_then(|parent| parent.tree())
        .map_err(|err| git_err(OPERATION, err))?;
    let ours = repository.find_tree(current).map_err(|err| git_err(OPERATION, err))?;
    let theirs = picked.tree().map_err(|err| git_err(OPERATION, err))?;
    let mut index = repository
        .merge_trees(&ancestor, &ours, &theirs, None)
        .map_err(|err| git_err(OPERATION, err))?;
    if index.has_conflicts() {
        return Ok(None);
    }
    Ok(Some(index.write_tree_to(repository).map_err(|err| git_err(OPERATION, err))?))
}
