use crate::checkout_filters::{detached_index, guarded_checkout, settle_file_timestamps};
use git2::{
    DiffOptions, ErrorCode, Index, IndexEntry, Oid, Repository, Tree, build::CheckoutBuilder,
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use std::path::Path;

use crate::GitEnvironmentPolicy;
use crate::conflict_leftovers::marker_lines;
use crate::operation_state::{WorktreeRef, worktree_ref_target, write_worktree_ref};
use crate::repository::git_err;
use crate::structural_helper::{StructuralBlobs, StructuralResolution, resolve_structurally};
use crate::structural_identity::{EntityKey, RegionIndex, index_triplet};
use crate::structural_parse::{StructuralParseOutcome, parse_structural_triplet_with_cancel};
use crate::worktree_update::read_stat;

const OPENING_MARKER: &[u8] = b"<";
const OPERATION: &str = "stack_restack_structural";
const INDEX_STAGE_MASK: u16 = 0x3000;
const NO_WORKTREE: &str = "structural conflicts need a worktree";
const NON_UTF8_PATH: &str = "structural conflict path is not valid UTF-8";
const STRUCTURAL_FILE_TOO_LARGE: &str = "structural result exceeds index entry size";
const STRUCTURAL_INDEX_INCOMPLETE: &str = "structural result left unresolved index entries";
const STRUCTURAL_ENTITY_ANALYSIS_FAILED: &str =
    "structural result could not be inspected for dropped entities";
const ENTITY_NAME_SEPARATOR: &str = "::";
const MAX_STRUCTURAL_RESULT_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_STRUCTURAL_STEP_BYTES: usize = 32 * 1024 * 1024;

pub(crate) fn resolve_merge_conflicts(
    repository: &Repository,
    index: &mut Index,
) -> Result<Vec<String>> {
    resolve_merge_conflicts_with_checkout(repository, index, true, None)
}

pub(crate) fn resolve_untouched_merge_conflicts(
    repository: &Repository,
    index: &mut Index,
) -> Result<Vec<String>> {
    let Some(written) = worktree_ref_target(repository, WorktreeRef::AutoMerge)? else {
        return Ok(Vec::new());
    };
    let written = repository.find_tree(written).map_err(|error| git_err(OPERATION, error))?;
    resolve_merge_conflicts_with_checkout(repository, index, true, Some(&written))
}

pub(crate) fn record_stop_files(
    repository: &Repository,
    policy: GitEnvironmentPolicy,
    index: &Index,
) -> Result<()> {
    if !index.has_conflicts() {
        return Ok(());
    }
    let workdir =
        repository.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKTREE.to_owned() })?;
    let mut written =
        Index::new_ext(repository.object_format()).map_err(|error| git_err(OPERATION, error))?;
    for entry in index.iter().filter(|entry| entry.flags & INDEX_STAGE_MASK == 0) {
        written.add(&entry).map_err(|error| git_err(OPERATION, error))?;
    }
    for conflict in index.conflicts().map_err(|error| git_err(OPERATION, error))? {
        let Some(mut entry) = conflict.map_err(|error| git_err(OPERATION, error))?.our else {
            continue;
        };
        let Ok(path) = std::str::from_utf8(&entry.path) else {
            continue;
        };
        let file = workdir.join(path);
        if !safe_path(path) || !file.is_file() || file.is_symlink() {
            continue;
        }
        entry.id = repository.blob_path(&file).map_err(|error| git_err(OPERATION, error))?;
        entry.flags &= !INDEX_STAGE_MASK;
        written.add(&entry).map_err(|error| git_err(OPERATION, error))?;
    }
    let tree = written.write_tree_to(repository).map_err(|error| git_err(OPERATION, error))?;
    write_worktree_ref(repository, policy, WorktreeRef::AutoMerge, tree)
}

pub(crate) fn resolve_merge_conflicts_in_memory(
    repository: &Repository,
    index: &mut Index,
) -> Result<Vec<String>> {
    resolve_merge_conflicts_with_checkout(repository, index, false, None)
}

fn resolve_merge_conflicts_with_checkout(
    repository: &Repository,
    index: &mut Index,
    checkout_resolutions: bool,
    written: Option<&Tree<'_>>,
) -> Result<Vec<String>> {
    let mut resolutions = Vec::new();
    let mut source_bytes = 0usize;
    for conflict in index.conflicts().map_err(|error| git_err(OPERATION, error))? {
        let conflict = conflict.map_err(|error| git_err(OPERATION, error))?;
        let (Some(ancestor), Some(ours), Some(theirs)) =
            (conflict.ancestor, conflict.our, conflict.their)
        else {
            continue;
        };
        if ancestor.path != ours.path
            || ours.path != theirs.path
            || ancestor.mode != ours.mode
            || ours.mode != theirs.mode
            || (ours.mode != u32::from(git2::FileMode::Blob)
                && ours.mode != u32::from(git2::FileMode::BlobExecutable))
        {
            continue;
        }
        let Ok(path) = std::str::from_utf8(&ours.path) else {
            continue;
        };
        if !safe_path(path) {
            continue;
        }
        if let Some(written) = written
            && differs_from(repository, written, path)?
        {
            continue;
        }
        let base = repository.find_blob(ancestor.id).map_err(|error| git_err(OPERATION, error))?;
        let our_blob = repository.find_blob(ours.id).map_err(|error| git_err(OPERATION, error))?;
        let their_blob =
            repository.find_blob(theirs.id).map_err(|error| git_err(OPERATION, error))?;
        let Some(next_bytes) = base
            .size()
            .checked_add(our_blob.size())
            .and_then(|size| size.checked_add(their_blob.size()))
            .and_then(|size| size.checked_add(source_bytes))
        else {
            continue;
        };
        if next_bytes > MAX_STRUCTURAL_STEP_BYTES {
            continue;
        }
        source_bytes = next_bytes;
        let blobs = StructuralBlobs {
            path,
            base: base.content(),
            ours: our_blob.content(),
            theirs: their_blob.content(),
        };
        let StructuralResolution::Resolved(bytes) = resolve_structurally(&blobs)? else {
            continue;
        };
        if bytes.len() > MAX_STRUCTURAL_RESULT_BYTES {
            continue;
        }
        if !inspect_dropped_entities(
            path,
            base.content(),
            our_blob.content(),
            their_blob.content(),
            &bytes,
        )?
        .is_empty()
        {
            continue;
        }
        resolutions.push((path.to_owned(), ours, bytes));
    }
    let mut paths = Vec::with_capacity(resolutions.len());
    let mut entries = Vec::with_capacity(resolutions.len());
    let mut checkout = CheckoutBuilder::new();
    checkout.force().disable_pathspec_match(true);
    for (path, mut entry, bytes) in resolutions {
        entry.id = repository.blob(&bytes).map_err(|error| git_err(OPERATION, error))?;
        entry.file_size = u32::try_from(bytes.len())
            .map_err(|_| Error::Validation { reason: STRUCTURAL_FILE_TOO_LARGE.to_string() })?;
        entry.flags &= !INDEX_STAGE_MASK;
        checkout.path(path.as_str()).map_err(|error| git_err(OPERATION, error))?;
        entries.push(entry);
        paths.push(path);
    }
    let writes = checkout_resolutions && !paths.is_empty();
    let _change = writes.then(|| crate::open_change::OpenChange::begin(OPERATION)).transpose()?;
    if writes {
        let mut resolved = detached_index(repository, index)?;
        replace_conflicts(&mut resolved, &paths, &entries)?;
        checkout.update_index(false);
        guarded_checkout(repository, None, Some(&resolved), &checkout)?.run(|| {
            repository
                .checkout_index(Some(&mut resolved), Some(&mut checkout))
                .map_err(|error| git_err(OPERATION, error))?;
            record_written_times(repository, &paths, &mut entries)
        })?;
        settle_file_timestamps();
    }
    replace_conflicts(index, &paths, &entries)?;
    if writes {
        index.write().map_err(|error| git_err(OPERATION, error))?;
    }
    Ok(paths)
}

fn record_written_times(
    repository: &Repository,
    paths: &[String],
    entries: &mut [IndexEntry],
) -> Result<()> {
    let workdir =
        repository.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKTREE.to_owned() })?;
    for (path, entry) in paths.iter().zip(entries) {
        let file = workdir.join(path);
        let metadata = std::fs::symlink_metadata(&file).map_err(|error| Error::Repo {
            operation: OPERATION,
            path: Some(file.clone()),
            detail: error.to_string(),
        })?;
        read_stat(entry, &metadata);
    }
    Ok(())
}

fn replace_conflicts(index: &mut Index, paths: &[String], entries: &[IndexEntry]) -> Result<()> {
    for path in paths {
        index.conflict_remove(Path::new(path)).map_err(|error| git_err(OPERATION, error))?;
    }
    for entry in entries {
        index.add(entry).map_err(|error| git_err(OPERATION, error))?;
    }
    Ok(())
}

// A recorded text without conflict markers is a resolution rerere replayed.
fn differs_from(repository: &Repository, tree: &Tree<'_>, path: &str) -> Result<bool> {
    let entry = match tree.get_path(Path::new(path)) {
        Ok(entry) => entry,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(true),
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let recorded = repository.find_blob(entry.id()).map_err(|error| git_err(OPERATION, error))?;
    let marked = marker_lines(OPENING_MARKER, recorded.content())
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    if marked.is_empty() {
        return Ok(true);
    }
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true).update_index(false);
    options.pathspec(path).map_err(|error| git_err(OPERATION, error))?;
    let changes = repository
        .diff_tree_to_workdir(Some(tree), Some(&mut options))
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(changes.deltas().len() > 0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedEntity {
    pub entity_kind: String,
    pub qualified_name: String,
    pub file_path: String,
    pub content_sha256: String,
    pub dropped_text: String,
}

pub(crate) struct StructuralReplayOutcome {
    pub tree: Oid,
    pub dropped_entities: Vec<DroppedEntity>,
}

fn entity_text<'a>(
    source: &'a [u8],
    index: &RegionIndex,
    base: &RegionIndex,
    key: &EntityKey,
) -> Result<Option<&'a [u8]>> {
    let Some(region) = index.entity(key, base)? else {
        return Ok(None);
    };
    source
        .get(region.byte_span().range())
        .map(Some)
        .ok_or_else(|| Error::Validation { reason: STRUCTURAL_ENTITY_ANALYSIS_FAILED.to_string() })
}

pub fn inspect_dropped_entities(
    path: &str,
    base: &[u8],
    ours: &[u8],
    theirs: &[u8],
    resolved: &[u8],
) -> Result<Vec<DroppedEntity>> {
    inspect_dropped_entities_with_absence(
        path,
        Some(base),
        ours,
        Some(theirs),
        Some(resolved),
        &|| false,
    )
}

pub(crate) fn inspect_dropped_entities_with_absence<F: Fn() -> bool>(
    path: &str,
    base: Option<&[u8]>,
    ours: &[u8],
    theirs: Option<&[u8]>,
    resolved: Option<&[u8]>,
    cancelled: &F,
) -> Result<Vec<DroppedEntity>> {
    let comparison_base = match base {
        Some(bytes) => bytes,
        None => ours,
    };
    let comparison_theirs = match theirs {
        Some(bytes) => bytes,
        None => ours,
    };
    let comparison_resolved = match resolved {
        Some(bytes) => bytes,
        None => ours,
    };
    let StructuralParseOutcome::Parsed(original) = parse_structural_triplet_with_cancel(
        path,
        comparison_base,
        ours,
        comparison_theirs,
        cancelled,
    )?
    else {
        return Err(Error::Validation { reason: STRUCTURAL_ENTITY_ANALYSIS_FAILED.to_string() });
    };
    let StructuralParseOutcome::Parsed(result) = parse_structural_triplet_with_cancel(
        path,
        comparison_base,
        ours,
        comparison_resolved,
        cancelled,
    )?
    else {
        return Err(Error::Validation { reason: STRUCTURAL_ENTITY_ANALYSIS_FAILED.to_string() });
    };
    let originals = index_triplet(path, &original)?;
    let results = index_triplet(path, &result)?;
    let mut dropped = Vec::new();
    for region in originals.ours().entity_regions(originals.base())? {
        let Some(key) = region.entity_key() else {
            continue;
        };
        let Some(upstream_text) = ours.get(region.byte_span().range()) else {
            return Err(Error::Validation {
                reason: STRUCTURAL_ENTITY_ANALYSIS_FAILED.to_string(),
            });
        };
        let base_text = match base {
            Some(source) => entity_text(source, originals.base(), originals.base(), key)?,
            None => None,
        };
        let result_text = match resolved {
            Some(source) => entity_text(source, results.theirs(), results.base(), key)?,
            None => None,
        };
        if base_text == Some(upstream_text) || result_text == Some(upstream_text) {
            continue;
        }
        let dropped_text = std::str::from_utf8(upstream_text)
            .map_err(|_| Error::Validation {
                reason: STRUCTURAL_ENTITY_ANALYSIS_FAILED.to_string(),
            })?
            .to_string();
        let qualified_name = key
            .scope()
            .iter()
            .map(|segment| segment.name())
            .chain(std::iter::once(key.name()))
            .collect::<Vec<_>>()
            .join(ENTITY_NAME_SEPARATOR);
        dropped.push(DroppedEntity {
            entity_kind: key.kind().to_string(),
            qualified_name,
            file_path: path.to_string(),
            content_sha256: format!("{:x}", Sha256::digest(upstream_text)),
            dropped_text,
        });
    }
    Ok(dropped)
}

pub(crate) fn attempt(
    repository: &Repository,
    index: &mut Index,
) -> Result<Option<StructuralReplayOutcome>> {
    let mut replacements: Vec<(Vec<u8>, IndexEntry, Vec<u8>)> = Vec::new();
    let mut dropped = Vec::new();
    let mut source_bytes = 0usize;
    for conflict in index.conflicts().map_err(|error| git_err(OPERATION, error))? {
        let conflict = conflict.map_err(|error| git_err(OPERATION, error))?;
        let (Some(ancestor), Some(ours), Some(theirs)) =
            (conflict.ancestor, conflict.our, conflict.their)
        else {
            return Ok(None);
        };
        if ancestor.path != ours.path
            || ours.path != theirs.path
            || ancestor.mode != ours.mode
            || ours.mode != theirs.mode
            || (ours.mode != u32::from(git2::FileMode::Blob)
                && ours.mode != u32::from(git2::FileMode::BlobExecutable))
        {
            return Ok(None);
        }
        let Ok(path) = std::str::from_utf8(&ours.path) else {
            return Ok(None);
        };
        if !safe_path(path) {
            return Ok(None);
        }
        let base = repository.find_blob(ancestor.id).map_err(|error| git_err(OPERATION, error))?;
        let our_blob = repository.find_blob(ours.id).map_err(|error| git_err(OPERATION, error))?;
        let their_blob =
            repository.find_blob(theirs.id).map_err(|error| git_err(OPERATION, error))?;
        let Some(next_bytes) = base
            .size()
            .checked_add(our_blob.size())
            .and_then(|size| size.checked_add(their_blob.size()))
            .and_then(|size| size.checked_add(source_bytes))
        else {
            return Ok(None);
        };
        if next_bytes > MAX_STRUCTURAL_STEP_BYTES {
            return Ok(None);
        }
        source_bytes = next_bytes;
        let blobs = StructuralBlobs {
            path,
            base: base.content(),
            ours: our_blob.content(),
            theirs: their_blob.content(),
        };
        match resolve_structurally(&blobs)? {
            StructuralResolution::Resolved(bytes) => {
                if bytes.len() > MAX_STRUCTURAL_RESULT_BYTES {
                    return Err(Error::Validation {
                        reason: STRUCTURAL_FILE_TOO_LARGE.to_string(),
                    });
                }
                dropped.extend(inspect_dropped_entities(
                    path,
                    base.content(),
                    our_blob.content(),
                    their_blob.content(),
                    &bytes,
                )?);
                replacements.push((ours.path.clone(), ours, bytes));
            }
            StructuralResolution::Declined(_) => return Ok(None),
        }
    }
    if replacements.is_empty() {
        return Ok(None);
    }
    replacements.sort_by(|left, right| left.0.cmp(&right.0));
    for (path, mut entry, bytes) in replacements {
        entry.id = repository.blob(&bytes).map_err(|error| git_err(OPERATION, error))?;
        entry.file_size = u32::try_from(bytes.len())
            .map_err(|_| Error::Validation { reason: STRUCTURAL_FILE_TOO_LARGE.to_string() })?;
        entry.flags &= !INDEX_STAGE_MASK;
        index
            .conflict_remove(std::path::Path::new(
                std::str::from_utf8(&path)
                    .map_err(|_| Error::Validation { reason: NON_UTF8_PATH.to_string() })?,
            ))
            .map_err(|error| git_err(OPERATION, error))?;
        index.add(&entry).map_err(|error| git_err(OPERATION, error))?;
    }
    if index.has_conflicts() {
        return Err(Error::Validation { reason: STRUCTURAL_INDEX_INCOMPLETE.to_string() });
    }
    let tree = index.write_tree_to(repository).map_err(|error| git_err(OPERATION, error))?;
    Ok(Some(StructuralReplayOutcome { tree, dropped_entities: dropped }))
}

pub(crate) fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && !path.contains('\0')
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}
