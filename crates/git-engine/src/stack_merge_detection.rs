use std::collections::BTreeSet;
use std::ops::RangeInclusive;
use std::path::PathBuf;

use git2::{BranchType, Commit, Diff, ErrorCode, MergeOptions, Oid, Repository, Sort, Tree};
use shared_errors::{Error, StackRejection};
use shared_types::{
    StackEdge, StackMergeDetection, StackMergeKind, StackMergePatchPairing, StackMergeProviderHint,
};

use crate::repository::{git_err, open_repository};
use crate::stack_graph::ValidatedStack;
use crate::validation::{local_branch_name_is_valid, validated_oid};

pub const STACK_MERGE_DETECTION_MAX_COMMITS: usize = 20_000;

const WALK_BOUND_RANGE: RangeInclusive<usize> = 1..=STACK_MERGE_DETECTION_MAX_COMMITS;
const OPERATION: &str = "stack_merge_detection";
const WALK_BOUND_REASON: &str = "stack merge detection walk bound is outside the supported range";
const NON_CANONICAL_OID_REASON: &str = "commit OID must be a full lowercase hex object id";

pub struct StackMergeDetector {
    repository: Repository,
    max_walk_commits: usize,
}

struct BranchCommit {
    oid: Oid,
    message: String,
    patch_id: Option<Oid>,
    paths: BTreeSet<PathBuf>,
    author_name: Vec<u8>,
    author_email: Vec<u8>,
}

impl StackMergeDetector {
    pub fn open(repo_path: &str, max_walk_commits: usize) -> Result<Self, Error> {
        if !WALK_BOUND_RANGE.contains(&max_walk_commits) {
            return Err(Error::Validation { reason: WALK_BOUND_REASON.to_string() });
        }
        Ok(Self { repository: open_repository(repo_path)?, max_walk_commits })
    }

    pub fn detect(
        &self,
        parent_tip_oid: &str,
        fork_oid: &str,
        upstream_tip_oid: &str,
        provider_hint: StackMergeProviderHint,
    ) -> Result<StackMergeDetection, Error> {
        let parent_tip = self.canonical_commit(parent_tip_oid)?;
        let fork = self.canonical_commit(fork_oid)?;
        let upstream_tip = self.canonical_commit(upstream_tip_oid)?;

        if parent_tip == fork {
            return Ok(StackMergeDetection::NotMerged);
        }

        if !self
            .repository
            .graph_descendant_of(parent_tip, fork)
            .map_err(|err| git_err(OPERATION, err))?
        {
            return Err(Error::Stack {
                reason: StackRejection::ForkNotAncestorOfParentTip {
                    fork_oid: fork.to_string(),
                    parent_tip_oid: parent_tip.to_string(),
                },
            });
        }

        if self.is_merged_by_ancestry(parent_tip, upstream_tip)? {
            return Ok(StackMergeDetection::Merged {
                merge_kind: StackMergeKind::MergeCommit,
                matched: Vec::new(),
            });
        }

        let branch_commits = self.branch_commits(parent_tip, fork, &[upstream_tip])?;
        if branch_commits.is_empty() {
            return Ok(StackMergeDetection::NotMerged);
        }
        let upstream_commits = self.branch_commits(upstream_tip, fork, &[])?;

        if let Some(detection) = self.detect_rebase(&branch_commits, &upstream_commits)? {
            return Ok(detection);
        }
        if matches!(provider_hint, StackMergeProviderHint::Rebase) {
            return Ok(StackMergeDetection::NotMerged);
        }
        if let Some(detection) =
            self.detect_squash(fork, parent_tip, &branch_commits, &upstream_commits)?
        {
            return Ok(detection);
        }
        Ok(StackMergeDetection::NotMerged)
    }

    pub fn join_merge_gate(
        &self,
        branch_name: &str,
        secondary_parents: &[(String, String)],
        trunk_tip_oid: &str,
    ) -> Result<(), Error> {
        let trunk_tip = self.canonical_commit(trunk_tip_oid)?;
        let mut unmerged = Vec::new();
        for (parent_branch, parent_tip_oid) in secondary_parents {
            let parent_tip = self.canonical_commit(parent_tip_oid)?;
            if self.is_merged_by_ancestry(parent_tip, trunk_tip)? {
                continue;
            }
            let fork = match self.repository.merge_base(parent_tip, trunk_tip) {
                Ok(fork) => fork,
                Err(err) if err.code() == ErrorCode::NotFound => {
                    unmerged.push(parent_branch.clone());
                    continue;
                }
                Err(err) => return Err(git_err(OPERATION, err)),
            };
            let detection = self.detect(
                &parent_tip.to_string(),
                &fork.to_string(),
                &trunk_tip.to_string(),
                StackMergeProviderHint::Unknown,
            )?;
            if !matches!(detection, StackMergeDetection::Merged { .. }) {
                unmerged.push(parent_branch.clone());
            }
        }
        if unmerged.is_empty() {
            return Ok(());
        }
        Err(Error::Stack {
            reason: StackRejection::JoinMergeGateClosed {
                branch_name: branch_name.to_string(),
                unmerged_secondary_parents: unmerged,
            },
        })
    }

    pub fn validate_reparent_target(
        &self,
        child_branch: &str,
        upstream_branch: &str,
    ) -> Result<(), Error> {
        if upstream_branch.is_empty() {
            return Err(Error::Stack {
                reason: StackRejection::ReparentTargetBranchEmpty {
                    child_branch: child_branch.to_string(),
                },
            });
        }
        let is_valid =
            local_branch_name_is_valid(upstream_branch).map_err(|err| git_err(OPERATION, err))?;
        if !is_valid {
            return Err(Error::Stack {
                reason: StackRejection::ReparentTargetBranchInvalid {
                    child_branch: child_branch.to_string(),
                    upstream_branch: upstream_branch.to_string(),
                },
            });
        }
        match self.repository.find_branch(upstream_branch, BranchType::Local) {
            Ok(_) => Ok(()),
            Err(err) if err.code() == git2::ErrorCode::NotFound => Err(Error::Stack {
                reason: StackRejection::ReparentTargetBranchNotFound {
                    child_branch: child_branch.to_string(),
                    upstream_branch: upstream_branch.to_string(),
                },
            }),
            Err(err) => Err(git_err(OPERATION, err)),
        }
    }

    fn detect_rebase(
        &self,
        branch_commits: &[BranchCommit],
        upstream_commits: &[BranchCommit],
    ) -> Result<Option<StackMergeDetection>, Error> {
        let candidates: Vec<&BranchCommit> =
            branch_commits.iter().filter(|commit| commit.patch_id.is_some()).collect();
        if candidates.is_empty() {
            return Ok(None);
        }
        let mut matched: Vec<StackMergePatchPairing> = Vec::new();
        let mut unmatched: Vec<String> = Vec::new();
        let mut cursor = 0usize;
        for commit in candidates {
            let found = upstream_commits[cursor..].iter().position(|candidate| {
                candidate.patch_id == commit.patch_id
                    && candidate.message == commit.message
                    && candidate.author_name == commit.author_name
                    && candidate.author_email == commit.author_email
            });
            match found {
                Some(offset) => {
                    let absolute = cursor + offset;
                    matched.push(StackMergePatchPairing {
                        branch_commit_oid: commit.oid.to_string(),
                        upstream_commit_oid: upstream_commits[absolute].oid.to_string(),
                    });
                    cursor = absolute + 1;
                }
                None => unmatched.push(commit.oid.to_string()),
            }
        }
        if matched.is_empty() {
            return Ok(None);
        }
        if unmatched.is_empty() {
            return Ok(Some(StackMergeDetection::Merged {
                merge_kind: StackMergeKind::Rebase,
                matched,
            }));
        }
        Ok(Some(StackMergeDetection::PartiallyMerged {
            merge_kind: StackMergeKind::Rebase,
            matched,
            unmatched_branch_commits: unmatched,
        }))
    }

    fn detect_squash(
        &self,
        fork: Oid,
        parent_tip: Oid,
        branch_commits: &[BranchCommit],
        upstream_commits: &[BranchCommit],
    ) -> Result<Option<StackMergeDetection>, Error> {
        let fork_tree = self.tree_of(fork)?;
        let branch_tip_tree = self.tree_of(parent_tip)?;
        let branch_diff = self
            .repository
            .diff_tree_to_tree(Some(&fork_tree), Some(&branch_tip_tree), None)
            .map_err(|err| git_err(OPERATION, err))?;
        if branch_diff.deltas().len() == 0 {
            return Ok(None);
        }
        let branch_paths = diff_paths(&branch_diff);
        let branch_subjects: Vec<&str> = branch_commits
            .iter()
            .map(|commit| subject_line(&commit.message))
            .filter(|subject| !subject.is_empty())
            .collect();

        let merge_options = MergeOptions::new();
        let mut same_shape_candidate: Option<Oid> = None;
        for commit in upstream_commits {
            if commit.patch_id.is_none() {
                continue;
            }
            let upstream_commit = self.find_commit(commit.oid)?;
            if upstream_commit.parent_count() != 1 {
                continue;
            }
            let parent_id = upstream_commit.parent_id(0).map_err(|err| git_err(OPERATION, err))?;
            let parent_tree = self.tree_of(parent_id)?;
            let commit_tree = self.tree_of(commit.oid)?;

            let mut index = self
                .repository
                .merge_trees(&fork_tree, &parent_tree, &branch_tip_tree, Some(&merge_options))
                .map_err(|err| git_err(OPERATION, err))?;
            if !index.has_conflicts() {
                let merged_tree_oid =
                    index.write_tree_to(&self.repository).map_err(|err| git_err(OPERATION, err))?;
                if merged_tree_oid == commit_tree.id() {
                    return Ok(Some(StackMergeDetection::Merged {
                        merge_kind: StackMergeKind::Squash,
                        matched: vec![StackMergePatchPairing {
                            branch_commit_oid: parent_tip.to_string(),
                            upstream_commit_oid: commit.oid.to_string(),
                        }],
                    }));
                }
            }

            if same_shape_candidate.is_none()
                && !branch_subjects.is_empty()
                && commit.paths == branch_paths
            {
                let candidate_message =
                    upstream_commit.message().map_err(|err| git_err(OPERATION, err))?;
                if branch_subjects.iter().all(|subject| candidate_message.contains(subject)) {
                    same_shape_candidate = Some(commit.oid);
                }
            }
        }

        Ok(same_shape_candidate.map(|upstream_oid| StackMergeDetection::PartiallyMerged {
            merge_kind: StackMergeKind::Squash,
            matched: vec![StackMergePatchPairing {
                branch_commit_oid: parent_tip.to_string(),
                upstream_commit_oid: upstream_oid.to_string(),
            }],
            unmatched_branch_commits: branch_commits
                .iter()
                .filter(|commit| commit.oid != parent_tip)
                .map(|commit| commit.oid.to_string())
                .collect(),
        }))
    }

    fn branch_commits(
        &self,
        tip: Oid,
        fork: Oid,
        additional_hidden: &[Oid],
    ) -> Result<Vec<BranchCommit>, Error> {
        if tip == fork {
            return Ok(Vec::new());
        }
        let mut walk = self.repository.revwalk().map_err(|err| git_err(OPERATION, err))?;
        walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
            .map_err(|err| git_err(OPERATION, err))?;
        walk.push(tip).map_err(|err| git_err(OPERATION, err))?;
        walk.hide(fork).map_err(|err| git_err(OPERATION, err))?;
        for hidden in additional_hidden {
            walk.hide(*hidden).map_err(|err| git_err(OPERATION, err))?;
        }
        let mut commits = Vec::new();
        for (visited_count, visited) in walk.enumerate() {
            if visited_count == self.max_walk_commits {
                return Err(Error::Stack {
                    reason: StackRejection::AncestryWalkBoundExceeded {
                        descendant_oid: tip.to_string(),
                        max_commits: self.max_walk_commits,
                    },
                });
            }
            let oid = visited.map_err(|err| git_err(OPERATION, err))?;
            commits.push(self.branch_commit_info(oid)?);
        }
        Ok(commits)
    }

    fn branch_commit_info(&self, oid: Oid) -> Result<BranchCommit, Error> {
        let commit = self.find_commit(oid)?;
        let message = commit.message().map_err(|err| git_err(OPERATION, err))?.to_string();
        let commit_tree = commit.tree().map_err(|err| git_err(OPERATION, err))?;
        let parent_tree = if commit.parent_count() == 0 {
            None
        } else {
            let parent_id = commit.parent_id(0).map_err(|err| git_err(OPERATION, err))?;
            Some(self.tree_of(parent_id)?)
        };
        let diff = self
            .repository
            .diff_tree_to_tree(parent_tree.as_ref(), Some(&commit_tree), None)
            .map_err(|err| git_err(OPERATION, err))?;
        let paths = diff_paths(&diff);
        let patch_id = if diff.deltas().len() == 0 {
            None
        } else {
            Some(diff.patchid(None).map_err(|err| git_err(OPERATION, err))?)
        };
        let author = commit.author();
        Ok(BranchCommit {
            oid,
            message,
            patch_id,
            paths,
            author_name: author.name_bytes().to_vec(),
            author_email: author.email_bytes().to_vec(),
        })
    }

    fn is_merged_by_ancestry(&self, parent_tip: Oid, upstream_tip: Oid) -> Result<bool, Error> {
        if parent_tip == upstream_tip {
            return Ok(true);
        }
        self.repository
            .graph_descendant_of(upstream_tip, parent_tip)
            .map_err(|err| git_err(OPERATION, err))
    }

    fn tree_of(&self, oid: Oid) -> Result<Tree<'_>, Error> {
        self.find_commit(oid)?.tree().map_err(|err| git_err(OPERATION, err))
    }

    fn find_commit(&self, oid: Oid) -> Result<Commit<'_>, Error> {
        self.repository.find_commit(oid).map_err(|err| git_err(OPERATION, err))
    }

    fn canonical_commit(&self, value: &str) -> Result<Oid, Error> {
        let oid = validated_oid(value)?;
        if oid.to_string() != value {
            return Err(Error::Validation { reason: NON_CANONICAL_OID_REASON.to_string() });
        }
        Ok(self.find_commit(oid)?.id())
    }
}

pub fn evaluate_join_merge_gate(
    repo_path: &str,
    validated: &ValidatedStack,
    branch_name: &str,
) -> Result<(), Error> {
    let stack = validated.stack();
    let nodes = validated.ordered_nodes();
    let unknown_branch = |name: &str| Error::Stack {
        reason: StackRejection::JoinGateBranchUnknown { branch_name: name.to_string() },
    };
    if !nodes.iter().any(|node| node.branch_name == branch_name) {
        return Err(unknown_branch(branch_name));
    }
    let secondary_edges: Vec<&StackEdge> = stack
        .edges
        .iter()
        .filter(|edge| edge.child_branch == branch_name && !edge.primary)
        .collect();
    if secondary_edges.is_empty() {
        return Ok(());
    }
    let repository = open_repository(repo_path)?;
    let tip_of = |name: &str| -> Result<String, Error> {
        let observed = {
            let branch = repository
                .find_branch(name, BranchType::Local)
                .map_err(|err| git_err(OPERATION, err))?;
            branch.get().peel_to_commit().map_err(|err| git_err(OPERATION, err))?.id().to_string()
        };
        if name == stack.trunk_branch {
            return Ok(observed);
        }
        let recorded = nodes
            .iter()
            .find(|node| node.branch_name == name)
            .map(|node| node.tip_oid.clone())
            .ok_or_else(|| unknown_branch(name))?;
        if recorded != observed {
            return Err(Error::Stack {
                reason: StackRejection::ExpectedTipMismatch {
                    branch_name: name.to_string(),
                    expected_oid: recorded,
                    observed_oid: observed,
                },
            });
        }
        Ok(observed)
    };
    let secondary_parents: Vec<(String, String)> = secondary_edges
        .iter()
        .map(|edge| Ok((edge.parent_branch.clone(), tip_of(&edge.parent_branch)?)))
        .collect::<Result<Vec<_>, Error>>()?;
    let trunk_tip = tip_of(&stack.trunk_branch)?;
    let detector = StackMergeDetector::open(repo_path, STACK_MERGE_DETECTION_MAX_COMMITS)?;
    detector.join_merge_gate(branch_name, &secondary_parents, &trunk_tip)
}

fn diff_paths(diff: &Diff<'_>) -> BTreeSet<PathBuf> {
    diff.deltas()
        .filter_map(|delta| {
            delta.new_file().path().or_else(|| delta.old_file().path()).map(PathBuf::from)
        })
        .collect()
}

fn subject_line(message: &str) -> &str {
    match message.find('\n') {
        Some(index) => &message[..index],
        None => message,
    }
}

// NGG-371: fork_oid is kept as recorded so a later `rebase --onto`-style
// replay diffs the child against the same base, independent of whether
// that commit still exists upstream (rebase/squash rewrite history).
pub fn reparent_onto_merged_upstream(
    edge: &StackEdge,
    upstream_branch: &str,
    detection: &StackMergeDetection,
) -> Result<StackEdge, Error> {
    if !matches!(detection, StackMergeDetection::Merged { .. }) {
        return Err(Error::Stack {
            reason: StackRejection::ReparentRequiresMergedDetection {
                child_branch: edge.child_branch.clone(),
            },
        });
    }
    if upstream_branch.is_empty() {
        return Err(Error::Stack {
            reason: StackRejection::ReparentTargetBranchEmpty {
                child_branch: edge.child_branch.clone(),
            },
        });
    }
    if upstream_branch == edge.child_branch {
        return Err(Error::Stack {
            reason: StackRejection::ReparentSelfLoop { child_branch: edge.child_branch.clone() },
        });
    }
    Ok(StackEdge {
        child_branch: edge.child_branch.clone(),
        parent_branch: upstream_branch.to_string(),
        fork_oid: edge.fork_oid.clone(),
        primary: edge.primary,
    })
}
