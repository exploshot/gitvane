use std::collections::{BTreeMap, BTreeSet};

use git2::{Commit, Index, Oid, Repository, Sort};
use shared_errors::{Error, StackRejection};
use shared_types::StackEdge;

use super::synthetic_anchor::{Anchors, Transport};
use super::StackRestackCancellation;
use crate::repository::git_err;
use crate::stack_graph::{rejected, ValidatedStack};

pub const STACK_RESTACK_MAX_REPLAY_COMMITS: usize = 10_000;

const OPERATION: &str = "stack_restack_replay";
pub(super) const SINGLE_PARENT: usize = 1;
pub(super) const FIRST_PARENT: usize = 0;
const FIRST_POSITION: usize = 0;
const NON_MERGE_MAINLINE: u32 = 0;
const NON_UTF8_MESSAGE: &str = "commit message is not valid UTF-8";
const NON_UTF8_PATH: &str = "conflicted path is not valid UTF-8";
const CONFLICT_WITHOUT_PATH: &str = "conflict entry carries no path";
const LINE_MISSING: &str = "restack line is missing for a stack node";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RestackLine {
    pub branch_name: String,
    pub parent_branch: String,
    pub fork: Oid,
    pub original_tip: Oid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Conflict {
    pub base: Oid,
    pub picked: Oid,
}

pub(super) enum Replay {
    Clean(Oid),
    CleanViaSyntheticAnchor(Oid),
    Conflicted(Conflict),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    Unchanged(Oid),
    Rewritten(Oid),
    RewrittenViaSyntheticAnchor(Oid),
    Skipped(Oid),
    Settled(Oid),
    Conflicted(Conflict),
    Held,
    Suspended,
    Blocked,
}

impl Outcome {
    fn tip(&self) -> Option<Oid> {
        match self {
            Self::Unchanged(tip)
            | Self::Rewritten(tip)
            | Self::RewrittenViaSyntheticAnchor(tip)
            | Self::Skipped(tip)
            | Self::Settled(tip) => Some(*tip),
            Self::Conflicted(_) | Self::Held | Self::Suspended | Self::Blocked => None,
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

pub(super) struct Suspension {
    pub branch_name: String,
    pub blocked: Vec<String>,
}

impl Suspension {
    pub fn owed(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.branch_name.as_str()).chain(self.blocked.iter().map(String::as_str))
    }
}

pub(super) struct Driven<'a> {
    pub outcomes: Vec<LineOutcome<'a>>,
    pub suspension: Option<Suspension>,
}

pub(super) fn restack_lines(
    validated: &ValidatedStack,
    original_tips: &BTreeMap<String, Oid>,
) -> Result<Vec<RestackLine>, Error> {
    let stack = validated.stack();
    let mut edges_by_child: BTreeMap<&str, Vec<&StackEdge>> = BTreeMap::new();
    for edge in &stack.edges {
        edges_by_child.entry(edge.child_branch.as_str()).or_default().push(edge);
    }
    validated
        .ordered_nodes()
        .iter()
        .map(|node| {
            let edges = edges_by_child.get(node.branch_name.as_str()).map(Vec::as_slice);
            let [edge] = edges.ok_or_else(missing_line)? else {
                return Err(rejected(StackRejection::JoinRestackUnsupported {
                    branch_name: node.branch_name.clone(),
                }));
            };
            let original_tip =
                original_tips.get(&node.branch_name).copied().ok_or_else(missing_line)?;
            Ok(RestackLine {
                branch_name: node.branch_name.clone(),
                parent_branch: edge.parent_branch.clone(),
                fork: Oid::from_str(&edge.fork_oid).map_err(|err| git_err(OPERATION, err))?,
                original_tip,
            })
        })
        .collect()
}

pub(super) fn descendants(lines: &[RestackLine], branch_name: &str) -> Vec<String> {
    let mut reached: BTreeSet<&str> = BTreeSet::from([branch_name]);
    let mut ordered = Vec::new();
    for line in lines {
        if reached.contains(line.parent_branch.as_str()) {
            reached.insert(line.branch_name.as_str());
            ordered.push(line.branch_name.clone());
        }
    }
    ordered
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
    let mut walk = repository.revwalk().map_err(|err| git_err(OPERATION, err))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE).map_err(|err| git_err(OPERATION, err))?;
    walk.push(line.original_tip).map_err(|err| git_err(OPERATION, err))?;
    for oid in hidden {
        walk.hide(oid).map_err(|err| git_err(OPERATION, err))?;
    }
    let mut commits = Vec::new();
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
            return Err(rejected(StackRejection::RestackMergeCommitUnsupported {
                branch_name: line.branch_name.clone(),
                commit_oid: oid.to_string(),
            }));
        }
        commits.push(oid);
    }
    Ok(commits)
}

pub(super) fn replay_commits(
    repository: &Repository,
    anchors: &mut Anchors<'_>,
    lines: &[RestackLine],
    line: &RestackLine,
    commits: &[Oid],
    start: usize,
    onto: Oid,
) -> Result<Replay, Error> {
    let mut base = onto;
    let mut tier_two: Option<Option<Transport<'_>>> = None;
    let mut used_synthetic_anchor = false;
    for (position, picked) in commits.iter().enumerate().skip(start) {
        let picked_commit =
            repository.find_commit(*picked).map_err(|err| git_err(OPERATION, err))?;
        let base_commit = repository.find_commit(base).map_err(|err| git_err(OPERATION, err))?;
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
                return Ok(Replay::Conflicted(Conflict { base, picked: *picked }));
            };
            used_synthetic_anchor = true;
            tree
        } else {
            index.write_tree_to(repository).map_err(|err| git_err(OPERATION, err))?
        };
        base = commit_like(repository, &picked_commit, tree, &base_commit)?;
    }
    Ok(if used_synthetic_anchor {
        Replay::CleanViaSyntheticAnchor(base)
    } else {
        Replay::Clean(base)
    })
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
    let mut requested = false;
    for (index, line) in lines.iter().enumerate() {
        if !requested {
            requested = cancellation.cancellation_requested()?;
        }
        let parent_tip = parent_tip(&outcomes, trunk_branch, trunk_tip, line)?;
        if requested && suspendable(line, parent_tip) {
            return suspend(lines, index, outcomes);
        }
        let outcome = replay_line(repository, anchors, lines, line, parent_tip)?;
        outcomes.push(LineOutcome { line, outcome });
    }
    Ok(Driven { outcomes, suspension: None })
}

fn suspend<'a>(
    lines: &'a [RestackLine],
    index: usize,
    mut outcomes: Vec<LineOutcome<'a>>,
) -> Result<Driven<'a>, Error> {
    let remaining = lines.get(index..).ok_or_else(missing_line)?;
    let (suspended, blocked) = remaining.split_first().ok_or_else(missing_line)?;
    outcomes.push(LineOutcome { line: suspended, outcome: Outcome::Suspended });
    for line in blocked {
        outcomes.push(LineOutcome { line, outcome: Outcome::Blocked });
    }
    Ok(Driven {
        outcomes,
        suspension: Some(Suspension {
            branch_name: suspended.branch_name.clone(),
            blocked: blocked.iter().map(|line| line.branch_name.clone()).collect(),
        }),
    })
}

pub(super) fn drive_seeded<'a>(
    repository: &Repository,
    anchors: &mut Anchors<'_>,
    trunk_branch: &str,
    trunk_tip: Oid,
    lines: &'a [RestackLine],
    mut seeds: BTreeMap<String, Seed>,
) -> Result<Vec<LineOutcome<'a>>, Error> {
    let mut outcomes: Vec<LineOutcome<'a>> = Vec::with_capacity(lines.len());
    for line in lines {
        let outcome = match seeds.remove(&line.branch_name) {
            Some(Seed::Fixed(outcome)) => outcome,
            Some(Seed::Replay) | None => {
                let parent_tip = parent_tip(&outcomes, trunk_branch, trunk_tip, line)?;
                replay_line(repository, anchors, lines, line, parent_tip)?
            }
        };
        outcomes.push(LineOutcome { line, outcome });
    }
    Ok(outcomes)
}

fn parent_tip(
    outcomes: &[LineOutcome<'_>],
    trunk_branch: &str,
    trunk_tip: Oid,
    line: &RestackLine,
) -> Result<Option<Oid>, Error> {
    if line.parent_branch == trunk_branch {
        return Ok(Some(trunk_tip));
    }
    Ok(outcomes
        .iter()
        .find(|entry| entry.line.branch_name == line.parent_branch)
        .ok_or_else(missing_line)?
        .outcome
        .tip())
}

fn suspendable(line: &RestackLine, parent_tip: Option<Oid>) -> bool {
    parent_tip.is_some_and(|base| base != line.fork)
}

fn replay_line(
    repository: &Repository,
    anchors: &mut Anchors<'_>,
    lines: &[RestackLine],
    line: &RestackLine,
    parent_tip: Option<Oid>,
) -> Result<Outcome, Error> {
    let Some(base) = parent_tip else {
        return Ok(Outcome::Blocked);
    };
    if base == line.fork {
        return Ok(Outcome::Unchanged(line.original_tip));
    }
    let commits = line_commits(repository, lines, line)?;
    Ok(match replay_commits(repository, anchors, lines, line, &commits, FIRST_POSITION, base)? {
        Replay::Clean(tip) => Outcome::Rewritten(tip),
        Replay::CleanViaSyntheticAnchor(tip) => Outcome::RewrittenViaSyntheticAnchor(tip),
        Replay::Conflicted(conflict) => Outcome::Conflicted(conflict),
    })
}

pub(super) fn missing_line() -> Error {
    Error::Validation { reason: LINE_MISSING.to_string() }
}
