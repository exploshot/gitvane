use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use git2::{BranchType, Commit, Diff, ErrorCode, Index, MergeOptions, Oid, Repository, Sort, Tree};
use shared_errors::{Error, StackRejection};
use shared_types::{
    StackEdge, StackMergeDetection, StackMergeKind, StackMergePatchPairing, StackMergeProviderHint,
};

use crate::repository::{git_err, open_repository};
use crate::stack_graph::{JoinSecondaryParent, ValidatedStack};
use crate::validation::{local_branch_name_is_valid, validated_oid};

pub const STACK_MERGE_DETECTION_MAX_COMMITS: usize = 20_000;

const WALK_BOUND_RANGE: RangeInclusive<usize> = 1..=STACK_MERGE_DETECTION_MAX_COMMITS;
const OPERATION: &str = "stack_merge_detection";
const WALK_BOUND_REASON: &str = "stack merge detection walk bound is outside the supported range";
const NON_CANONICAL_OID_REASON: &str = "commit OID must be a full lowercase hex object id";
const NON_UTF8_PATH_REASON: &str = "a changed file path is not valid UTF-8 and cannot be reported";
const MEMPACK_BACKEND_PRIORITY: i32 = 1_000;
const COMMIT_INFO_CACHE_CAPACITY: usize = STACK_MERGE_DETECTION_MAX_COMMITS;
const CANONICAL_OID_LENGTH: usize = 40;

pub struct StackMergeDetector {
    repository: Repository,
    max_walk_commits: usize,
    commit_info_cache: RefCell<BTreeMap<Oid, Rc<BranchCommit>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkedCommit {
    pub oid: String,
    pub subject: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundedCommitWalk {
    Complete { commits: Vec<WalkedCommit> },
    BoundExceeded { max_commits: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpstreamContentContainment {
    NoContribution,
    Contained { branch_paths: Vec<String> },
    Divergent { unmerged_paths: Vec<String> },
    Conflicted { conflicting_paths: Vec<String> },
}

pub struct UpstreamHistory {
    tip: Oid,
    fork: Oid,
    commits: Vec<Rc<BranchCommit>>,
}

impl UpstreamHistory {
    pub fn commits_touching_paths(&self, paths: &[String]) -> Result<Vec<WalkedCommit>, Error> {
        let wanted = paths.iter().map(String::as_str).collect::<BTreeSet<&str>>();
        self.commits
            .iter()
            .filter(|commit| commit.paths.iter().any(|path| path_is_wanted(path, &wanted)))
            .map(|commit| walked_commit(commit))
            .collect()
    }
}

pub enum PreparedUpstreamHistory {
    Complete(UpstreamHistory),
    BoundExceeded { max_commits: usize },
}

enum BoundedBranchCommits {
    Complete(Vec<Rc<BranchCommit>>),
    BoundExceeded,
}

enum AncestryOutcome {
    Decided(StackMergeDetection),
    NeedsContent(Vec<Rc<BranchCommit>>),
}

enum ReparentParentTip {
    Live(Oid),
    Recorded(Oid),
}

impl ReparentParentTip {
    fn oid(&self) -> Oid {
        match self {
            Self::Live(oid) | Self::Recorded(oid) => *oid,
        }
    }

    fn is_recorded(&self) -> bool {
        matches!(self, Self::Recorded(_))
    }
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
        let repository = open_repository(repo_path)?;
        redirect_object_writes_to_memory(&repository)?;
        Ok(Self { repository, max_walk_commits, commit_info_cache: RefCell::new(BTreeMap::new()) })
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
        let branch_commits = match self.branch_content_since_fork(parent_tip, fork, upstream_tip)? {
            AncestryOutcome::Decided(detection) => return Ok(detection),
            AncestryOutcome::NeedsContent(commits) => commits,
        };
        let upstream_commits = self.branch_commits(upstream_tip, fork, &[])?;
        self.content_detection(fork, parent_tip, &branch_commits, &upstream_commits, provider_hint)
    }

    pub fn upstream_history(
        &self,
        upstream_tip_oid: &str,
        fork_oid: &str,
    ) -> Result<PreparedUpstreamHistory, Error> {
        let tip = self.canonical_commit(upstream_tip_oid)?;
        let fork = self.canonical_commit(fork_oid)?;
        if tip == fork {
            return Ok(PreparedUpstreamHistory::Complete(UpstreamHistory {
                tip,
                fork,
                commits: Vec::new(),
            }));
        }
        match self.walk_commits(tip, &[fork])? {
            BoundedBranchCommits::Complete(commits) => {
                Ok(PreparedUpstreamHistory::Complete(UpstreamHistory { tip, fork, commits }))
            }
            BoundedBranchCommits::BoundExceeded => {
                Ok(PreparedUpstreamHistory::BoundExceeded { max_commits: self.max_walk_commits })
            }
        }
    }

    pub fn detect_with_history(
        &self,
        parent_tip_oid: &str,
        history: &UpstreamHistory,
        provider_hint: StackMergeProviderHint,
    ) -> Result<StackMergeDetection, Error> {
        let parent_tip = self.canonical_commit(parent_tip_oid)?;
        let branch_commits =
            match self.branch_content_since_fork(parent_tip, history.fork, history.tip)? {
                AncestryOutcome::Decided(detection) => return Ok(detection),
                AncestryOutcome::NeedsContent(commits) => commits,
            };
        self.content_detection(
            history.fork,
            parent_tip,
            &branch_commits,
            &history.commits,
            provider_hint,
        )
    }

    fn branch_content_since_fork(
        &self,
        parent_tip: Oid,
        fork: Oid,
        upstream_tip: Oid,
    ) -> Result<AncestryOutcome, Error> {
        if parent_tip == fork {
            return Ok(AncestryOutcome::Decided(StackMergeDetection::NotMerged));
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
            return Ok(AncestryOutcome::Decided(StackMergeDetection::Merged {
                merge_kind: StackMergeKind::MergeCommit,
                matched: Vec::new(),
            }));
        }

        let branch_commits = self.branch_commits(parent_tip, fork, &[upstream_tip])?;
        if branch_commits.is_empty() {
            return Ok(AncestryOutcome::Decided(StackMergeDetection::NotMerged));
        }
        Ok(AncestryOutcome::NeedsContent(branch_commits))
    }

    fn content_detection(
        &self,
        fork: Oid,
        parent_tip: Oid,
        branch_commits: &[Rc<BranchCommit>],
        upstream_commits: &[Rc<BranchCommit>],
        provider_hint: StackMergeProviderHint,
    ) -> Result<StackMergeDetection, Error> {
        if let Some(detection) = self.detect_rebase(branch_commits, upstream_commits)? {
            return Ok(detection);
        }
        if matches!(provider_hint, StackMergeProviderHint::Rebase) {
            return Ok(StackMergeDetection::NotMerged);
        }
        if let Some(detection) =
            self.detect_squash(fork, parent_tip, branch_commits, upstream_commits)?
        {
            return Ok(detection);
        }
        Ok(StackMergeDetection::NotMerged)
    }

    pub fn unmerged_secondary_parents(
        &self,
        secondary_parents: &[JoinSecondaryParent],
        trunk_tip_oid: &str,
    ) -> Result<Vec<String>, Error> {
        let trunk_tip = self.canonical_commit(trunk_tip_oid)?;
        let mut unmerged = Vec::new();
        for parent in secondary_parents {
            let parent_tip = self.canonical_commit(&parent.tip_oid)?;
            if self.is_merged_by_ancestry(parent_tip, trunk_tip)? {
                continue;
            }
            let fork = match self.repository.merge_base(parent_tip, trunk_tip) {
                Ok(fork) => fork,
                Err(err) if err.code() == ErrorCode::NotFound => {
                    unmerged.push(parent.branch_name.clone());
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
                unmerged.push(parent.branch_name.clone());
            }
        }
        Ok(unmerged)
    }

    pub fn join_merge_gate(
        &self,
        branch_name: &str,
        secondary_parents: &[JoinSecondaryParent],
        trunk_tip_oid: &str,
    ) -> Result<(), Error> {
        let unmerged = self.unmerged_secondary_parents(secondary_parents, trunk_tip_oid)?;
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

    // see NGG-428: the caller's detection is data, not a verdict; the gate is
    // this fresh read of the repository, and a disagreeing claim refuses.
    pub fn verified_reparent_detection(
        &self,
        edge: &StackEdge,
        upstream_branch: &str,
        recorded_parent_tip_oid: &str,
        claimed: &StackMergeDetection,
    ) -> Result<StackMergeDetection, Error> {
        let parent_tip = self.reparent_parent_tip(edge, recorded_parent_tip_oid)?;
        let observed = self.observed_reparent_detection(parent_tip.oid(), upstream_branch)?;
        if parent_tip.is_recorded() && !matches!(observed, StackMergeDetection::Merged { .. }) {
            return Err(Error::Stack {
                reason: StackRejection::ReparentParentBranchGoneUnmerged {
                    child_branch: edge.child_branch.clone(),
                    parent_branch: edge.parent_branch.clone(),
                    recorded_tip_oid: recorded_parent_tip_oid.to_string(),
                    upstream_branch: upstream_branch.to_string(),
                },
            });
        }
        if std::mem::discriminant(&observed) != std::mem::discriminant(claimed) {
            return Err(Error::Stack {
                reason: StackRejection::ReparentDetectionMismatch {
                    child_branch: edge.child_branch.clone(),
                    parent_branch: edge.parent_branch.clone(),
                },
            });
        }
        Ok(observed)
    }

    // see NGG-428: a live ref outranks the caller's recorded tip, which is
    // consulted only once the branch is gone and only as far as this
    // repository can confirm it.
    fn reparent_parent_tip(
        &self,
        edge: &StackEdge,
        recorded_parent_tip_oid: &str,
    ) -> Result<ReparentParentTip, Error> {
        match self.repository.find_branch(&edge.parent_branch, BranchType::Local) {
            Ok(branch) => branch
                .get()
                .peel_to_commit()
                .map(|commit| ReparentParentTip::Live(commit.id()))
                .map_err(|err| git_err(OPERATION, err)),
            Err(err) if err.code() == ErrorCode::NotFound => self
                .verified_recorded_parent_tip(edge, recorded_parent_tip_oid)
                .map(ReparentParentTip::Recorded),
            Err(err) => Err(git_err(OPERATION, err)),
        }
    }

    fn verified_recorded_parent_tip(
        &self,
        edge: &StackEdge,
        recorded_parent_tip_oid: &str,
    ) -> Result<Oid, Error> {
        let unverifiable = || Error::Stack {
            reason: StackRejection::ReparentRecordedParentTipUnverifiable {
                child_branch: edge.child_branch.clone(),
                parent_branch: edge.parent_branch.clone(),
                recorded_tip_oid: recorded_parent_tip_oid.to_string(),
            },
        };
        if !is_canonical_oid_text(recorded_parent_tip_oid) {
            return Err(unverifiable());
        }
        let oid = Oid::from_str(recorded_parent_tip_oid).map_err(|err| git_err(OPERATION, err))?;
        match self.repository.find_commit(oid) {
            Ok(commit) => Ok(commit.id()),
            Err(err) if err.code() == ErrorCode::NotFound => Err(unverifiable()),
            Err(err) => Err(git_err(OPERATION, err)),
        }
    }

    fn observed_reparent_detection(
        &self,
        parent_tip: Oid,
        upstream_branch: &str,
    ) -> Result<StackMergeDetection, Error> {
        let upstream_tip = self.branch_tip(upstream_branch)?;
        if self.is_merged_by_ancestry(parent_tip, upstream_tip)? {
            return Ok(StackMergeDetection::Merged {
                merge_kind: StackMergeKind::MergeCommit,
                matched: Vec::new(),
            });
        }
        let fork = match self.repository.merge_base(parent_tip, upstream_tip) {
            Ok(fork) => fork,
            Err(err) if err.code() == ErrorCode::NotFound => {
                return Ok(StackMergeDetection::NotMerged)
            }
            Err(err) => return Err(git_err(OPERATION, err)),
        };
        self.detect(
            &parent_tip.to_string(),
            &fork.to_string(),
            &upstream_tip.to_string(),
            StackMergeProviderHint::Unknown,
        )
    }

    fn branch_tip(&self, branch_name: &str) -> Result<Oid, Error> {
        let branch = match self.repository.find_branch(branch_name, BranchType::Local) {
            Ok(branch) => branch,
            Err(err) if err.code() == ErrorCode::NotFound => {
                return Err(Error::GitRefNotFound {
                    operation: OPERATION,
                    git_ref: branch_name.to_string(),
                })
            }
            Err(err) => return Err(git_err(OPERATION, err)),
        };
        branch
            .get()
            .peel_to_commit()
            .map(|commit| commit.id())
            .map_err(|err| git_err(OPERATION, err))
    }

    fn detect_rebase(
        &self,
        branch_commits: &[Rc<BranchCommit>],
        upstream_commits: &[Rc<BranchCommit>],
    ) -> Result<Option<StackMergeDetection>, Error> {
        let candidates: Vec<&BranchCommit> = branch_commits
            .iter()
            .map(Rc::as_ref)
            .filter(|commit| commit.patch_id.is_some())
            .collect();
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
        branch_commits: &[Rc<BranchCommit>],
        upstream_commits: &[Rc<BranchCommit>],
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
            if commit.paths.is_empty() || commit.paths.is_disjoint(&branch_paths) {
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

    pub fn bounded_commits_between(
        &self,
        tip_oid: &str,
        excluded_oids: &[String],
    ) -> Result<BoundedCommitWalk, Error> {
        let tip = self.canonical_commit(tip_oid)?;
        let mut hidden = Vec::with_capacity(excluded_oids.len());
        for excluded in excluded_oids {
            hidden.push(self.canonical_commit(excluded)?);
        }
        if hidden.contains(&tip) {
            return Ok(BoundedCommitWalk::Complete { commits: Vec::new() });
        }
        match self.walk_commits(tip, &hidden)? {
            BoundedBranchCommits::Complete(commits) => {
                let walked = commits.iter().map(|commit| walked_commit(commit)).collect::<Result<
                    Vec<WalkedCommit>,
                    Error,
                >>(
                )?;
                Ok(BoundedCommitWalk::Complete { commits: walked })
            }
            BoundedBranchCommits::BoundExceeded => {
                Ok(BoundedCommitWalk::BoundExceeded { max_commits: self.max_walk_commits })
            }
        }
    }

    pub fn upstream_content_containment(
        &self,
        branch_tip_oid: &str,
        fork_oid: &str,
        upstream_tip_oid: &str,
    ) -> Result<UpstreamContentContainment, Error> {
        let branch_tip = self.canonical_commit(branch_tip_oid)?;
        let fork = self.canonical_commit(fork_oid)?;
        let upstream_tip = self.canonical_commit(upstream_tip_oid)?;
        let fork_tree = self.tree_of(fork)?;
        let branch_tree = self.tree_of(branch_tip)?;
        let upstream_tree = self.tree_of(upstream_tip)?;
        let branch_diff = self
            .repository
            .diff_tree_to_tree(Some(&fork_tree), Some(&branch_tree), None)
            .map_err(|err| git_err(OPERATION, err))?;
        if branch_diff.deltas().len() == 0 {
            return Ok(UpstreamContentContainment::NoContribution);
        }
        let merge_options = MergeOptions::new();
        let mut merged = self
            .repository
            .merge_trees(&fork_tree, &upstream_tree, &branch_tree, Some(&merge_options))
            .map_err(|err| git_err(OPERATION, err))?;
        if merged.has_conflicts() {
            return Ok(UpstreamContentContainment::Conflicted {
                conflicting_paths: conflicting_paths(&merged)?,
            });
        }
        let merged_tree_oid =
            merged.write_tree_to(&self.repository).map_err(|err| git_err(OPERATION, err))?;
        if merged_tree_oid == upstream_tree.id() {
            return Ok(UpstreamContentContainment::Contained {
                branch_paths: path_strings(&diff_paths(&branch_diff))?,
            });
        }
        let merged_tree =
            self.repository.find_tree(merged_tree_oid).map_err(|err| git_err(OPERATION, err))?;
        let diff = self
            .repository
            .diff_tree_to_tree(Some(&upstream_tree), Some(&merged_tree), None)
            .map_err(|err| git_err(OPERATION, err))?;
        Ok(UpstreamContentContainment::Divergent {
            unmerged_paths: path_strings(&diff_paths(&diff))?,
        })
    }

    fn walk_commits(&self, tip: Oid, hidden: &[Oid]) -> Result<BoundedBranchCommits, Error> {
        let mut walk = self.repository.revwalk().map_err(|err| git_err(OPERATION, err))?;
        walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
            .map_err(|err| git_err(OPERATION, err))?;
        walk.push(tip).map_err(|err| git_err(OPERATION, err))?;
        for excluded in hidden {
            walk.hide(*excluded).map_err(|err| git_err(OPERATION, err))?;
        }
        let mut commits = Vec::new();
        for (visited_count, visited) in walk.enumerate() {
            if visited_count == self.max_walk_commits {
                return Ok(BoundedBranchCommits::BoundExceeded);
            }
            let oid = visited.map_err(|err| git_err(OPERATION, err))?;
            commits.push(self.commit_info(oid)?);
        }
        Ok(BoundedBranchCommits::Complete(commits))
    }

    fn branch_commits(
        &self,
        tip: Oid,
        fork: Oid,
        additional_hidden: &[Oid],
    ) -> Result<Vec<Rc<BranchCommit>>, Error> {
        if tip == fork {
            return Ok(Vec::new());
        }
        let mut hidden = Vec::with_capacity(1 + additional_hidden.len());
        hidden.push(fork);
        hidden.extend_from_slice(additional_hidden);
        match self.walk_commits(tip, &hidden)? {
            BoundedBranchCommits::Complete(commits) => Ok(commits),
            BoundedBranchCommits::BoundExceeded => Err(Error::Stack {
                reason: StackRejection::AncestryWalkBoundExceeded {
                    descendant_oid: tip.to_string(),
                    max_commits: self.max_walk_commits,
                },
            }),
        }
    }

    fn commit_info(&self, oid: Oid) -> Result<Rc<BranchCommit>, Error> {
        if let Some(cached) = self.commit_info_cache.borrow().get(&oid) {
            return Ok(Rc::clone(cached));
        }
        let info = Rc::new(self.branch_commit_info(oid)?);
        let mut cache = self.commit_info_cache.borrow_mut();
        if cache.len() < COMMIT_INFO_CACHE_CAPACITY {
            cache.insert(oid, Rc::clone(&info));
        }
        Ok(info)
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
    let secondary_parents: Vec<JoinSecondaryParent> = secondary_edges
        .iter()
        .map(|edge| {
            Ok(JoinSecondaryParent {
                branch_name: edge.parent_branch.clone(),
                tip_oid: tip_of(&edge.parent_branch)?,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let trunk_tip = tip_of(&stack.trunk_branch)?;
    let detector = StackMergeDetector::open(repo_path, STACK_MERGE_DETECTION_MAX_COMMITS)?;
    detector.join_merge_gate(branch_name, &secondary_parents, &trunk_tip)
}

fn redirect_object_writes_to_memory(repository: &Repository) -> Result<(), Error> {
    let odb = repository.odb().map_err(|err| git_err(OPERATION, err))?;
    let _mempack = odb
        .add_new_mempack_backend(MEMPACK_BACKEND_PRIORITY)
        .map_err(|err| git_err(OPERATION, err))?;
    Ok(())
}

fn diff_paths(diff: &Diff<'_>) -> BTreeSet<PathBuf> {
    diff.deltas()
        .filter_map(|delta| {
            delta.new_file().path().or_else(|| delta.old_file().path()).map(PathBuf::from)
        })
        .collect()
}

fn path_is_wanted(path: &Path, wanted: &BTreeSet<&str>) -> bool {
    match path.to_str() {
        Some(value) => wanted.contains(value),
        None => false,
    }
}

fn walked_commit(commit: &BranchCommit) -> Result<WalkedCommit, Error> {
    Ok(WalkedCommit {
        oid: commit.oid.to_string(),
        subject: subject_line(&commit.message).to_string(),
        paths: path_strings(&commit.paths)?,
    })
}

fn path_strings(paths: &BTreeSet<PathBuf>) -> Result<Vec<String>, Error> {
    paths
        .iter()
        .map(|path| match path.to_str() {
            Some(value) => Ok(value.to_string()),
            None => Err(Error::Validation { reason: NON_UTF8_PATH_REASON.to_string() }),
        })
        .collect()
}

fn conflicting_paths(index: &Index) -> Result<Vec<String>, Error> {
    let conflicts = index.conflicts().map_err(|err| git_err(OPERATION, err))?;
    let mut paths = BTreeSet::new();
    for conflict in conflicts {
        let conflict = conflict.map_err(|err| git_err(OPERATION, err))?;
        for entry in [conflict.ancestor, conflict.our, conflict.their].into_iter().flatten() {
            match String::from_utf8(entry.path) {
                Ok(path) => {
                    paths.insert(path);
                }
                Err(_) => {
                    return Err(Error::Validation { reason: NON_UTF8_PATH_REASON.to_string() })
                }
            }
        }
    }
    Ok(paths.into_iter().collect())
}

fn is_canonical_oid_text(value: &str) -> bool {
    value.len() == CANONICAL_OID_LENGTH
        && value.bytes().all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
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
