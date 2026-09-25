use shared_errors::Error;

use crate::{
    diff::resolve_tree,
    repository::{git_err, open_repository},
    validation::validated_path,
};

const BASE_TREE_PATH_OPERATION: &str = "mode_only_base_tree_path";
const HEAD_TREE_PATH_OPERATION: &str = "mode_only_head_tree_path";
const BLOB_OPERATION: &str = "mode_only_blob";

pub fn is_mode_only_change(
    repo_path: &str,
    base_commit_oid: &str,
    head_commit_oid: &str,
    repo_relative_path: &str,
) -> Result<bool, Error> {
    let path = validated_path(repo_relative_path)?;
    let repository = open_repository(repo_path)?;
    let base_tree = resolve_tree(&repository, base_commit_oid)?;
    let head_tree = resolve_tree(&repository, head_commit_oid)?;
    let base_entry = match base_tree.get_path(&path) {
        Ok(entry) => entry,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(false),
        Err(error) => return Err(git_err(BASE_TREE_PATH_OPERATION, error)),
    };
    let head_entry = match head_tree.get_path(&path) {
        Ok(entry) => entry,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(false),
        Err(error) => return Err(git_err(HEAD_TREE_PATH_OPERATION, error)),
    };
    let base_mode = base_entry.filemode();
    let head_mode = head_entry.filemode();
    if !is_blob_mode(base_mode)
        || !is_blob_mode(head_mode)
        || base_mode == head_mode
        || base_entry.id() != head_entry.id()
    {
        return Ok(false);
    }
    repository.find_blob(base_entry.id()).map_err(|error| git_err(BLOB_OPERATION, error))?;
    Ok(true)
}

pub(crate) fn is_blob_mode(mode: i32) -> bool {
    mode == i32::from(git2::FileMode::Blob) || mode == i32::from(git2::FileMode::BlobExecutable)
}

#[cfg(test)]
#[path = "../tests/unit/mode_evidence.rs"]
mod tests;
