use std::collections::{BTreeMap, BTreeSet};

use git2::{Commit, ErrorCode, Index, IndexConflict, IndexEntry, Oid, Repository, Sort};
use shared_errors::{Error, StackRejection};
use shared_types::{StackEdge, StackPauseReason, StackResolutionTier};

use super::StackRestackCancellation;
use super::refs::branch_tip;
use super::synthetic_anchor::{Anchors, Transport};
use crate::repository::git_err;
use crate::stack_graph::{ValidatedStack, rejected};
use crate::stack_restack::record_dropped_entities;
use crate::structural_replay as structural;

pub const STACK_RESTACK_MAX_REPLAY_COMMITS: usize = 10_000;

const TEXTUAL_RECOVERY: bool = false;
const OPERATION: &str = "stack_restack_replay";
pub(super) const SINGLE_PARENT: usize = 1;
pub(super) const JOIN_PARENTS: usize = 2;
pub(super) const FIRST_PARENT: usize = 0;
const SECONDARY_PARENT: usize = 1;
const FIRST_POSITION: usize = 0;
const NON_MERGE_MAINLINE: u32 = 0;
const NON_UTF8_MESSAGE: &str = "commit message is not valid UTF-8";
const NON_UTF8_PATH: &str = "restack path is not valid UTF-8";
const CONFLICT_WITHOUT_PATH: &str = "conflict entry carries no path";
const LINE_MISSING: &str = "restack line is missing for a stack node";
const BLOCKED_WITHOUT_CAUSE: &str = "restack line is blocked without a recorded cause";
const HALT_WITHOUT_CAUSE: &str = "recovered re-pause joins cleanly, so no halt remains to record";
const CONFLICT_MARKER_TOO_LARGE: &str = "conflict marker exceeds index entry size";
const CONFLICT_START: &str = "<<<<<<< ours\n";
const CONFLICT_MIDDLE: &str = "=======\n";
const CONFLICT_END: &str = ">>>>>>> theirs\n";
const INDEX_STAGE_MASK: u16 = 0x3000;
const NUL: char = '\0';
const LINE_END: char = '\n';
const LINE_END_TEXT: &str = "\n";
const NO_SEPARATOR: &str = "";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SecondaryParent {
    StackNode { parent_branch: String, fork: Oid },
    External { ref_name: String, tip: Oid },
}

impl SecondaryParent {
    pub fn ref_name(&self) -> &str {
        match self {
            Self::StackNode { parent_branch, .. } => parent_branch.as_str(),
            Self::External { ref_name, .. } => ref_name.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RestackLine {
    pub branch_name: String,
    pub parent_branch: String,
    pub fork: Oid,
    pub original_tip: Oid,
    pub secondary_parent: Option<SecondaryParent>,
    pub adopted: Vec<Oid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HaltCause {
    Conflict,
    JoinTreeDiverged { diverged_paths: Vec<String> },
}

impl HaltCause {
    pub fn pause_reason(&self) -> StackPauseReason {
        match self {
            Self::Conflict => StackPauseReason::Conflict,
            Self::JoinTreeDiverged { .. } => StackPauseReason::JoinTreeDiverged,
        }
    }

    pub fn diverged_paths(&self) -> Vec<String> {
        match self {
            Self::Conflict => Vec::new(),
            Self::JoinTreeDiverged { diverged_paths } => diverged_paths.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Halt {
    pub base: Oid,
    pub picked: Oid,
    pub secondary_tip: Option<Oid>,
    pub cause: HaltCause,
    pub carry: Option<Carry>,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Carry {
    pub tip: Oid,
    pub paths: BTreeSet<String>,
    pub owner: String,
}

pub(super) enum Replay {
    Replayed { tip: Oid, tier: StackResolutionTier },
    Halted(Box<Halt>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    Unchanged(Oid),
    Rewritten { tip: Oid, tier: StackResolutionTier },
    Skipped(Oid),
    Settled(Oid),
    Halted(Halt),
    Held,
    HeldCarry(Carry),
    Carried(Carry),
    Suspended,
    Blocked,
}

impl Outcome {
    pub(super) fn tip(&self) -> Option<Oid> {
        match self {
            Self::Unchanged(tip) | Self::Skipped(tip) | Self::Settled(tip) => Some(*tip),
            Self::Rewritten { tip, .. } => Some(*tip),
            Self::Carried(carry) => Some(carry.tip),
            Self::Halted(_) | Self::Held | Self::HeldCarry(_) | Self::Suspended | Self::Blocked => {
                None
            }
        }
    }

    fn replay_tip(&self) -> Option<ReplayTip> {
        match self {
            Self::Halted(halt) => halt.carry.clone().map(ReplayTip::Carried),
            Self::HeldCarry(carry) | Self::Carried(carry) => {
                Some(ReplayTip::Carried(carry.clone()))
            }
            Self::Unchanged(tip) | Self::Skipped(tip) | Self::Settled(tip) => {
                Some(ReplayTip::Ready(*tip))
            }
            Self::Rewritten { tip, .. } => Some(ReplayTip::Ready(*tip)),
            Self::Held | Self::Suspended | Self::Blocked => None,
        }
    }
}

enum ReplayTip {
    Ready(Oid),
    Carried(Carry),
}

pub(super) enum Seed {
    Fixed(Box<Outcome>),
    Replay,
}

pub(super) struct LineOutcome<'a> {
    pub line: &'a RestackLine,
    pub outcome: Outcome,
}

pub(super) struct Stop {
    pub branch_name: String,
    pub blocked: Vec<String>,
}

impl Stop {
    pub fn owed(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.branch_name.as_str()).chain(self.blocked.iter().map(String::as_str))
    }
}

#[derive(Default)]
struct Stops {
    roots: Vec<Stop>,
    owner: BTreeMap<String, usize>,
}

impl Stops {
    fn record(
        &mut self,
        branch_name: &str,
        outcome: &Outcome,
        cause: Option<&str>,
    ) -> Result<(), Error> {
        match outcome {
            Outcome::Halted(_) | Outcome::Held | Outcome::HeldCarry(_) | Outcome::Suspended => {
                self.owner.insert(branch_name.to_string(), self.roots.len());
                self.roots.push(Stop { branch_name: branch_name.to_string(), blocked: Vec::new() });
                Ok(())
            }
            Outcome::Blocked => self.owe(cause.ok_or_else(blocked_without_cause)?, branch_name),
            Outcome::Carried(carry) => self.owe(&carry.owner, branch_name),
            Outcome::Unchanged(_)
            | Outcome::Rewritten { .. }
            | Outcome::Skipped(_)
            | Outcome::Settled(_) => Ok(()),
        }
    }

    fn owe(&mut self, cause: &str, branch_name: &str) -> Result<(), Error> {
        let index = self.owner.get(cause).copied().ok_or_else(blocked_without_cause)?;
        self.roots
            .get_mut(index)
            .ok_or_else(blocked_without_cause)?
            .blocked
            .push(branch_name.to_string());
        self.owner.insert(branch_name.to_string(), index);
        Ok(())
    }
}

pub(super) struct Driven<'a> {
    pub outcomes: Vec<LineOutcome<'a>>,
    pub stops: Vec<Stop>,
    pub suspended: Option<String>,
}

pub(super) fn restack_lines(
    repository: &Repository,
    validated: &ValidatedStack,
    original_tips: &BTreeMap<String, Oid>,
) -> Result<Vec<RestackLine>, Error> {
    let stack = validated.stack();
    let mut edges_by_child: BTreeMap<&str, Vec<&StackEdge>> = BTreeMap::new();
    for edge in &stack.edges {
        edges_by_child.entry(edge.child_branch.as_str()).or_default().push(edge);
    }
    let mut lines: Vec<RestackLine> = Vec::with_capacity(validated.ordered_nodes().len());
    for node in validated.ordered_nodes() {
        let edges: Vec<&StackEdge> =
            edges_by_child.get(node.branch_name.as_str()).into_iter().flatten().copied().collect();
        let primary = edges.iter().find(|edge| edge.primary).ok_or_else(missing_line)?;
        let secondary_edges: Vec<&StackEdge> =
            edges.iter().filter(|edge| !edge.primary).copied().collect();
        if secondary_edges.len() > 1 {
            return Err(rejected(StackRejection::JoinRestackUnsupported {
                branch_name: node.branch_name.clone(),
            }));
        }
        let parent_branch = primary.parent_branch.clone();
        let original_tip =
            original_tips.get(&node.branch_name).copied().ok_or_else(missing_line)?;
        let recorded_fork = crate::validation::parse_repository_oid(repository, &primary.fork_oid)
            .map_err(|err| git_err(OPERATION, err))?;
        let parent_tip = match original_tips.get(&parent_branch) {
            Some(tip) => *tip,
            None => branch_tip(repository, &parent_branch)?,
        };
        let fork = advanced_fork(repository, parent_tip, recorded_fork, original_tip)?;
        let secondary_parent = match secondary_edges.first() {
            Some(edge) => Some(SecondaryParent::StackNode {
                parent_branch: edge.parent_branch.clone(),
                fork: crate::validation::parse_repository_oid(repository, &edge.fork_oid)
                    .map_err(|err| git_err(OPERATION, err))?,
            }),
            None => detect_external_secondary(
                repository,
                &lines,
                &node.branch_name,
                fork,
                &parent_branch,
                original_tip,
            )?,
        };
        lines.push(RestackLine {
            branch_name: node.branch_name.clone(),
            parent_branch,
            fork,
            original_tip,
            secondary_parent,
            adopted: Vec::new(),
        });
    }
    Ok(lines)
}

pub(crate) fn advanced_fork(
    repository: &Repository,
    parent_tip: Oid,
    recorded_fork: Oid,
    original_tip: Oid,
) -> Result<Oid, Error> {
    let base = match repository.merge_base(parent_tip, original_tip) {
        Ok(base) => base,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok(recorded_fork),
        Err(err) => return Err(git_err(OPERATION, err)),
    };
    let advanced = repository
        .graph_descendant_of(base, recorded_fork)
        .map_err(|err| git_err(OPERATION, err))?;
    Ok(if advanced { base } else { recorded_fork })
}

fn detect_external_secondary(
    repository: &Repository,
    lines: &[RestackLine],
    branch_name: &str,
    fork: Oid,
    parent_branch: &str,
    original_tip: Oid,
) -> Result<Option<SecondaryParent>, Error> {
    let mut hidden = vec![fork];
    if let Some(parent) = lines.iter().find(|candidate| candidate.branch_name == parent_branch) {
        hidden.push(parent.original_tip);
    }
    let mut walk = repository.revwalk().map_err(|err| git_err(OPERATION, err))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE).map_err(|err| git_err(OPERATION, err))?;
    walk.push(original_tip).map_err(|err| git_err(OPERATION, err))?;
    for oid in hidden {
        walk.hide(oid).map_err(|err| git_err(OPERATION, err))?;
    }
    let mut found: Option<(Oid, Oid)> = None;
    for (visited, step) in walk.enumerate() {
        if visited == STACK_RESTACK_MAX_REPLAY_COMMITS {
            return Err(rejected(StackRejection::AncestryWalkBoundExceeded {
                descendant_oid: original_tip.to_string(),
                max_commits: STACK_RESTACK_MAX_REPLAY_COMMITS,
            }));
        }
        let oid = step.map_err(|err| git_err(OPERATION, err))?;
        let commit = repository.find_commit(oid).map_err(|err| git_err(OPERATION, err))?;
        if commit.parent_count() > SINGLE_PARENT {
            if found.is_some() {
                return Ok(None);
            }
            let secondary_oid =
                commit.parent_id(SECONDARY_PARENT).map_err(|err| git_err(OPERATION, err))?;
            found = Some((oid, secondary_oid));
        }
    }
    let Some((commit_oid, secondary_oid)) = found else {
        return Ok(None);
    };
    match resolve_local_branch(repository, secondary_oid)? {
        Some(ref_name) => Ok(Some(SecondaryParent::External { ref_name, tip: secondary_oid })),
        None => Err(rejected(StackRejection::RestackExternalSecondaryUnresolved {
            branch_name: branch_name.to_string(),
            commit_oid: commit_oid.to_string(),
            secondary_oid: secondary_oid.to_string(),
        })),
    }
}

fn resolve_local_branch(repository: &Repository, tip: Oid) -> Result<Option<String>, Error> {
    let mut branches = repository
        .branches(Some(git2::BranchType::Local))
        .map_err(|err| git_err(OPERATION, err))?;
    let mut scanned = 0usize;
    loop {
        if scanned == crate::STACK_DISCOVERY_MAX_BRANCHES {
            return Err(rejected(StackRejection::TooManyLocalBranches {
                max: crate::STACK_DISCOVERY_MAX_BRANCHES,
            }));
        }
        let Some(next) = branches.next() else {
            return Ok(None);
        };
        scanned += 1;
        let (branch, _) = next.map_err(|err| git_err(OPERATION, err))?;
        let name_bytes = branch.name_bytes().map_err(|err| git_err(OPERATION, err))?;
        let Some(name) = std::str::from_utf8(name_bytes).ok() else {
            continue;
        };
        let Some(target) = branch.get().target() else {
            continue;
        };
        if target == tip {
            return Ok(Some(name.to_string()));
        }
    }
}

pub(super) fn line_commits(
    repository: &Repository,
    lines: &[RestackLine],
    line: &RestackLine,
) -> Result<Vec<Oid>, Error> {
    let mut hidden = vec![line.fork];
    if let Some(parent) = lines.iter().find(|candidate| candidate.branch_name == line.parent_branch)
    {
        hidden.push(parent.original_tip);
    }
    match &line.secondary_parent {
        Some(SecondaryParent::StackNode { parent_branch, fork }) => {
            hidden.push(*fork);
            if let Some(parent) =
                lines.iter().find(|candidate| candidate.branch_name == *parent_branch)
            {
                hidden.push(parent.original_tip);
            }
        }
        Some(SecondaryParent::External { tip, .. }) => hidden.push(*tip),
        None => {}
    }
    let mut walk = repository.revwalk().map_err(|err| git_err(OPERATION, err))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE).map_err(|err| git_err(OPERATION, err))?;
    walk.push(line.original_tip).map_err(|err| git_err(OPERATION, err))?;
    for oid in hidden {
        walk.hide(oid).map_err(|err| git_err(OPERATION, err))?;
    }
    let mut commits = Vec::new();
    let mut join_merge_seen = false;
    for visited in walk {
        if commits.len() == STACK_RESTACK_MAX_REPLAY_COMMITS {
            return Err(walk_bound_exceeded(line));
        }
        let oid = visited.map_err(|err| git_err(OPERATION, err))?;
        let commit = repository.find_commit(oid).map_err(|err| git_err(OPERATION, err))?;
        if commit.parent_count() > SINGLE_PARENT {
            if join_merge_seen || !is_join_merge(line, &commit) {
                let merged_branch = merged_branch(repository, commit.parent_id(SECONDARY_PARENT))?;
                return Err(rejected(StackRejection::RestackMergeCommitUnsupported {
                    branch_name: line.branch_name.clone(),
                    commit_oid: oid.to_string(),
                    merged_branch,
                }));
            }
            join_merge_seen = true;
        }
        commits.push(oid);
    }
    if commits.len() + line.adopted.len() > STACK_RESTACK_MAX_REPLAY_COMMITS {
        return Err(walk_bound_exceeded(line));
    }
    commits.extend(line.adopted.iter().copied());
    Ok(commits)
}

fn merged_branch(
    repository: &Repository,
    secondary_parent: Result<Oid, git2::Error>,
) -> Result<String, Error> {
    let secondary_oid = secondary_parent.map_err(|err| git_err(OPERATION, err))?;
    Ok(match resolve_local_branch(repository, secondary_oid)? {
        Some(name) => name,
        None => secondary_oid.to_string(),
    })
}

pub(super) fn adopted_commits(
    repository: &Repository,
    line: &RestackLine,
    live: Oid,
    settled: Oid,
) -> Result<Vec<Oid>, Error> {
    let mut walk = repository.revwalk().map_err(|err| git_err(OPERATION, err))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE).map_err(|err| git_err(OPERATION, err))?;
    walk.push(live).map_err(|err| git_err(OPERATION, err))?;
    walk.hide(settled).map_err(|err| git_err(OPERATION, err))?;
    let mut adopted = Vec::new();
    for visited in walk {
        if adopted.len() == STACK_RESTACK_MAX_REPLAY_COMMITS {
            return Err(walk_bound_exceeded(line));
        }
        let oid = visited.map_err(|err| git_err(OPERATION, err))?;
        let commit = repository.find_commit(oid).map_err(|err| git_err(OPERATION, err))?;
        if commit.parent_count() != SINGLE_PARENT {
            let merged =
                commit.parent_id(SECONDARY_PARENT).map_err(|err| git_err(OPERATION, err))?;
            return Err(rejected(StackRejection::RestackMergeCommitUnsupported {
                branch_name: line.branch_name.clone(),
                commit_oid: oid.to_string(),
                merged_branch: merged.to_string(),
            }));
        }
        adopted.push(oid);
    }
    Ok(adopted)
}

fn walk_bound_exceeded(line: &RestackLine) -> Error {
    rejected(StackRejection::AncestryWalkBoundExceeded {
        descendant_oid: line.original_tip.to_string(),
        max_commits: STACK_RESTACK_MAX_REPLAY_COMMITS,
    })
}

pub(super) fn is_join_merge(line: &RestackLine, commit: &Commit<'_>) -> bool {
    line.secondary_parent.is_some() && commit.parent_count() == JOIN_PARENTS
}

pub(super) struct ReplayContext<'ctx, 'anchor> {
    pub repository: &'ctx Repository,
    pub anchors: &'ctx mut Anchors<'anchor>,
    pub lines: &'ctx [RestackLine],
    pub line: &'ctx RestackLine,
    pub policy: crate::StructuralPolicy,
}

pub(super) fn replay_commits(
    context: ReplayContext<'_, '_>,
    commits: &[Oid],
    start: usize,
    onto: Oid,
    secondary_tip: Option<Oid>,
) -> Result<Replay, Error> {
    let ReplayContext { repository, anchors, lines, line, policy } = context;
    let mut base = onto;
    let mut tier_two: Option<Option<Transport<'_>>> = None;
    let mut tier = StackResolutionTier::CherryPick;
    let structural_enabled = policy.is_enabled();
    for (position, picked) in commits.iter().enumerate().skip(start) {
        let picked_commit =
            repository.find_commit(*picked).map_err(|err| git_err(OPERATION, err))?;
        let base_commit = repository.find_commit(base).map_err(|err| git_err(OPERATION, err))?;
        if is_join_merge(line, &picked_commit) {
            let joined = secondary_tip.ok_or_else(missing_line)?;
            let secondary_commit =
                repository.find_commit(joined).map_err(|err| git_err(OPERATION, err))?;
            let tree = match join(
                repository,
                &picked_commit,
                &base_commit,
                &secondary_commit,
                structural_enabled,
            )? {
                Join::Merged(tree, accepted_tier, dropped) => {
                    if accepted_tier != StackResolutionTier::CherryPick {
                        tier = accepted_tier;
                    }
                    (tree, dropped)
                }
                Join::Conflicted(mut index) => {
                    let paths = conflicted_paths(&index)?;
                    let carry = carry_conflict(
                        repository,
                        &mut index,
                        &picked_commit,
                        &base_commit,
                        Some(&secondary_commit),
                        line,
                        &commits[position + 1..],
                    )?;
                    return Ok(Replay::Halted(Box::new(Halt {
                        base,
                        picked: *picked,
                        secondary_tip,
                        cause: HaltCause::Conflict,
                        carry,
                        paths,
                    })));
                }
                Join::Diverged(diverged_paths) => {
                    return Ok(Replay::Halted(Box::new(Halt {
                        base,
                        picked: *picked,
                        secondary_tip,
                        paths: diverged_paths.clone(),
                        cause: HaltCause::JoinTreeDiverged { diverged_paths },
                        carry: None,
                    })));
                }
            };
            let (tree, dropped) = tree;
            let trunk_commit = base;
            base = merge_commit_like(
                repository,
                &picked_commit,
                tree,
                &base_commit,
                &secondary_commit,
            )?;
            record_dropped_entities(&line.branch_name, trunk_commit, base, dropped);
            continue;
        }
        let mut index = repository
            .cherrypick_commit(&picked_commit, &base_commit, NON_MERGE_MAINLINE, None)
            .map_err(|err| git_err(OPERATION, err))?;
        let synthetic = if index.has_conflicts() {
            if tier_two.is_none() {
                tier_two = Some(anchors.transport(repository, lines, line, commits)?);
            }
            match tier_two.as_mut() {
                Some(Some(transport)) => {
                    transport.replay(repository, position, base_commit.tree_id())?
                }
                Some(None) | None => None,
            }
        } else {
            None
        };
        let Some((tree, accepted_tier, dropped)) =
            decide_merge_tree(repository, &mut index, synthetic, structural_enabled)?
        else {
            let paths = conflicted_paths(&index)?;
            let carry = carry_conflict(
                repository,
                &mut index,
                &picked_commit,
                &base_commit,
                None,
                line,
                &commits[position + 1..],
            )?;
            return Ok(Replay::Halted(Box::new(Halt {
                base,
                picked: *picked,
                secondary_tip,
                cause: HaltCause::Conflict,
                carry,
                paths,
            })));
        };
        if accepted_tier != StackResolutionTier::CherryPick {
            tier = accepted_tier;
        }
        let trunk_commit = base;
        base = commit_like(repository, &picked_commit, tree, &base_commit)?;
        record_dropped_entities(&line.branch_name, trunk_commit, base, dropped);
    }
    Ok(Replay::Replayed { tip: base, tier })
}

fn carry_conflict(
    repository: &Repository,
    index: &mut Index,
    picked: &Commit<'_>,
    base: &Commit<'_>,
    secondary: Option<&Commit<'_>>,
    line: &RestackLine,
    remaining: &[Oid],
) -> Result<Option<Carry>, Error> {
    let paths: BTreeSet<String> = conflicted_paths(index)?.into_iter().collect();
    if paths.is_empty() {
        return Ok(None);
    }
    let mut markers: Vec<Marker> = Vec::with_capacity(paths.len());
    for conflict in index.conflicts().map_err(|err| git_err(OPERATION, err))? {
        let conflict = conflict.map_err(|err| git_err(OPERATION, err))?;
        match classify_conflict(repository, conflict)? {
            ConflictCarry::Marked(marker) => markers.push(marker),
            ConflictCarry::MissingSide
            | ConflictCarry::ModeMismatch
            | ConflictCarry::NonUtf8Text
            | ConflictCarry::NulText => return Ok(None),
        }
    }
    for Marker { path, mut entry, content } in markers {
        index
            .conflict_remove(std::path::Path::new(&path))
            .map_err(|err| git_err(OPERATION, err))?;
        entry.id = repository.blob(&content).map_err(|err| git_err(OPERATION, err))?;
        entry.file_size = u32::try_from(content.len())
            .map_err(|_| Error::Validation { reason: CONFLICT_MARKER_TOO_LARGE.to_string() })?;
        entry.flags &= !INDEX_STAGE_MASK;
        index.add(&entry).map_err(|err| git_err(OPERATION, err))?;
    }
    let tree = index.write_tree_to(repository).map_err(|err| git_err(OPERATION, err))?;
    if secondary.is_some() && !join_divergence(repository, picked, base.tree_id(), tree)?.is_empty()
    {
        return Ok(None);
    }
    let tip = match secondary {
        Some(secondary) => merge_commit_like(repository, picked, tree, base, secondary)?,
        None => commit_like(repository, picked, tree, base)?,
    };
    let Some(tip) = replay_independent(repository, remaining, tip, &paths)? else {
        return Ok(None);
    };
    Ok(Some(Carry { tip, paths, owner: line.branch_name.clone() }))
}

struct Marker {
    path: String,
    entry: IndexEntry,
    content: Vec<u8>,
}

enum ConflictCarry {
    Marked(Marker),
    MissingSide,
    ModeMismatch,
    NonUtf8Text,
    NulText,
}

fn classify_conflict(
    repository: &Repository,
    conflict: IndexConflict,
) -> Result<ConflictCarry, Error> {
    let (Some(ours), Some(theirs)) = (conflict.our, conflict.their) else {
        return Ok(ConflictCarry::MissingSide);
    };
    if ours.path != theirs.path
        || (ours.mode != u32::from(git2::FileMode::Blob)
            && ours.mode != u32::from(git2::FileMode::BlobExecutable))
        || ours.mode != theirs.mode
    {
        return Ok(ConflictCarry::ModeMismatch);
    }
    let ours_blob = repository.find_blob(ours.id).map_err(|err| git_err(OPERATION, err))?;
    let theirs_blob = repository.find_blob(theirs.id).map_err(|err| git_err(OPERATION, err))?;
    let ours_text = match std::str::from_utf8(ours_blob.content()) {
        Ok(text) => text,
        Err(_) => return Ok(ConflictCarry::NonUtf8Text),
    };
    let theirs_text = match std::str::from_utf8(theirs_blob.content()) {
        Ok(text) => text,
        Err(_) => return Ok(ConflictCarry::NonUtf8Text),
    };
    if ours_text.contains(NUL) || theirs_text.contains(NUL) {
        return Ok(ConflictCarry::NulText);
    }
    let ours_separator = if ours_text.ends_with(LINE_END) { NO_SEPARATOR } else { LINE_END_TEXT };
    let theirs_separator =
        if theirs_text.ends_with(LINE_END) { NO_SEPARATOR } else { LINE_END_TEXT };
    let content = format!(
        "{CONFLICT_START}{ours_text}{ours_separator}{CONFLICT_MIDDLE}{theirs_text}{theirs_separator}{CONFLICT_END}"
    );
    let path = String::from_utf8(ours.path.clone())
        .map_err(|_| Error::Validation { reason: NON_UTF8_PATH.to_string() })?;
    Ok(ConflictCarry::Marked(Marker { path, entry: ours, content: content.into_bytes() }))
}

fn replay_independent(
    repository: &Repository,
    commits: &[Oid],
    onto: Oid,
    paths: &BTreeSet<String>,
) -> Result<Option<Oid>, Error> {
    let mut base = onto;
    for oid in commits {
        let picked = repository.find_commit(*oid).map_err(|err| git_err(OPERATION, err))?;
        if picked.parent_count() != SINGLE_PARENT {
            return Ok(None);
        }
        let parent = picked.parent(FIRST_PARENT).map_err(|err| git_err(OPERATION, err))?;
        if !changed_paths(repository, parent.tree_id(), picked.tree_id())?.is_disjoint(paths) {
            return Ok(None);
        }
        let base_commit = repository.find_commit(base).map_err(|err| git_err(OPERATION, err))?;
        let mut index = repository
            .cherrypick_commit(&picked, &base_commit, NON_MERGE_MAINLINE, None)
            .map_err(|err| git_err(OPERATION, err))?;
        if index.has_conflicts() {
            return Ok(None);
        }
        let tree = index.write_tree_to(repository).map_err(|err| git_err(OPERATION, err))?;
        base = commit_like(repository, &picked, tree, &base_commit)?;
    }
    Ok(Some(base))
}

pub(crate) fn commit_like(
    repository: &Repository,
    original: &Commit<'_>,
    tree: Oid,
    parent: &Commit<'_>,
) -> Result<Oid, Error> {
    commit_like_with_parents(repository, original, tree, &[parent])
}

pub(super) fn merge_commit_like(
    repository: &Repository,
    original: &Commit<'_>,
    tree: Oid,
    primary_parent: &Commit<'_>,
    secondary_parent: &Commit<'_>,
) -> Result<Oid, Error> {
    commit_like_with_parents(repository, original, tree, &[primary_parent, secondary_parent])
}

fn commit_like_with_parents(
    repository: &Repository,
    original: &Commit<'_>,
    tree: Oid,
    parents: &[&Commit<'_>],
) -> Result<Oid, Error> {
    let tree = repository.find_tree(tree).map_err(|err| git_err(OPERATION, err))?;
    let message = original
        .message_raw()
        .map_err(|_| Error::Validation { reason: NON_UTF8_MESSAGE.to_string() })?;
    repository
        .commit(None, &original.author(), &original.committer(), message, &tree, parents)
        .map_err(|err| git_err(OPERATION, err))
}

enum Join {
    Merged(Oid, StackResolutionTier, Vec<structural::DroppedEntity>),
    Conflicted(Index),
    Diverged(Vec<String>),
}

fn decide_merge_tree(
    repository: &Repository,
    index: &mut Index,
    synthetic: Option<Oid>,
    structural_enabled: bool,
) -> Result<Option<(Oid, StackResolutionTier, Vec<structural::DroppedEntity>)>, Error> {
    if !index.has_conflicts() {
        let tree = index.write_tree_to(repository).map_err(|error| git_err(OPERATION, error))?;
        return Ok(Some((tree, StackResolutionTier::CherryPick, Vec::new())));
    }
    if let Some(tree) = synthetic {
        return Ok(Some((tree, StackResolutionTier::SyntheticAnchor, Vec::new())));
    }
    if structural_enabled {
        return Ok(structural::attempt(repository, index)?.map(|outcome| {
            (outcome.tree, StackResolutionTier::Structural, outcome.dropped_entities)
        }));
    }
    Ok(None)
}

fn join(
    repository: &Repository,
    picked_commit: &Commit<'_>,
    base_commit: &Commit<'_>,
    secondary_commit: &Commit<'_>,
    structural_enabled: bool,
) -> Result<Join, Error> {
    let mut index = repository
        .merge_commits(base_commit, secondary_commit, None)
        .map_err(|err| git_err(OPERATION, err))?;
    let Some((tree, tier, dropped)) =
        decide_merge_tree(repository, &mut index, None, structural_enabled)?
    else {
        return Ok(Join::Conflicted(index));
    };
    let diverged_paths = join_divergence_with_content(
        repository,
        picked_commit,
        base_commit.tree_id(),
        tree,
        tier == StackResolutionTier::Structural,
    )?;
    if diverged_paths.is_empty() {
        return Ok(Join::Merged(tree, tier, dropped));
    }
    Ok(Join::Diverged(diverged_paths))
}

// A re-pause recovered after a crash rebuilds the cause the
// interrupted replay found, so the journal records the same pause reason.
pub(super) struct RecoveredHalt {
    pub cause: HaltCause,
    pub conflicted_paths: Vec<String>,
}

// Recomputed from the recorded pick and base, never from the
// pause index, which the user may already have staged.
pub(super) fn recovered_halt(
    repository: &Repository,
    line: &RestackLine,
    picked: Oid,
    base: Oid,
    secondary_tip: Option<Oid>,
) -> Result<RecoveredHalt, Error> {
    let picked_commit = repository.find_commit(picked).map_err(|err| git_err(OPERATION, err))?;
    let base_commit = repository.find_commit(base).map_err(|err| git_err(OPERATION, err))?;
    if !is_join_merge(line, &picked_commit) {
        let index = repository
            .cherrypick_commit(&picked_commit, &base_commit, NON_MERGE_MAINLINE, None)
            .map_err(|err| git_err(OPERATION, err))?;
        return Ok(RecoveredHalt {
            cause: HaltCause::Conflict,
            conflicted_paths: conflicted_paths(&index)?,
        });
    }
    let joined = secondary_tip.ok_or_else(missing_line)?;
    let secondary_commit = repository.find_commit(joined).map_err(|err| git_err(OPERATION, err))?;
    match join(repository, &picked_commit, &base_commit, &secondary_commit, TEXTUAL_RECOVERY)? {
        Join::Conflicted(index) => Ok(RecoveredHalt {
            cause: HaltCause::Conflict,
            conflicted_paths: conflicted_paths(&index)?,
        }),
        Join::Diverged(diverged_paths) => Ok(RecoveredHalt {
            cause: HaltCause::JoinTreeDiverged { diverged_paths },
            conflicted_paths: Vec::new(),
        }),
        Join::Merged(_, _, _) => Err(Error::Validation { reason: HALT_WITHOUT_CAUSE.to_string() }),
    }
}

fn join_divergence(
    repository: &Repository,
    original_join: &Commit<'_>,
    replayed_base_tree: Oid,
    replayed_tree: Oid,
) -> Result<Vec<String>, Error> {
    let original_first_parent =
        original_join.parent(FIRST_PARENT).map_err(|err| git_err(OPERATION, err))?;
    let original_contribution =
        changed_paths(repository, original_first_parent.tree_id(), original_join.tree_id())?;
    let replayed_contribution = changed_paths(repository, replayed_base_tree, replayed_tree)?;
    Ok(original_contribution.symmetric_difference(&replayed_contribution).cloned().collect())
}

fn join_divergence_with_content(
    repository: &Repository,
    original_join: &Commit<'_>,
    replayed_base_tree: Oid,
    replayed_tree: Oid,
    structural: bool,
) -> Result<Vec<String>, Error> {
    let mut divergence =
        join_divergence(repository, original_join, replayed_base_tree, replayed_tree)?;
    if !structural {
        return Ok(divergence);
    }
    let original_first_parent =
        original_join.parent(FIRST_PARENT).map_err(|error| git_err(OPERATION, error))?;
    let original_paths =
        changed_paths(repository, original_first_parent.tree_id(), original_join.tree_id())?;
    let replayed_paths = changed_paths(repository, replayed_base_tree, replayed_tree)?;
    let original_tree = original_join.tree().map_err(|error| git_err(OPERATION, error))?;
    let new_tree =
        repository.find_tree(replayed_tree).map_err(|error| git_err(OPERATION, error))?;
    for path in original_paths.intersection(&replayed_paths) {
        let original = tree_path_oid(&original_tree, path)?;
        let replayed = tree_path_oid(&new_tree, path)?;
        if original != replayed {
            divergence.push(path.clone());
        }
    }
    divergence.sort();
    Ok(divergence)
}

fn tree_path_oid(tree: &git2::Tree<'_>, path: &str) -> Result<Option<Oid>, Error> {
    match tree.get_path(std::path::Path::new(path)) {
        Ok(entry) => Ok(Some(entry.id())),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn changed_paths(
    repository: &Repository,
    before: Oid,
    after: Oid,
) -> Result<BTreeSet<String>, Error> {
    let before = repository.find_tree(before).map_err(|err| git_err(OPERATION, err))?;
    let after = repository.find_tree(after).map_err(|err| git_err(OPERATION, err))?;
    let diff = repository
        .diff_tree_to_tree(Some(&before), Some(&after), None)
        .map_err(|err| git_err(OPERATION, err))?;
    let mut paths = BTreeSet::new();
    for delta in diff.deltas() {
        for file in [delta.old_file(), delta.new_file()] {
            let Some(path) = file.path() else {
                continue;
            };
            let path = path
                .to_str()
                .ok_or_else(|| Error::Validation { reason: NON_UTF8_PATH.to_string() })?;
            paths.insert(path.to_string());
        }
    }
    Ok(paths)
}

pub(crate) fn conflicted_paths(index: &Index) -> Result<Vec<String>, Error> {
    let mut paths: BTreeSet<String> = BTreeSet::new();
    for conflict in index.conflicts().map_err(|err| git_err(OPERATION, err))? {
        let conflict = conflict.map_err(|err| git_err(OPERATION, err))?;
        let entry = crate::conflicts::first_conflict_side_entry(&conflict)
            .ok_or_else(|| Error::Validation { reason: CONFLICT_WITHOUT_PATH.to_string() })?;
        let path = std::str::from_utf8(&entry.path)
            .map_err(|_| Error::Validation { reason: NON_UTF8_PATH.to_string() })?;
        paths.insert(path.to_string());
    }
    Ok(paths.into_iter().collect())
}

pub(super) struct DriveOptions<'a> {
    pub cancellation: &'a dyn StackRestackCancellation,
    pub selected: &'a BTreeSet<String>,
    pub policy: crate::StructuralPolicy,
}

pub(super) fn drive<'a>(
    repository: &Repository,
    anchors: &mut Anchors<'_>,
    trunk_branch: &str,
    trunk_tip: Oid,
    lines: &'a [RestackLine],
    options: DriveOptions<'_>,
) -> Result<Driven<'a>, Error> {
    let DriveOptions { cancellation, selected, policy } = options;
    let mut outcomes: Vec<LineOutcome<'a>> = Vec::with_capacity(lines.len());
    let mut stops = Stops::default();
    let mut requested = false;
    for (index, line) in lines.iter().enumerate() {
        if !selected.contains(&line.branch_name) {
            outcomes.push(LineOutcome { line, outcome: Outcome::Unchanged(line.original_tip) });
            continue;
        }
        if !requested {
            requested = cancellation.cancellation_requested()?;
        }
        let (outcome, cause) = match line_base(&outcomes, trunk_branch, trunk_tip, line)? {
            LineBase::Blocked { cause } => (Outcome::Blocked, Some(cause)),
            LineBase::Ready { parent_tip, secondary_tip, carry } => {
                if requested && !unchanged(line, parent_tip, secondary_tip) {
                    return suspend(lines, index, outcomes, stops, selected);
                }
                let owner = carry.as_ref().map(|carry| carry.owner.clone());
                let outcome = replay_line(
                    repository,
                    anchors,
                    lines,
                    line,
                    ReplayLineBase { parent_tip, secondary_tip, carry },
                    policy,
                )?;
                let cause = matches!(outcome, Outcome::Blocked).then_some(owner).flatten();
                (outcome, cause)
            }
        };
        stops.record(&line.branch_name, &outcome, cause.as_deref())?;
        outcomes.push(LineOutcome { line, outcome });
    }
    Ok(Driven { outcomes, stops: stops.roots, suspended: None })
}

fn suspend<'a>(
    lines: &'a [RestackLine],
    index: usize,
    mut outcomes: Vec<LineOutcome<'a>>,
    mut stops: Stops,
    selected: &BTreeSet<String>,
) -> Result<Driven<'a>, Error> {
    let remaining = lines.get(index..).ok_or_else(missing_line)?;
    let (suspended, blocked) = remaining.split_first().ok_or_else(missing_line)?;
    stops.record(&suspended.branch_name, &Outcome::Suspended, None)?;
    outcomes.push(LineOutcome { line: suspended, outcome: Outcome::Suspended });
    for line in blocked {
        if !selected.contains(&line.branch_name) {
            outcomes.push(LineOutcome { line, outcome: Outcome::Unchanged(line.original_tip) });
            continue;
        }
        stops.record(&line.branch_name, &Outcome::Blocked, Some(&suspended.branch_name))?;
        outcomes.push(LineOutcome { line, outcome: Outcome::Blocked });
    }
    Ok(Driven { outcomes, stops: stops.roots, suspended: Some(suspended.branch_name.clone()) })
}

pub(super) fn drive_seeded<'a>(
    repository: &Repository,
    anchors: &mut Anchors<'_>,
    trunk_branch: &str,
    trunk_tip: Oid,
    lines: &'a [RestackLine],
    mut seeds: BTreeMap<String, Seed>,
    policy: crate::StructuralPolicy,
) -> Result<Driven<'a>, Error> {
    let mut outcomes: Vec<LineOutcome<'a>> = Vec::with_capacity(lines.len());
    let mut stops = Stops::default();
    for line in lines {
        let (outcome, cause) = match seeds.remove(&line.branch_name) {
            Some(Seed::Fixed(outcome)) => (*outcome, None),
            Some(Seed::Replay) | None => {
                match line_base(&outcomes, trunk_branch, trunk_tip, line)? {
                    LineBase::Blocked { cause } => (Outcome::Blocked, Some(cause)),
                    LineBase::Ready { parent_tip, secondary_tip, carry } => {
                        let owner = carry.as_ref().map(|carry| carry.owner.clone());
                        let outcome = replay_line(
                            repository,
                            anchors,
                            lines,
                            line,
                            ReplayLineBase { parent_tip, secondary_tip, carry },
                            policy,
                        )?;
                        let cause = matches!(outcome, Outcome::Blocked).then_some(owner).flatten();
                        (outcome, cause)
                    }
                }
            }
        };
        stops.record(&line.branch_name, &outcome, cause.as_deref())?;
        outcomes.push(LineOutcome { line, outcome });
    }
    Ok(Driven { outcomes, stops: stops.roots, suspended: None })
}

enum LineBase {
    Blocked { cause: String },
    Ready { parent_tip: Oid, secondary_tip: Option<Oid>, carry: Option<Carry> },
}

fn line_base(
    outcomes: &[LineOutcome<'_>],
    trunk_branch: &str,
    trunk_tip: Oid,
    line: &RestackLine,
) -> Result<LineBase, Error> {
    let Some(parent) = resolved_tip(outcomes, trunk_branch, trunk_tip, &line.parent_branch)? else {
        return Ok(LineBase::Blocked { cause: line.parent_branch.clone() });
    };
    let (parent_tip, carry) = match parent {
        ReplayTip::Ready(tip) => (tip, None),
        ReplayTip::Carried(carry) if line.secondary_parent.is_none() => (carry.tip, Some(carry)),
        ReplayTip::Carried(carry) => return Ok(LineBase::Blocked { cause: carry.owner }),
    };
    let secondary_tip = match &line.secondary_parent {
        Some(SecondaryParent::StackNode { parent_branch, .. }) => {
            let resolved = resolved_tip(outcomes, trunk_branch, trunk_tip, parent_branch)?;
            match resolved {
                Some(ReplayTip::Ready(tip)) => Some(tip),
                Some(ReplayTip::Carried(carry)) => {
                    return Ok(LineBase::Blocked { cause: carry.owner });
                }
                None => return Ok(LineBase::Blocked { cause: parent_branch.clone() }),
            }
        }
        Some(SecondaryParent::External { tip, .. }) => Some(*tip),
        None => None,
    };
    Ok(LineBase::Ready { parent_tip, secondary_tip, carry })
}

fn resolved_tip(
    outcomes: &[LineOutcome<'_>],
    trunk_branch: &str,
    trunk_tip: Oid,
    parent_branch: &str,
) -> Result<Option<ReplayTip>, Error> {
    if parent_branch == trunk_branch {
        return Ok(Some(ReplayTip::Ready(trunk_tip)));
    }
    Ok(outcomes
        .iter()
        .find(|entry| entry.line.branch_name == parent_branch)
        .ok_or_else(missing_line)?
        .outcome
        .replay_tip())
}

fn unchanged(line: &RestackLine, parent_tip: Oid, secondary_tip: Option<Oid>) -> bool {
    line.adopted.is_empty()
        && parent_tip == line.fork
        && match (&line.secondary_parent, secondary_tip) {
            (Some(SecondaryParent::StackNode { fork, .. }), Some(tip)) => tip == *fork,
            (Some(SecondaryParent::External { .. }), Some(_)) => true,
            (None, None) => true,
            _ => false,
        }
}

struct ReplayLineBase {
    parent_tip: Oid,
    secondary_tip: Option<Oid>,
    carry: Option<Carry>,
}

fn replay_line(
    repository: &Repository,
    anchors: &mut Anchors<'_>,
    lines: &[RestackLine],
    line: &RestackLine,
    base: ReplayLineBase,
    policy: crate::StructuralPolicy,
) -> Result<Outcome, Error> {
    let ReplayLineBase { parent_tip, secondary_tip, carry } = base;
    if unchanged(line, parent_tip, secondary_tip) {
        return Ok(Outcome::Unchanged(line.original_tip));
    }
    let commits = line_commits(repository, lines, line)?;
    if let Some(mut carry) = carry {
        return match replay_independent(repository, &commits, parent_tip, &carry.paths)? {
            Some(tip) => {
                carry.tip = tip;
                Ok(Outcome::Carried(carry))
            }
            None => Ok(Outcome::Blocked),
        };
    }
    Ok(
        match replay_commits(
            ReplayContext { repository, anchors, lines, line, policy },
            &commits,
            FIRST_POSITION,
            parent_tip,
            secondary_tip,
        )? {
            Replay::Replayed { tip, tier } => Outcome::Rewritten { tip, tier },
            Replay::Halted(halt) => Outcome::Halted(*halt),
        },
    )
}

pub(super) fn missing_line() -> Error {
    Error::Validation { reason: LINE_MISSING.to_string() }
}

fn blocked_without_cause() -> Error {
    Error::Validation { reason: BLOCKED_WITHOUT_CAUSE.to_string() }
}

#[cfg(test)]
#[path = "../../tests/unit/stack_restack_replay.rs"]
mod tests;
