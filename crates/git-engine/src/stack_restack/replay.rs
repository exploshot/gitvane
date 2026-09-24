use std::collections::{BTreeMap, BTreeSet};

use git2::{Commit, Index, Oid, Repository, Sort};
use shared_errors::{Error, StackRejection};
use shared_types::{StackEdge, StackPauseReason, StackResolutionTier};

use super::synthetic_anchor::{Anchors, Transport};
use super::StackRestackCancellation;
use crate::repository::git_err;
use crate::stack_graph::{rejected, ValidatedStack};

pub const STACK_RESTACK_MAX_REPLAY_COMMITS: usize = 10_000;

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
}

pub(super) enum Replay {
    Replayed { tip: Oid, tier: StackResolutionTier },
    Halted(Halt),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    Unchanged(Oid),
    Rewritten { tip: Oid, tier: StackResolutionTier },
    Skipped(Oid),
    Settled(Oid),
    Halted(Halt),
    Held,
    Suspended,
    Blocked,
}

impl Outcome {
    pub(super) fn tip(&self) -> Option<Oid> {
        match self {
            Self::Unchanged(tip) | Self::Skipped(tip) | Self::Settled(tip) => Some(*tip),
            Self::Rewritten { tip, .. } => Some(*tip),
            Self::Halted(_) | Self::Held | Self::Suspended | Self::Blocked => None,
        }
    }
}

pub(super) enum Seed {
    Fixed(Outcome),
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
            Outcome::Halted(_) | Outcome::Held | Outcome::Suspended => {
                self.owner.insert(branch_name.to_string(), self.roots.len());
                self.roots.push(Stop { branch_name: branch_name.to_string(), blocked: Vec::new() });
                Ok(())
            }
            Outcome::Blocked => self.owe(cause.ok_or_else(blocked_without_cause)?, branch_name),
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
        let fork = Oid::from_str(&primary.fork_oid).map_err(|err| git_err(OPERATION, err))?;
        let original_tip =
            original_tips.get(&node.branch_name).copied().ok_or_else(missing_line)?;
        let secondary_parent = match secondary_edges.first() {
            Some(edge) => Some(SecondaryParent::StackNode {
                parent_branch: edge.parent_branch.clone(),
                fork: Oid::from_str(&edge.fork_oid).map_err(|err| git_err(OPERATION, err))?,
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
        });
    }
    Ok(lines)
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
        let Some(name) = branch.name().map_err(|err| git_err(OPERATION, err))? else {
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
            return Err(rejected(StackRejection::AncestryWalkBoundExceeded {
                descendant_oid: line.original_tip.to_string(),
                max_commits: STACK_RESTACK_MAX_REPLAY_COMMITS,
            }));
        }
        let oid = visited.map_err(|err| git_err(OPERATION, err))?;
        let commit = repository.find_commit(oid).map_err(|err| git_err(OPERATION, err))?;
        if commit.parent_count() > SINGLE_PARENT {
            if join_merge_seen || !is_join_merge(line, &commit) {
                let merged_branch = match commit.parent_id(SECONDARY_PARENT) {
                    Ok(secondary_oid) => match resolve_local_branch(repository, secondary_oid)? {
                        Some(name) => name,
                        None => secondary_oid.to_string(),
                    },
                    Err(_) => oid.to_string(),
                };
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
    Ok(commits)
}

pub(super) fn is_join_merge(line: &RestackLine, commit: &Commit<'_>) -> bool {
    line.secondary_parent.is_some() && commit.parent_count() == JOIN_PARENTS
}

pub(super) struct ReplayContext<'ctx, 'anchor> {
    pub repository: &'ctx Repository,
    pub anchors: &'ctx mut Anchors<'anchor>,
    pub lines: &'ctx [RestackLine],
    pub line: &'ctx RestackLine,
}

pub(super) fn replay_commits(
    context: ReplayContext<'_, '_>,
    commits: &[Oid],
    start: usize,
    onto: Oid,
    secondary_tip: Option<Oid>,
) -> Result<Replay, Error> {
    let ReplayContext { repository, anchors, lines, line } = context;
    let mut base = onto;
    let mut tier_two: Option<Option<Transport<'_>>> = None;
    let mut tier = StackResolutionTier::CherryPick;
    for (position, picked) in commits.iter().enumerate().skip(start) {
        let picked_commit =
            repository.find_commit(*picked).map_err(|err| git_err(OPERATION, err))?;
        let base_commit = repository.find_commit(base).map_err(|err| git_err(OPERATION, err))?;
        if is_join_merge(line, &picked_commit) {
            let joined = secondary_tip.ok_or_else(missing_line)?;
            let secondary_commit =
                repository.find_commit(joined).map_err(|err| git_err(OPERATION, err))?;
            let tree = match join(repository, &picked_commit, &base_commit, &secondary_commit)? {
                Join::Merged(tree) => tree,
                Join::Halted(cause) => {
                    return Ok(Replay::Halted(Halt {
                        base,
                        picked: *picked,
                        secondary_tip,
                        cause,
                    }));
                }
            };
            base = merge_commit_like(
                repository,
                &picked_commit,
                tree,
                &base_commit,
                &secondary_commit,
            )?;
            continue;
        }
        let mut index = repository
            .cherrypick_commit(&picked_commit, &base_commit, NON_MERGE_MAINLINE, None)
            .map_err(|err| git_err(OPERATION, err))?;
        let tree = if index.has_conflicts() {
            if tier_two.is_none() {
                tier_two = Some(anchors.transport(repository, lines, line, commits)?);
            }
            let replayed = match tier_two.as_mut() {
                Some(Some(transport)) => {
                    transport.replay(repository, position, base_commit.tree_id())?
                }
                Some(None) | None => None,
            };
            let Some(tree) = replayed else {
                return Ok(Replay::Halted(Halt {
                    base,
                    picked: *picked,
                    secondary_tip,
                    cause: HaltCause::Conflict,
                }));
            };
            tier = StackResolutionTier::SyntheticAnchor;
            tree
        } else {
            index.write_tree_to(repository).map_err(|err| git_err(OPERATION, err))?
        };
        base = commit_like(repository, &picked_commit, tree, &base_commit)?;
    }
    Ok(Replay::Replayed { tip: base, tier })
}

pub(super) fn commit_like(
    repository: &Repository,
    original: &Commit<'_>,
    tree: Oid,
    parent: &Commit<'_>,
) -> Result<Oid, Error> {
    let tree = repository.find_tree(tree).map_err(|err| git_err(OPERATION, err))?;
    let message = original
        .message_raw()
        .map_err(|_| Error::Validation { reason: NON_UTF8_MESSAGE.to_string() })?;
    repository
        .commit(None, &original.author(), &original.committer(), message, &tree, &[parent])
        .map_err(|err| git_err(OPERATION, err))
}

pub(super) fn merge_commit_like(
    repository: &Repository,
    original: &Commit<'_>,
    tree: Oid,
    primary_parent: &Commit<'_>,
    secondary_parent: &Commit<'_>,
) -> Result<Oid, Error> {
    let tree = repository.find_tree(tree).map_err(|err| git_err(OPERATION, err))?;
    let message = original
        .message_raw()
        .map_err(|_| Error::Validation { reason: NON_UTF8_MESSAGE.to_string() })?;
    repository
        .commit(
            None,
            &original.author(),
            &original.committer(),
            message,
            &tree,
            &[primary_parent, secondary_parent],
        )
        .map_err(|err| git_err(OPERATION, err))
}

enum Join {
    Merged(Oid),
    Halted(HaltCause),
}

fn join(
    repository: &Repository,
    picked_commit: &Commit<'_>,
    base_commit: &Commit<'_>,
    secondary_commit: &Commit<'_>,
) -> Result<Join, Error> {
    let mut index = repository
        .merge_commits(base_commit, secondary_commit, None)
        .map_err(|err| git_err(OPERATION, err))?;
    if index.has_conflicts() {
        return Ok(Join::Halted(HaltCause::Conflict));
    }
    let tree = index.write_tree_to(repository).map_err(|err| git_err(OPERATION, err))?;
    let diverged_paths = join_divergence(repository, picked_commit, base_commit.tree_id(), tree)?;
    if diverged_paths.is_empty() {
        return Ok(Join::Merged(tree));
    }
    Ok(Join::Halted(HaltCause::JoinTreeDiverged { diverged_paths }))
}

// see NGG-500: a re-pause recovered after a crash rebuilds the cause the
// interrupted replay found, so the journal records the same pause reason.
pub(super) fn halt_cause(
    repository: &Repository,
    line: &RestackLine,
    picked: Oid,
    base: Oid,
    secondary_tip: Option<Oid>,
) -> Result<HaltCause, Error> {
    let picked_commit = repository.find_commit(picked).map_err(|err| git_err(OPERATION, err))?;
    if !is_join_merge(line, &picked_commit) {
        return Ok(HaltCause::Conflict);
    }
    let joined = secondary_tip.ok_or_else(missing_line)?;
    let base_commit = repository.find_commit(base).map_err(|err| git_err(OPERATION, err))?;
    let secondary_commit = repository.find_commit(joined).map_err(|err| git_err(OPERATION, err))?;
    match join(repository, &picked_commit, &base_commit, &secondary_commit)? {
        Join::Halted(cause) => Ok(cause),
        Join::Merged(_) => Err(Error::Validation { reason: HALT_WITHOUT_CAUSE.to_string() }),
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

pub(super) fn conflicted_paths(index: &Index) -> Result<Vec<String>, Error> {
    let mut paths: BTreeSet<String> = BTreeSet::new();
    for conflict in index.conflicts().map_err(|err| git_err(OPERATION, err))? {
        let conflict = conflict.map_err(|err| git_err(OPERATION, err))?;
        let entry = conflict
            .our
            .or(conflict.their)
            .or(conflict.ancestor)
            .ok_or_else(|| Error::Validation { reason: CONFLICT_WITHOUT_PATH.to_string() })?;
        let path = String::from_utf8(entry.path)
            .map_err(|_| Error::Validation { reason: NON_UTF8_PATH.to_string() })?;
        paths.insert(path);
    }
    Ok(paths.into_iter().collect())
}

pub(super) fn drive<'a>(
    repository: &Repository,
    anchors: &mut Anchors<'_>,
    trunk_branch: &str,
    trunk_tip: Oid,
    lines: &'a [RestackLine],
    cancellation: &dyn StackRestackCancellation,
) -> Result<Driven<'a>, Error> {
    let mut outcomes: Vec<LineOutcome<'a>> = Vec::with_capacity(lines.len());
    let mut stops = Stops::default();
    let mut requested = false;
    for (index, line) in lines.iter().enumerate() {
        if !requested {
            requested = cancellation.cancellation_requested()?;
        }
        let (outcome, cause) = match line_base(&outcomes, trunk_branch, trunk_tip, line)? {
            LineBase::Blocked { cause } => (Outcome::Blocked, Some(cause)),
            LineBase::Ready { parent_tip, secondary_tip } => {
                if requested && !unchanged(line, parent_tip, secondary_tip) {
                    return suspend(lines, index, outcomes, stops);
                }
                (replay_line(repository, anchors, lines, line, parent_tip, secondary_tip)?, None)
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
) -> Result<Driven<'a>, Error> {
    let remaining = lines.get(index..).ok_or_else(missing_line)?;
    let (suspended, blocked) = remaining.split_first().ok_or_else(missing_line)?;
    stops.record(&suspended.branch_name, &Outcome::Suspended, None)?;
    outcomes.push(LineOutcome { line: suspended, outcome: Outcome::Suspended });
    for line in blocked {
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
) -> Result<Driven<'a>, Error> {
    let mut outcomes: Vec<LineOutcome<'a>> = Vec::with_capacity(lines.len());
    let mut stops = Stops::default();
    for line in lines {
        let (outcome, cause) = match seeds.remove(&line.branch_name) {
            Some(Seed::Fixed(outcome)) => (outcome, None),
            Some(Seed::Replay) | None => {
                match line_base(&outcomes, trunk_branch, trunk_tip, line)? {
                    LineBase::Blocked { cause } => (Outcome::Blocked, Some(cause)),
                    LineBase::Ready { parent_tip, secondary_tip } => (
                        replay_line(repository, anchors, lines, line, parent_tip, secondary_tip)?,
                        None,
                    ),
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
    Ready { parent_tip: Oid, secondary_tip: Option<Oid> },
}

fn line_base(
    outcomes: &[LineOutcome<'_>],
    trunk_branch: &str,
    trunk_tip: Oid,
    line: &RestackLine,
) -> Result<LineBase, Error> {
    let Some(parent_tip) = resolved_tip(outcomes, trunk_branch, trunk_tip, &line.parent_branch)?
    else {
        return Ok(LineBase::Blocked { cause: line.parent_branch.clone() });
    };
    let secondary_tip = match &line.secondary_parent {
        Some(SecondaryParent::StackNode { parent_branch, .. }) => {
            let resolved = resolved_tip(outcomes, trunk_branch, trunk_tip, parent_branch)?;
            let Some(tip) = resolved else {
                return Ok(LineBase::Blocked { cause: parent_branch.clone() });
            };
            Some(tip)
        }
        Some(SecondaryParent::External { tip, .. }) => Some(*tip),
        None => None,
    };
    Ok(LineBase::Ready { parent_tip, secondary_tip })
}

fn resolved_tip(
    outcomes: &[LineOutcome<'_>],
    trunk_branch: &str,
    trunk_tip: Oid,
    parent_branch: &str,
) -> Result<Option<Oid>, Error> {
    if parent_branch == trunk_branch {
        return Ok(Some(trunk_tip));
    }
    Ok(outcomes
        .iter()
        .find(|entry| entry.line.branch_name == parent_branch)
        .ok_or_else(missing_line)?
        .outcome
        .tip())
}

fn unchanged(line: &RestackLine, parent_tip: Oid, secondary_tip: Option<Oid>) -> bool {
    parent_tip == line.fork
        && match (&line.secondary_parent, secondary_tip) {
            (Some(SecondaryParent::StackNode { fork, .. }), Some(tip)) => tip == *fork,
            (Some(SecondaryParent::External { .. }), Some(_)) => true,
            (None, None) => true,
            _ => false,
        }
}

fn replay_line(
    repository: &Repository,
    anchors: &mut Anchors<'_>,
    lines: &[RestackLine],
    line: &RestackLine,
    parent_tip: Oid,
    secondary_tip: Option<Oid>,
) -> Result<Outcome, Error> {
    if unchanged(line, parent_tip, secondary_tip) {
        return Ok(Outcome::Unchanged(line.original_tip));
    }
    let commits = line_commits(repository, lines, line)?;
    Ok(
        match replay_commits(
            ReplayContext { repository, anchors, lines, line },
            &commits,
            FIRST_POSITION,
            parent_tip,
            secondary_tip,
        )? {
            Replay::Replayed { tip, tier } => Outcome::Rewritten { tip, tier },
            Replay::Halted(halt) => Outcome::Halted(halt),
        },
    )
}

pub(super) fn missing_line() -> Error {
    Error::Validation { reason: LINE_MISSING.to_string() }
}

fn blocked_without_cause() -> Error {
    Error::Validation { reason: BLOCKED_WITHOUT_CAUSE.to_string() }
}
