use git2::{ErrorCode, Index, IndexEntry, Oid, Repository};
use shared_errors::{Error, Result};

use crate::repository::git_err;
use crate::structural_helper::{resolve_structurally, StructuralBlobs, StructuralResolution};

const OPERATION: &str = "stack_restack_structural";
const ENABLEMENT_KEY: &str = "gitvane.structuralMerge";
const INDEX_STAGE_MASK: u16 = 0x3000;
const NON_UTF8_PATH: &str = "structural conflict path is not valid UTF-8";
const STRUCTURAL_FILE_TOO_LARGE: &str = "structural result exceeds index entry size";
const STRUCTURAL_INDEX_INCOMPLETE: &str = "structural result left unresolved index entries";
const MAX_STRUCTURAL_RESULT_BYTES: usize = 4 * 1024 * 1024;
const MAX_STRUCTURAL_STEP_BYTES: usize = 32 * 1024 * 1024;

pub(crate) fn enabled(repository: &Repository) -> Result<bool> {
    let config = repository.config().map_err(|error| git_err(OPERATION, error))?;
    match config.get_bool(ENABLEMENT_KEY) {
        Ok(enabled) => Ok(enabled),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

pub(crate) fn attempt(repository: &Repository, index: &mut Index) -> Result<Option<Oid>> {
    let mut replacements: Vec<(Vec<u8>, IndexEntry, Vec<u8>)> = Vec::new();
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
    Ok(Some(tree))
}

fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}
