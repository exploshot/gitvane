use super::refs::RestackRepository;
use crate::checkout_filters::require_unfiltered_checkout;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use git2::build::CheckoutBuilder;
use git2::{
    CherrypickOptions, ErrorCode, ObjectType, Oid, Repository, Tree, WorktreeAddOptions,
    WorktreePruneOptions,
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, StackRejection};
use shared_types::{StackOperationId, StackPauseReason, StackResolutionTier};

use super::refs::{
    PauseRefs, base_ref, branch_ref, cancelled_ref, carry_ref, delete_ref, delete_repause_intent,
    mark_repause_picked, pick_ref, ref_tip, repause_intent, repause_picked, secondary_ref,
    write_pause_site, write_repause_intent,
};
use super::replay::{
    FIRST_PARENT, Halt, HaltCause, RecoveredHalt, Replay, ReplayContext, RestackLine, commit_like,
    conflicted_paths, is_join_merge, line_commits, merge_commit_like, recovered_halt,
    replay_commits,
};
use super::synthetic_anchor::Anchors;
use super::{
    StackOperationJournal, StackResolutionKey, record_dropped_entities,
    validate_stack_resolution_oid,
};
use crate::repository::git_err;
use crate::stack_graph::rejected;
use crate::structural_parse::{
    MAX_STRUCTURAL_BLOB_BYTES, StructuralParseOutcome, language_for_path,
    parse_structural_triplet_with_cancel,
};
use crate::structural_replay::{
    DroppedEntity, MAX_STRUCTURAL_STEP_BYTES, inspect_dropped_entities_with_absence,
};

const OPERATION: &str = "stack_restack_pause";
const PAUSE_NAME_PREFIX: &str = "ngg-restack-";
const PAUSE_NAME_DIGEST_BYTES: usize = 12;
const PAUSE_NAME_FIELD_SEPARATOR: &[u8] = b"\0";
const PAUSE_SITE_OCCUPIED: &str = "restack pause worktree path is already occupied";
const PAUSE_SITE_INCOMPLETE: &str = "restack pause site has a pick ref but no base ref";
const PICK_OUTSIDE_LINE: &str = "paused commit is not part of the branch being restacked";
const NEXT_COMMIT: usize = 1;
const PAUSE_PATH_NOT_UTF8: &str = "restack pause worktree path is not valid UTF-8";
const PAUSE_SECONDARY_MISMATCH: &str =
    "paused secondary tip does not match the join shape of the branch being restacked";
const CACHED_TREE_MISMATCH: &str = "recorded resolution checkout did not reproduce its tree";
const MAX_DROP_INSPECTION_FILES: usize = MAX_STRUCTURAL_STEP_BYTES / MAX_STRUCTURAL_BLOB_BYTES;
const MAX_DROP_INSPECTION_DELTAS: usize = MAX_DROP_INSPECTION_FILES;
const MAX_DROP_INSPECTION_DURATION: Duration = Duration::from_secs(2);
const DROP_INSPECTION_KIND: &str = "inspection_not_completed";
const DROP_INSPECTION_NAME: &str = "pause_resolution";
const DROP_INSPECTION_PATH: &str = ".";
const DROP_INSPECTION_BUDGET: &str = "Pause resolution drop inspection exceeded its budget";

fn inspection_budget_marker() -> DroppedEntity {
    DroppedEntity {
        entity_kind: DROP_INSPECTION_KIND.to_string(),
        qualified_name: DROP_INSPECTION_NAME.to_string(),
        file_path: DROP_INSPECTION_PATH.to_string(),
        content_sha256: format!("{:x}", Sha256::digest(DROP_INSPECTION_BUDGET.as_bytes())),
        dropped_text: DROP_INSPECTION_BUDGET.to_string(),
    }
}

enum BlobAt {
    Present(Vec<u8>),
    Absent,
    Oversize,
}

fn blob_at(repository: &Repository, tree: &Tree<'_>, path: &Path) -> Result<BlobAt, Error> {
    match tree.get_path(path) {
        Ok(entry) if entry.kind() == Some(ObjectType::Blob) => {
            let blob =
                repository.find_blob(entry.id()).map_err(|error| git_err(OPERATION, error))?;
            if blob.size() > MAX_STRUCTURAL_BLOB_BYTES {
                return Ok(BlobAt::Oversize);
            }
            Ok(BlobAt::Present(blob.content().to_vec()))
        }
        Ok(_) => Ok(BlobAt::Oversize),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(BlobAt::Absent),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn dropped_from_resolution(
    repository: &Repository,
    line: &RestackLine,
    picked: Oid,
    base: Oid,
    secondary_tip: Option<Oid>,
    resolved_tree: Oid,
) -> Result<Vec<DroppedEntity>, Error> {
    let picked_commit =
        repository.find_commit(picked).map_err(|error| git_err(OPERATION, error))?;
    let base_commit = repository.find_commit(base).map_err(|error| git_err(OPERATION, error))?;
    let (ancestor_tree, theirs_tree) = if is_join_merge(line, &picked_commit) {
        let secondary = secondary_tip.ok_or_else(join_tip_missing)?;
        let secondary_commit =
            repository.find_commit(secondary).map_err(|error| git_err(OPERATION, error))?;
        let ancestor_id =
            repository.merge_base(base, secondary).map_err(|error| git_err(OPERATION, error))?;
        let ancestor =
            repository.find_commit(ancestor_id).map_err(|error| git_err(OPERATION, error))?;
        (
            ancestor.tree().map_err(|error| git_err(OPERATION, error))?,
            secondary_commit.tree().map_err(|error| git_err(OPERATION, error))?,
        )
    } else {
        let parent =
            picked_commit.parent(FIRST_PARENT).map_err(|error| git_err(OPERATION, error))?;
        (
            parent.tree().map_err(|error| git_err(OPERATION, error))?,
            picked_commit.tree().map_err(|error| git_err(OPERATION, error))?,
        )
    };
    let ours_tree = base_commit.tree().map_err(|error| git_err(OPERATION, error))?;
    let resolved =
        repository.find_tree(resolved_tree).map_err(|error| git_err(OPERATION, error))?;
    let upstream_changes = repository
        .diff_tree_to_tree(Some(&ancestor_tree), Some(&ours_tree), None)
        .map_err(|error| git_err(OPERATION, error))?;
    let mut dropped = Vec::new();
    let started = Instant::now();
    let mut inspected_files = 0usize;
    let mut inspected_bytes = 0usize;
    for (inspected_deltas, change) in upstream_changes.deltas().enumerate() {
        if inspected_deltas >= MAX_DROP_INSPECTION_DELTAS
            || started.elapsed() >= MAX_DROP_INSPECTION_DURATION
        {
            dropped.push(inspection_budget_marker());
            break;
        }
        let Some(path) = change.new_file().path() else {
            continue;
        };
        let Some(path_text) = path.to_str() else {
            continue;
        };
        if language_for_path(path_text).is_none() {
            continue;
        }
        if inspected_files >= MAX_DROP_INSPECTION_FILES
            || started.elapsed() >= MAX_DROP_INSPECTION_DURATION
        {
            dropped.push(inspection_budget_marker());
            break;
        }
        inspected_files += 1;
        let BlobAt::Present(ours) = blob_at(repository, &ours_tree, path)? else {
            continue;
        };
        let ancestor = blob_at(repository, &ancestor_tree, path)?;
        let theirs = blob_at(repository, &theirs_tree, path)?;
        let result = blob_at(repository, &resolved, path)?;
        if matches!(ancestor, BlobAt::Oversize)
            || matches!(theirs, BlobAt::Oversize)
            || matches!(result, BlobAt::Oversize)
        {
            continue;
        }
        let bytes = ours.len()
            + match &ancestor {
                BlobAt::Present(bytes) => bytes.len(),
                _ => 0,
            }
            + match &theirs {
                BlobAt::Present(bytes) => bytes.len(),
                _ => 0,
            }
            + match &result {
                BlobAt::Present(bytes) => bytes.len(),
                _ => 0,
            };
        let next_bytes = inspected_bytes.checked_add(bytes);
        if next_bytes.is_none_or(|size| size > MAX_STRUCTURAL_STEP_BYTES)
            || started.elapsed() >= MAX_DROP_INSPECTION_DURATION
        {
            dropped.push(inspection_budget_marker());
            break;
        }
        inspected_bytes = next_bytes
            .ok_or_else(|| Error::Validation { reason: DROP_INSPECTION_BUDGET.to_string() })?;
        let ancestor_bytes = match &ancestor {
            BlobAt::Present(bytes) => Some(bytes.as_slice()),
            BlobAt::Absent => None,
            BlobAt::Oversize => continue,
        };
        let theirs_bytes = match &theirs {
            BlobAt::Present(bytes) => Some(bytes.as_slice()),
            BlobAt::Absent => None,
            BlobAt::Oversize => continue,
        };
        let result_bytes = match &result {
            BlobAt::Present(bytes) => Some(bytes.as_slice()),
            BlobAt::Absent => None,
            BlobAt::Oversize => continue,
        };
        let comparison_base = match ancestor_bytes {
            Some(bytes) => bytes,
            None => ours.as_slice(),
        };
        let comparison_theirs = match theirs_bytes {
            Some(bytes) => bytes,
            None => ours.as_slice(),
        };
        let comparison_result = match result_bytes {
            Some(bytes) => bytes,
            None => ours.as_slice(),
        };
        let cancelled = || started.elapsed() >= MAX_DROP_INSPECTION_DURATION;
        let parseable = matches!(
            parse_structural_triplet_with_cancel(
                path_text,
                comparison_base,
                &ours,
                comparison_theirs,
                &cancelled
            )?,
            StructuralParseOutcome::Parsed(_)
        ) && matches!(
            parse_structural_triplet_with_cancel(
                path_text,
                comparison_base,
                &ours,
                comparison_result,
                &cancelled
            )?,
            StructuralParseOutcome::Parsed(_)
        );
        if cancelled() {
            dropped.push(inspection_budget_marker());
            break;
        }
        if !parseable {
            continue;
        }
        match inspect_dropped_entities_with_absence(
            path_text,
            ancestor_bytes,
            &ours,
            theirs_bytes,
            result_bytes,
            &cancelled,
        ) {
            Ok(entities) => dropped.extend(entities),
            Err(_) if cancelled() => {
                dropped.push(inspection_budget_marker());
                break;
            }
            Err(error) => return Err(error),
        }
        if cancelled() {
            dropped.push(inspection_budget_marker());
            break;
        }
    }
    Ok(dropped)
}

pub(super) struct PauseSite {
    name: String,
    path: PathBuf,
}

impl PauseSite {
    pub fn new(worktree_root: &Path, operation_id: &StackOperationId, branch_name: &str) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(operation_id.as_str().as_bytes());
        hasher.update(PAUSE_NAME_FIELD_SEPARATOR);
        hasher.update(branch_name.as_bytes());
        let digest: String = hasher
            .finalize()
            .iter()
            .take(PAUSE_NAME_DIGEST_BYTES)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let name = format!("{PAUSE_NAME_PREFIX}{digest}");
        let path = worktree_root.join(&name);
        Self { name, path }
    }

    pub fn path_string(&self) -> Result<String, Error> {
        self.path
            .to_str()
            .map(str::to_string)
            .ok_or_else(|| Error::Validation { reason: PAUSE_PATH_NOT_UTF8.to_string() })
    }
}

pub(super) fn residue_present(
    repository: &Repository,
    worktree_root: &Path,
    operation_id: &StackOperationId,
    branch_name: &str,
) -> Result<bool, Error> {
    let site = PauseSite::new(worktree_root, operation_id, branch_name);
    if path_occupied(&site.path)? || ref_tip(repository, &branch_ref(&site.name))?.is_some() {
        return Ok(true);
    }
    match repository.find_worktree(&site.name) {
        Ok(_) => Ok(true),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(false),
        Err(err) => Err(git_err(OPERATION, err)),
    }
}

pub(super) struct Materialized {
    pub worktree_path: String,
    pub conflicted_paths: Vec<String>,
}

pub(super) enum Resolution {
    Resolved { tip: Oid, tier: StackResolutionTier },
    Paused { conflicted_paths: Vec<String>, cause: HaltCause },
}

enum CachedTreeApplication {
    Applied,
    Pruned,
}

pub(super) fn cached_tree<J: StackOperationJournal + ?Sized>(
    journal: &J,
    key: &StackResolutionKey,
) -> Result<Option<Oid>, Error> {
    journal
        .load_resolution(key)?
        .map(|value| {
            validate_stack_resolution_oid(&value)?;
            crate::validation::parse_oid(&value).map_err(|error| Error::Validation {
                reason: format!("recorded stack resolution has invalid tree oid: {error}"),
            })
        })
        .transpose()
}

pub(super) fn materialize(
    repository: &RestackRepository,
    worktree_root: &Path,
    operation_id: &StackOperationId,
    line: &RestackLine,
    halt: &Halt,
    cached_tree: Option<Oid>,
) -> Result<Materialized, Error> {
    let site = PauseSite::new(worktree_root, operation_id, &line.branch_name);
    fs::create_dir_all(worktree_root).map_err(fs_err)?;
    if path_occupied(&site.path)? {
        return Err(Error::Worktree {
            operation: OPERATION,
            detail: PAUSE_SITE_OCCUPIED.to_string(),
        });
    }
    match create_site(repository, &site, operation_id, line, halt, cached_tree) {
        Ok(materialized) => Ok(materialized),
        Err(error) => {
            remove(repository, worktree_root, operation_id, &line.branch_name)?;
            Err(error)
        }
    }
}

fn create_site(
    repository: &RestackRepository,
    site: &PauseSite,
    operation_id: &StackOperationId,
    line: &RestackLine,
    halt: &Halt,
    cached_tree: Option<Oid>,
) -> Result<Materialized, Error> {
    let _reservation = crate::checkout_reservations::lock_common(repository.commondir())?;
    let base = repository.find_commit(halt.base).map_err(|err| git_err(OPERATION, err))?;
    let transient =
        repository.branch(&site.name, &base, false).map_err(|err| git_err(OPERATION, err))?;
    let worktree = {
        let mut options = WorktreeAddOptions::new();
        options.reference(Some(transient.get()));
        repository
            .worktree(&site.name, &site.path, Some(&options))
            .map_err(|err| git_err(OPERATION, err))?
    };
    let isolated = crate::repository::open_admitted_linked_worktree(worktree.path(), OPERATION)?;
    isolated.set_head_detached(halt.base).map_err(|err| git_err(OPERATION, err))?;
    drop(transient);
    delete_ref(repository, &branch_ref(&site.name))?;
    let mut conflicted_paths = {
        let picked_commit =
            repository.find_commit(halt.picked).map_err(|err| git_err(OPERATION, err))?;
        if is_join_merge(line, &picked_commit) {
            merge_into(&isolated, halt.secondary_tip.ok_or_else(join_tip_missing)?)?
        } else {
            pick_into(&isolated, halt.picked)?
        }
    };
    if let Some(tree) = cached_tree
        && let CachedTreeApplication::Applied = apply_cached_resolution(&isolated, tree)?
    {
        conflicted_paths.clear();
    }
    write_pause_site(repository, operation_id, &line.branch_name, &pause_refs(halt))?;
    Ok(Materialized { worktree_path: site.path_string()?, conflicted_paths })
}

pub(super) fn resolution_key(
    repository: &Repository,
    line: &RestackLine,
    picked: Oid,
    base: Oid,
    secondary_tip: Option<Oid>,
) -> Result<Option<StackResolutionKey>, Error> {
    let commit = repository.find_commit(picked).map_err(|err| git_err(OPERATION, err))?;
    let (ancestor, theirs) = if is_join_merge(line, &commit) {
        let secondary = secondary_tip.ok_or_else(join_tip_missing)?;
        let ancestor_id = match repository.merge_base(base, secondary) {
            Ok(ancestor) => ancestor,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        let ancestor =
            repository.find_commit(ancestor_id).map_err(|err| git_err(OPERATION, err))?;
        let theirs = repository.find_commit(secondary).map_err(|err| git_err(OPERATION, err))?;
        (ancestor.tree_id(), theirs.tree_id())
    } else {
        let parent = commit.parent(FIRST_PARENT).map_err(|err| git_err(OPERATION, err))?;
        (parent.tree_id(), commit.tree_id())
    };
    let ours = repository.find_commit(base).map_err(|err| git_err(OPERATION, err))?;
    Ok(Some(StackResolutionKey {
        ancestor_tree: ancestor,
        ours_tree: ours.tree_id(),
        theirs_tree: theirs,
    }))
}

fn apply_cached_resolution(
    isolated: &Repository,
    tree: Oid,
) -> Result<CachedTreeApplication, Error> {
    let tree = match isolated.find_tree(tree) {
        Ok(tree) => tree,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(CachedTreeApplication::Pruned);
        }
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let mut checkout = CheckoutBuilder::new();
    checkout.force().remove_untracked(true);
    require_unfiltered_checkout(isolated, Some(tree.as_object()), None, &checkout)?
        .checkout_tree(tree.as_object(), Some(&mut checkout))
        .map_err(|err| git_err(OPERATION, err))?;
    let mut index = isolated.index().map_err(|err| git_err(OPERATION, err))?;
    index.read_tree(&tree).map_err(|err| git_err(OPERATION, err))?;
    if index.has_conflicts()
        || index.write_tree().map_err(|err| git_err(OPERATION, err))? != tree.id()
    {
        return Err(Error::Validation { reason: CACHED_TREE_MISMATCH.to_string() });
    }
    index.write().map_err(|err| git_err(OPERATION, err))?;
    Ok(CachedTreeApplication::Applied)
}

pub(super) struct PauseResolution<'a> {
    pub(super) worktree_root: &'a Path,
    pub(super) operation_id: &'a StackOperationId,
    pub(super) lines: &'a [RestackLine],
    pub(super) line: &'a RestackLine,
    pub(super) reason: StackPauseReason,
    pub(super) policy: crate::StructuralPolicy,
}

pub(super) fn resolve<J: StackOperationJournal + ?Sized>(
    repository: &RestackRepository,
    anchors: &mut Anchors<'_>,
    resolution: PauseResolution<'_>,
    journal: &mut J,
) -> Result<Resolution, Error> {
    let PauseResolution { worktree_root, operation_id, lines, line, reason, policy } = resolution;
    let site = PauseSite::new(worktree_root, operation_id, &line.branch_name);
    let not_paused =
        || rejected(StackRejection::RestackNodeNotPaused { branch_name: line.branch_name.clone() });
    let picked =
        ref_tip(repository, &pick_ref(operation_id, &line.branch_name))?.ok_or_else(not_paused)?;
    let base =
        ref_tip(repository, &base_ref(operation_id, &line.branch_name))?.ok_or_else(not_paused)?;
    let secondary_tip = ref_tip(repository, &secondary_ref(operation_id, &line.branch_name))?;
    if secondary_tip.is_some() != line.secondary_parent.is_some() {
        return Err(join_tip_missing());
    }
    let worktree = match repository.find_worktree(&site.name) {
        Ok(worktree) => worktree,
        Err(err) if err.code() == ErrorCode::NotFound => return Err(not_paused()),
        Err(err) => return Err(git_err(OPERATION, err)),
    };
    let isolated = crate::repository::open_admitted_linked_worktree(worktree.path(), OPERATION)?;
    let head = isolated
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|err| git_err(OPERATION, err))?;
    if let Some(intent) = repause_intent(repository, operation_id, &line.branch_name)?
        && head.id() == intent.base
    {
        return recover_repause(repository, &isolated, operation_id, line, &intent, journal);
    }
    if head.id() != base {
        return Err(rejected(StackRejection::RestackPauseHeadMoved {
            branch_name: line.branch_name.clone(),
            expected_oid: base.to_string(),
            observed_oid: head.id().to_string(),
        }));
    }
    delete_repause_intent(repository, operation_id, &line.branch_name)?;
    let index = isolated.index().map_err(|err| git_err(OPERATION, err))?;
    if index.has_conflicts() {
        return Err(rejected(StackRejection::RestackResolutionUnfinished {
            branch_name: line.branch_name.clone(),
            conflicted_paths: conflicted_paths(&index)?,
        }));
    }
    let tree = crate::commit::staged_tree(&isolated, |err| git_err(OPERATION, err))?.id();
    if reason == StackPauseReason::Conflict
        && let Some(key) = resolution_key(repository, line, picked, base, secondary_tip)?
    {
        journal.record_resolution(&key, tree.to_string())?;
    }
    let picked_commit = repository.find_commit(picked).map_err(|err| git_err(OPERATION, err))?;
    let parent = repository.find_commit(head.id()).map_err(|err| git_err(OPERATION, err))?;
    let resolved = if is_join_merge(line, &picked_commit) {
        let joined = secondary_tip.ok_or_else(join_tip_missing)?;
        let secondary_commit =
            repository.find_commit(joined).map_err(|err| git_err(OPERATION, err))?;
        merge_commit_like(repository, &picked_commit, tree, &parent, &secondary_commit)?
    } else {
        commit_like(repository, &picked_commit, tree, &parent)?
    };
    if matches!(reason, StackPauseReason::Conflict | StackPauseReason::JoinTreeDiverged) {
        let dropped = dropped_from_resolution(repository, line, picked, base, secondary_tip, tree)?;
        record_dropped_entities(&line.branch_name, base, resolved, dropped);
    }
    let commits = line_commits(repository, lines, line)?;
    let position = commits
        .iter()
        .position(|oid| *oid == picked)
        .ok_or_else(|| Error::Validation { reason: PICK_OUTSIDE_LINE.to_string() })?;
    let start = position + NEXT_COMMIT;
    match replay_commits(
        ReplayContext { repository, anchors, lines, line, policy },
        &commits,
        start,
        resolved,
        secondary_tip,
    )? {
        Replay::Replayed { tip, tier } => Ok(Resolution::Resolved { tip, tier }),
        Replay::Halted(halt) => {
            let intent = pause_refs(&halt);
            write_repause_intent(repository, operation_id, &line.branch_name, &intent)?;
            isolated.set_head_detached(halt.base).map_err(|err| git_err(OPERATION, err))?;
            let conflicted_paths =
                repick(repository, &isolated, operation_id, line, &intent, journal)?;
            settle_repause(repository, operation_id, line, &intent)?;
            Ok(Resolution::Paused { conflicted_paths, cause: halt.cause })
        }
    }
}

// see NGG-500: a pause site outlives a lost Paused journal write; its refs
// rebuild the pause that write would have recorded (NGG-407: not the index).
pub(super) fn recover_site(
    repository: &Repository,
    worktree_root: &Path,
    operation_id: &StackOperationId,
    line: &RestackLine,
) -> Result<Option<RecoveredHalt>, Error> {
    let Some(picked) = ref_tip(repository, &pick_ref(operation_id, &line.branch_name))? else {
        return Ok(None);
    };
    let base = ref_tip(repository, &base_ref(operation_id, &line.branch_name))?
        .ok_or_else(|| Error::Validation { reason: PAUSE_SITE_INCOMPLETE.to_string() })?;
    let secondary_tip = ref_tip(repository, &secondary_ref(operation_id, &line.branch_name))?;
    let site = PauseSite::new(worktree_root, operation_id, &line.branch_name);
    repository.find_worktree(&site.name).map_err(|err| git_err(OPERATION, err))?;
    recovered_halt(repository, line, picked, base, secondary_tip).map(Some)
}

// see NGG-500: an armed intent whose base HEAD already reached means a halt
// was interrupted; finish it and re-pause. The caller journals this pause
// and deletes the intent only once that write commits.
fn recover_repause<J: StackOperationJournal + ?Sized>(
    repository: &RestackRepository,
    isolated: &Repository,
    operation_id: &StackOperationId,
    line: &RestackLine,
    intent: &PauseRefs,
    journal: &J,
) -> Result<Resolution, Error> {
    let repicked_paths = if repause_picked(repository, operation_id, &line.branch_name)? {
        None
    } else {
        Some(repick(repository, isolated, operation_id, line, intent, journal)?)
    };
    settle_repause(repository, operation_id, line, intent)?;
    let RecoveredHalt { cause, mut conflicted_paths } =
        recovered_halt(repository, line, intent.picked, intent.base, intent.secondary_tip)?;
    if let Some(paths) = repicked_paths {
        conflicted_paths = paths;
    } else if matches!(&cause, HaltCause::Conflict)
        && let Some(key) =
            resolution_key(repository, line, intent.picked, intent.base, intent.secondary_tip)?
        && let Some(tree) = cached_tree(journal, &key)?
    {
        let mut index = isolated.index().map_err(|error| git_err(OPERATION, error))?;
        if !index.has_conflicts()
            && index.write_tree().map_err(|error| git_err(OPERATION, error))? == tree
        {
            conflicted_paths.clear();
        }
    }
    Ok(Resolution::Paused { conflicted_paths, cause })
}

fn repick<J: StackOperationJournal + ?Sized>(
    repository: &RestackRepository,
    isolated: &Repository,
    operation_id: &StackOperationId,
    line: &RestackLine,
    intent: &PauseRefs,
    journal: &J,
) -> Result<Vec<String>, Error> {
    isolated.cleanup_state().map_err(|err| git_err(OPERATION, err))?;
    let mut checkout = CheckoutBuilder::new();
    checkout.force().remove_untracked(true);
    require_unfiltered_checkout(isolated, None, None, &checkout)?
        .checkout_head(Some(&mut checkout))
        .map_err(|err| git_err(OPERATION, err))?;
    let mut conflicted_paths =
        apply_pause_pick(isolated, line, intent.picked, intent.secondary_tip)?;
    if !conflicted_paths.is_empty()
        && let Some(key) =
            resolution_key(repository, line, intent.picked, intent.base, intent.secondary_tip)?
        && let Some(tree) = cached_tree(journal, &key)?
        && let CachedTreeApplication::Applied = apply_cached_resolution(isolated, tree)?
    {
        conflicted_paths.clear();
    }
    mark_repause_picked(repository, operation_id, &line.branch_name, intent.picked)?;
    Ok(conflicted_paths)
}

// see NGG-500: the intent stays armed here; the caller deletes it only
// after journaling this pause, so a crash mid-journal can still recover.
fn settle_repause(
    repository: &RestackRepository,
    operation_id: &StackOperationId,
    line: &RestackLine,
    intent: &PauseRefs,
) -> Result<(), Error> {
    write_pause_site(repository, operation_id, &line.branch_name, intent)
}

fn pause_refs(halt: &Halt) -> PauseRefs {
    PauseRefs {
        picked: halt.picked,
        base: halt.base,
        secondary_tip: halt.secondary_tip,
        carry: halt.carry.as_ref().map(|carry| carry.tip),
    }
}

pub(super) fn remove(
    repository: &RestackRepository,
    worktree_root: &Path,
    operation_id: &StackOperationId,
    branch_name: &str,
) -> Result<(), Error> {
    let _reservation = crate::checkout_reservations::lock_common(repository.commondir())?;
    let site = PauseSite::new(worktree_root, operation_id, branch_name);
    match repository.find_worktree(&site.name) {
        Ok(worktree) => {
            let mut options = WorktreePruneOptions::new();
            options.valid(true).working_tree(true).locked(true);
            worktree.prune(Some(&mut options)).map_err(|err| git_err(OPERATION, err))?;
        }
        Err(err) if err.code() == ErrorCode::NotFound => {}
        Err(err) => return Err(git_err(OPERATION, err)),
    }
    if path_occupied(&site.path)? {
        fs::remove_dir_all(&site.path).map_err(fs_err)?;
    }
    delete_ref(repository, &branch_ref(&site.name))?;
    delete_ref(repository, &cancelled_ref(operation_id, branch_name))?;
    delete_ref(repository, &carry_ref(operation_id, branch_name))?;
    delete_ref(repository, &pick_ref(operation_id, branch_name))?;
    delete_ref(repository, &base_ref(operation_id, branch_name))?;
    delete_ref(repository, &secondary_ref(operation_id, branch_name))?;
    delete_repause_intent(repository, operation_id, branch_name)
}

fn apply_pause_pick(
    isolated: &Repository,
    line: &RestackLine,
    picked: Oid,
    secondary_tip: Option<Oid>,
) -> Result<Vec<String>, Error> {
    let commit = isolated.find_commit(picked).map_err(|err| git_err(OPERATION, err))?;
    if is_join_merge(line, &commit) {
        merge_into(isolated, secondary_tip.ok_or_else(join_tip_missing)?)
    } else {
        pick_into(isolated, picked)
    }
}

pub(super) fn pause_path(
    worktree_root: &Path,
    operation_id: &StackOperationId,
    branch_name: &str,
) -> Result<String, Error> {
    PauseSite::new(worktree_root, operation_id, branch_name).path_string()
}

fn pick_into(isolated: &Repository, picked: Oid) -> Result<Vec<String>, Error> {
    let commit = isolated.find_commit(picked).map_err(|err| git_err(OPERATION, err))?;
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().allow_conflicts(true).conflict_style_merge(true);
    let mut options = CherrypickOptions::new();
    options.checkout_builder(checkout);
    isolated.cherrypick(&commit, Some(&mut options)).map_err(|err| git_err(OPERATION, err))?;
    let index = isolated.index().map_err(|err| git_err(OPERATION, err))?;
    conflicted_paths(&index)
}

fn merge_into(isolated: &Repository, secondary_tip: Oid) -> Result<Vec<String>, Error> {
    let annotated =
        isolated.find_annotated_commit(secondary_tip).map_err(|err| git_err(OPERATION, err))?;
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().allow_conflicts(true).conflict_style_merge(true);
    isolated
        .merge(&[&annotated], None, Some(&mut checkout))
        .map_err(|err| git_err(OPERATION, err))?;
    let index = isolated.index().map_err(|err| git_err(OPERATION, err))?;
    conflicted_paths(&index)
}

pub(super) fn path_occupied(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(fs_err(err)),
    }
}

fn fs_err(err: std::io::Error) -> Error {
    Error::Worktree { operation: OPERATION, detail: err.to_string() }
}

fn join_tip_missing() -> Error {
    Error::Validation { reason: PAUSE_SECONDARY_MISMATCH.to_string() }
}
