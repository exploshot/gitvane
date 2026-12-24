use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{ErrorCode, ObjectType, Repository, RepositoryState};
use shared_errors::Error;
use shared_types::{DiscardOperation, MergeCleanup, MergeOutcome, MergeStatus};

use crate::discard::{DiscardRequest, Files, capture_around, marked_changes, standing};
use crate::git_environment::{GitEnvironmentPolicy, capture_capped_output};
use crate::merge::{
    command, head_oid, output_error, process_error, remove_structural_merge_record,
};
use crate::repository::{git_err, open_repository};
use crate::reset::{diff_paths, resized_paths};

const OPERATION: &str = "merge_discard";
const RESET: &str = "reset";
const HARD: &str = "--hard";
const HEAD: &str = "HEAD";
const MAX_COMMAND_DIAGNOSTIC_BYTES: usize = 256 * 1024;
const NOT_IN_MERGE: &str = "repository is not in a merge";
const MERGE_STATE_REMAINS: &str = "merge state remains after discarding the merge";

fn git_error(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

pub(crate) fn discard_merge(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    confirm_without_backup: bool,
    confirmed_unsaved_paths: &[String],
) -> Result<MergeOutcome, Error> {
    let repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Merge {
        return Err(Error::Validation { reason: NOT_IN_MERGE.to_owned() });
    }
    let head_tree = repo.head().and_then(|head| head.peel_to_tree()).map_err(git_error)?;
    let index = repo.index().map_err(git_error)?;
    let staged_paths = diff_paths(
        &repo.diff_tree_to_index(Some(&head_tree), Some(&index), None).map_err(git_error)?,
    );
    let mut workdir_paths = diff_paths(
        &repo.diff_tree_to_workdir_with_index(Some(&head_tree), None).map_err(git_error)?,
    );
    workdir_paths.extend(staged_paths.iter().cloned());
    workdir_paths.extend(resized_paths(&repo, &index)?);
    workdir_paths.extend(marked_changes(&repo, &index)?);
    for path in workdir_paths.clone() {
        for file in standing(&repo, &path)? {
            workdir_paths.insert(file);
        }
    }
    let mut after = Files::new();
    for path in workdir_paths.union(&staged_paths) {
        match head_tree.get_path(Path::new(OsStr::from_bytes(path))) {
            Ok(entry) if entry.kind() != Some(ObjectType::Tree) => {
                after.insert(path.clone(), (entry.id(), entry.filemode() as u32));
            }
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_error(error)),
        }
    }
    let (_, discard) = capture_around(
        &repo,
        DiscardRequest {
            operation: DiscardOperation::Merge,
            workdir_paths,
            staged_paths,
            after,
            environment,
            confirm_without_backup,
            confirmed_unsaved_paths: confirmed_unsaved_paths.to_vec(),
        },
        || perform_hard_reset(&repo, environment),
    )?;
    let after_repo = open_repository(repo_path)?;
    if after_repo.state() != RepositoryState::Clean {
        return Err(process_error(MERGE_STATE_REMAINS.to_owned()));
    }
    Ok(MergeOutcome {
        local_changes: None,
        status: MergeStatus::Aborted,
        head_oid: head_oid(&after_repo)?,
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard,
    })
}

fn perform_hard_reset(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    let mut reset = command(repo, environment)?;
    reset.arg(RESET).arg(HARD).arg(HEAD);
    let output = capture_capped_output(
        &mut reset,
        OPERATION,
        Some(MAX_COMMAND_DIAGNOSTIC_BYTES),
        MAX_COMMAND_DIAGNOSTIC_BYTES,
    )?;
    if !output.status.success() {
        return Err(output_error(&output));
    }
    remove_structural_merge_record(repo)
}
