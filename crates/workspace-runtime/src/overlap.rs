use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{
    ChangedFileRanges, ChangedLineRange, OverlapRelation, OverlapTruncated, OverlapUnavailable,
    OverlapUnavailableReason, Stack, Worktree, WorktreeOverlap, WorktreeOverlapReport,
};

const MAX_ACTIVE_WORKTREES: usize = 128;
const MAX_CACHED_DIFF_BYTES: usize = 512 * 1024;
pub const MAX_IDLE_OVERLAP_SEQUENCES: usize = 128;
const INVALID_WORKTREE: &str = "worktree is not registered with the repository";
const GENERATION_ENCODING: &str = "overlap generation cannot be encoded";
const OVERLAP_COORDINATOR_UNAVAILABLE: &str = "overlap coordinator is unavailable";
const OVERLAP_SEQUENCE_EXHAUSTED: &str = "overlap request sequence exhausted";
const OVERLAP_SUPERSEDED: &str = "superseded by a newer overlap request";
const OVERLAP_INVALIDATED: &str = "overlap request was invalidated";
const OVERLAP_QUERY: &str = "gitvane:overlap";

#[derive(Default)]
pub struct OverlapCoordinator {
    state: Arc<Mutex<OverlapCoordinatorState>>,
    next_sequence: AtomicU32,
}

#[derive(Default)]
struct OverlapCoordinatorState {
    repositories: HashMap<PathBuf, Arc<OverlapRepository>>,
    aliases: HashMap<String, PathBuf>,
    pending: BTreeSet<u32>,
    pending_aliases: HashMap<String, PendingAlias>,
    idle_sequences: HashMap<PathBuf, u32>,
    evicted_sequences: HashMap<PathBuf, u32>,
}

#[derive(Default)]
struct PendingAlias {
    sequence: u32,
    invalidation_sequence: u32,
    count: usize,
}

#[derive(Default)]
struct OverlapRepository {
    sequence: AtomicU32,
    invalidation_sequence: AtomicU32,
    gate: Arc<tokio::sync::Mutex<()>>,
    index: Mutex<OverlapIndex>,
}

pub struct OverlapRequest {
    repository: Arc<OverlapRepository>,
    state: Arc<Mutex<OverlapCoordinatorState>>,
    sequence: u32,
}

pub struct OverlapBegin {
    state: Arc<Mutex<OverlapCoordinatorState>>,
    alias: String,
    sequence: u32,
}

impl OverlapCoordinator {
    pub fn begin(&self, repo_path: &str) -> Result<OverlapBegin, Error> {
        let mut state = self.state.lock().map_err(|_| coordinator_error())?;
        let sequence = self.next_sequence()?;
        cancel_alias(&mut state, repo_path, sequence, false);
        state.pending.insert(sequence);
        let alias = state.pending_aliases.entry(repo_path.to_owned()).or_default();
        alias.sequence = alias.sequence.max(sequence);
        alias.count += 1;
        Ok(OverlapBegin { state: Arc::clone(&self.state), alias: repo_path.to_owned(), sequence })
    }

    pub fn invalidate(&self, repo_path: &str) -> Result<(), Error> {
        let mut state = self.state.lock().map_err(|_| coordinator_error())?;
        let sequence = self.next_sequence()?;
        cancel_alias(&mut state, repo_path, sequence, true);
        prune_idle(&mut state, None);
        Ok(())
    }

    fn next_sequence(&self) -> Result<u32, Error> {
        self.next_sequence
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| current.checked_add(1))
            .map(|previous| previous + 1)
            .map_err(|_| Error::Validation { reason: OVERLAP_SEQUENCE_EXHAUSTED.to_owned() })
    }

    pub fn retained_counts(&self) -> Result<(usize, usize, usize), Error> {
        let state = self.state.lock().map_err(|_| coordinator_error())?;
        Ok((state.repositories.len(), state.aliases.len(), state.idle_sequences.len()))
    }
}

impl OverlapBegin {
    pub fn request(self, repo_path: &str, common: PathBuf) -> Result<OverlapRequest, Error> {
        let mut state = self.state.lock().map_err(|_| coordinator_error())?;
        let invalidated_before_registration = state
            .pending_aliases
            .get(&self.alias)
            .is_some_and(|alias| alias.invalidation_sequence > self.sequence);
        if state
            .pending_aliases
            .get(&self.alias)
            .is_some_and(|alias| alias.sequence > self.sequence)
            || state.idle_sequences.get(&common).is_some_and(|sequence| *sequence > self.sequence)
            || state
                .evicted_sequences
                .get(&common)
                .is_some_and(|sequence| *sequence > self.sequence)
        {
            return Err(if invalidated_before_registration {
                invalidated(self.sequence)
            } else {
                superseded(self.sequence)
            });
        }
        let repository = state
            .repositories
            .entry(common.clone())
            .or_insert_with(|| Arc::new(OverlapRepository::default()));
        let previous = repository.sequence.fetch_max(self.sequence, Ordering::AcqRel);
        if previous > self.sequence {
            return Err(
                if repository.invalidation_sequence.load(Ordering::Acquire) > self.sequence {
                    invalidated(self.sequence)
                } else {
                    superseded(self.sequence)
                },
            );
        }
        let repository = Arc::clone(repository);
        state.idle_sequences.remove(&common);
        state.evicted_sequences.remove(&common);
        state.aliases.insert(repo_path.to_owned(), common);
        Ok(OverlapRequest { repository, state: Arc::clone(&self.state), sequence: self.sequence })
    }
}

impl Drop for OverlapBegin {
    fn drop(&mut self) {
        let result = self.state.lock().map_err(|_| coordinator_error()).map(|mut state| {
            state.pending.remove(&self.sequence);
            if let Some(alias) = state.pending_aliases.get_mut(&self.alias) {
                alias.count -= 1;
                if alias.count == 0 {
                    state.pending_aliases.remove(&self.alias);
                }
            }
            prune_idle(&mut state, None);
        });
        if let Err(error) = result {
            eprintln!("{error}");
        }
    }
}

impl Drop for OverlapRequest {
    fn drop(&mut self) {
        let result = self.state.lock().map_err(|_| coordinator_error()).map(|mut state| {
            prune_idle(&mut state, Some(&self.repository));
        });
        if let Err(error) = result {
            eprintln!("{error}");
        }
    }
}

fn cancel_alias(
    state: &mut OverlapCoordinatorState,
    repo_path: &str,
    sequence: u32,
    invalidate: bool,
) {
    if let Some(alias) = state.pending_aliases.get_mut(repo_path) {
        alias.sequence = alias.sequence.max(sequence);
        if invalidate {
            alias.invalidation_sequence = alias.invalidation_sequence.max(sequence);
        }
    }
    if let Some(repository) =
        state.aliases.get(repo_path).and_then(|identity| state.repositories.get(identity))
    {
        if invalidate {
            repository.invalidation_sequence.fetch_max(sequence, Ordering::AcqRel);
        }
        repository.sequence.fetch_max(sequence, Ordering::AcqRel);
    }
}

fn prune_idle(state: &mut OverlapCoordinatorState, releasing: Option<&Arc<OverlapRepository>>) {
    let oldest_pending = state.pending.first().copied();
    let OverlapCoordinatorState {
        repositories, aliases, idle_sequences, evicted_sequences, ..
    } = state;
    repositories.retain(|identity, repository| {
        let retained = usize::from(releasing.is_some_and(|value| Arc::ptr_eq(value, repository)));
        if Arc::strong_count(repository) > 1 + retained {
            return true;
        }
        let sequence = repository.sequence.load(Ordering::Acquire);
        if oldest_pending.is_some_and(|pending| pending < sequence) {
            idle_sequences.insert(identity.clone(), sequence);
        }
        false
    });
    aliases.retain(|_, identity| repositories.contains_key(identity));
    if let Some(oldest_pending) = oldest_pending {
        idle_sequences.retain(|_, sequence| *sequence > oldest_pending);
        evicted_sequences.retain(|_, sequence| *sequence > oldest_pending);
        while idle_sequences.len() > MAX_IDLE_OVERLAP_SEQUENCES {
            if let Some((identity, sequence)) =
                idle_sequences.iter().min_by_key(|(_, sequence)| *sequence)
            {
                let identity = identity.clone();
                evicted_sequences.insert(identity.clone(), *sequence);
                idle_sequences.remove(&identity);
            }
        }
    } else {
        idle_sequences.clear();
        evicted_sequences.clear();
    }
}

impl OverlapRequest {
    pub async fn enter(&self) -> Result<tokio::sync::OwnedMutexGuard<()>, Error> {
        let guard = Arc::clone(&self.repository.gate).lock_owned().await;
        self.checkpoint()?;
        Ok(guard)
    }

    pub fn checkpoint(&self) -> Result<(), Error> {
        if self.repository.sequence.load(Ordering::Acquire) != self.sequence {
            return Err(
                if self.repository.invalidation_sequence.load(Ordering::Acquire) > self.sequence {
                    invalidated(self.sequence)
                } else {
                    superseded(self.sequence)
                },
            );
        }
        Ok(())
    }

    pub fn assess(
        &self,
        repo_path: &str,
        worktrees: &[Worktree],
        stacks: &[Stack],
    ) -> Result<WorktreeOverlapReport, Error> {
        self.checkpoint()?;
        self.repository
            .index
            .lock()
            .map_err(|_| coordinator_error())?
            .assess_overlaps_with_checkpoint(repo_path, worktrees, stacks, || self.checkpoint())
    }
}

fn coordinator_error() -> Error {
    Error::Ipc { detail: OVERLAP_COORDINATOR_UNAVAILABLE.to_owned() }
}

fn superseded(sequence: u32) -> Error {
    Error::JobCancelled {
        query_key: OVERLAP_QUERY.to_owned(),
        sequence,
        reason: OVERLAP_SUPERSEDED.to_owned(),
        cause: shared_errors::JobCancellationCause::SupersededByNewerRequest,
    }
}

fn invalidated(sequence: u32) -> Error {
    Error::JobCancelled {
        query_key: OVERLAP_QUERY.to_owned(),
        sequence,
        reason: OVERLAP_INVALIDATED.to_owned(),
        cause: shared_errors::JobCancellationCause::Other,
    }
}

#[derive(Default)]
pub struct OverlapIndex {
    previous: Option<WorktreeOverlapReport>,
}

impl OverlapIndex {
    pub fn assess_overlaps(
        &mut self,
        repo_path: &str,
        worktrees: &[Worktree],
        stacks: &[Stack],
    ) -> Result<WorktreeOverlapReport, Error> {
        self.assess_overlaps_with_checkpoint(repo_path, worktrees, stacks, || Ok(()))
    }

    pub fn assess_overlaps_with_checkpoint(
        &mut self,
        repo_path: &str,
        worktrees: &[Worktree],
        stacks: &[Stack],
        mut checkpoint: impl FnMut() -> Result<(), Error>,
    ) -> Result<WorktreeOverlapReport, Error> {
        checkpoint()?;
        if worktrees.len() > MAX_ACTIVE_WORKTREES {
            return Err(Error::Validation {
                reason: "active worktree count exceeds the overlap bound".to_owned(),
            });
        }
        let registered: BTreeMap<String, Worktree> = git_engine::list_worktrees(repo_path)?
            .into_iter()
            .map(|worktree| (worktree.path.clone(), worktree))
            .collect();
        checkpoint()?;
        for worktree in worktrees {
            if !registered
                .get(&worktree.path)
                .is_some_and(|record| record.branch_name == worktree.branch_name)
            {
                return Err(Error::Validation { reason: INVALID_WORKTREE.to_owned() });
            }
        }
        let mut overlaps = Vec::new();
        let mut change_digests = BTreeMap::new();
        let mut unavailable = Vec::new();
        let mut branch_heads = BTreeMap::new();
        for owner in worktrees {
            checkpoint()?;
            let reason = if let Some(reason) = worktree_unavailable_reason(&owner.path)? {
                Some(reason)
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
                Err(error) => match worktree_unavailable_reason(&owner.path)? {
                    Some(reason) => {
                        unavailable.push(OverlapUnavailable { owner: owner.path.clone(), reason });
                    }
                    None => return Err(error),
                },
            }
        }
        let mut truncated = BTreeMap::<String, OverlapTruncated>::new();
        let mut cached_diffs = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut ordered: Vec<_> = worktrees.iter().collect();
        ordered.sort_by(|left, right| left.path.cmp(&right.path));
        for (position, left) in ordered.iter().enumerate() {
            checkpoint()?;
            for right in ordered.iter().skip(position + 1) {
                checkpoint()?;
                if left.path == right.path {
                    continue;
                }
                let pair = if left.path < right.path { (left, right) } else { (right, left) };
                if !seen.insert((pair.0.path.clone(), pair.1.path.clone())) {
                    continue;
                }
                let relation = relation(pair.0, pair.1, stacks);
                let (Some(left_head), Some(right_head)) =
                    (branch_heads.get(&pair.0.path), branch_heads.get(&pair.1.path))
                else {
                    continue;
                };
                let base = git_engine::resolve_merge_base(repo_path, left_head, right_head)?;
                let left_files = load_changed_ranges(
                    pair.0,
                    &base,
                    &mut cached_diffs,
                    &mut change_digests,
                    &mut unavailable,
                    &mut truncated,
                )?;
                checkpoint()?;
                let right_files = load_changed_ranges(
                    pair.1,
                    &base,
                    &mut cached_diffs,
                    &mut change_digests,
                    &mut unavailable,
                    &mut truncated,
                )?;
                checkpoint()?;
                let (Some((left_files, left_bytes)), Some((right_files, right_bytes))) =
                    (left_files, right_files)
                else {
                    continue;
                };
                if left_bytes > MAX_CACHED_DIFF_BYTES
                    || right_bytes > MAX_CACHED_DIFF_BYTES.saturating_sub(left_bytes)
                {
                    mark_cache_truncated(&pair.0.path, &mut truncated);
                    mark_cache_truncated(&pair.1.path, &mut truncated);
                    continue;
                }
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
        let entries: Vec<_> =
            change_digests.iter().map(|((owner, base), digest)| (owner, base, digest)).collect();
        let bytes = serde_json::to_vec(&(&entries, &overlaps, &unavailable, &truncated))
            .map_err(|_| Error::Validation { reason: GENERATION_ENCODING.to_owned() })?;
        let generation = format!("{:x}", Sha256::digest(bytes));
        checkpoint()?;
        if let Some(previous) = &self.previous
            && previous.generation == generation
        {
            return Ok(previous.clone());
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

fn load_changed_ranges(
    owner: &Worktree,
    base: &str,
    cached_diffs: &mut BTreeMap<
        (String, String),
        Option<(shared_types::WorktreeChangedRanges, usize)>,
    >,
    change_digests: &mut BTreeMap<(String, String), String>,
    unavailable: &mut Vec<OverlapUnavailable>,
    truncated: &mut BTreeMap<String, OverlapTruncated>,
) -> Result<Option<(shared_types::WorktreeChangedRanges, usize)>, Error> {
    let key = (owner.path.clone(), base.to_owned());
    if let Some(cached) = cached_diffs.get(&key) {
        return Ok(cached.clone());
    }
    if unavailable.iter().any(|entry| entry.owner == owner.path) {
        return Ok(None);
    }
    if let Some(reason) = worktree_unavailable_reason(&owner.path)? {
        unavailable.push(OverlapUnavailable { owner: owner.path.clone(), reason });
        return Ok(None);
    }
    match git_engine::changed_ranges_bounded(&owner.path, base, MAX_CACHED_DIFF_BYTES) {
        Ok(git_engine::BoundedChangedRanges::Complete { files, bytes: byte_count }) => {
            record_truncation(&owner.path, &files, truncated);
            let bytes = serde_json::to_vec(&files)
                .map_err(|_| Error::Validation { reason: GENERATION_ENCODING.to_owned() })?;
            change_digests.insert(key, format!("{:x}", Sha256::digest(&bytes)));
            cached_diffs
                .insert((owner.path.clone(), base.to_owned()), Some((files.clone(), byte_count)));
            Ok(Some((files, byte_count)))
        }
        Ok(git_engine::BoundedChangedRanges::Truncated) => {
            mark_cache_truncated(&owner.path, truncated);
            cached_diffs.insert(key, None);
            Ok(None)
        }
        Err(error) => match worktree_unavailable_reason(&owner.path)? {
            Some(reason) => {
                unavailable.push(OverlapUnavailable { owner: owner.path.clone(), reason });
                cached_diffs.insert(key, None);
                Ok(None)
            }
            None => Err(error),
        },
    }
}

fn mark_cache_truncated(owner: &str, truncated: &mut BTreeMap<String, OverlapTruncated>) {
    let entry = truncated.entry(owner.to_owned()).or_insert_with(|| OverlapTruncated {
        owner: owner.to_owned(),
        files: false,
        paths: Vec::new(),
    });
    entry.files = true;
}

fn worktree_unavailable_reason(path: &str) -> Result<Option<OverlapUnavailableReason>, Error> {
    match git_engine::repository_metadata(path) {
        Ok(_) => Ok(None),
        Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
            Ok(Some(match git_engine::repository_unavailable_reason(std::path::Path::new(path)) {
                shared_types::RepositoryUnavailableReason::Missing => {
                    OverlapUnavailableReason::Missing
                }
                _ => OverlapUnavailableReason::CannotOpen,
            }))
        }
        Err(error) => Err(error),
    }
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
            if ranges_intersect(left_range, right_range, &left.ranges, &right.ranges) {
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

fn ranges_intersect(
    left: &ChangedLineRange,
    right: &ChangedLineRange,
    left_ranges: &[ChangedLineRange],
    right_ranges: &[ChangedLineRange],
) -> bool {
    match (left.start == left.end, right.start == right.end) {
        (true, true) => left.start == right.start,
        (true, false) => {
            edit_spans_anchor(right_ranges, left.start) && touches_anchor_side(right, left.start)
        }
        (false, true) => {
            edit_spans_anchor(left_ranges, right.start) && touches_anchor_side(left, right.start)
        }
        (false, false) => left.start < right.end && right.start < left.end,
    }
}

fn edit_spans_anchor(ranges: &[ChangedLineRange], anchor: u32) -> bool {
    let Some(next_line) = anchor.checked_add(1) else {
        return false;
    };
    ranges.iter().any(|range| range.start <= anchor && anchor < range.end)
        && ranges.iter().any(|range| range.start <= next_line && next_line < range.end)
}

fn touches_anchor_side(range: &ChangedLineRange, anchor: u32) -> bool {
    range.start <= anchor.saturating_add(1) && anchor < range.end
}
