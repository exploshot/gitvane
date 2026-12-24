use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{ErrorCode, ObjectType, Repository, RepositoryState};
use shared_errors::Error;
use shared_types::{DiscardOperation, MergeCleanup, MergeOutcome, MergeStatus};

use crate::discard::{DiscardRequest, Files, capture_around, marked_changes};
use crate::git_environment::{GitEnvironmentPolicy, capture_capped_output};
use crate::merge::{
    command, head_oid, output_error, process_error, remove_structural_merge_record,
};
use crate::repository::{git_err, open_repository};
use crate::reset::{PathSet, diff_paths, reset_hard_affected_paths, resized_paths};

const OPERATION: &str = "merge_discard";
const RESET: &str = "reset";
const INDEX_STAGE_MASK: u16 = 0x3000;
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
    let mut repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Merge {
        return Err(Error::Validation { reason: NOT_IN_MERGE.to_owned() });
    }
    let merged = untouched_merge_paths(&mut repo)?;
    let head_tree = repo.head().and_then(|head| head.peel_to_tree()).map_err(git_error)?;
    let (mut workdir_paths, mut staged_paths) =
        reset_hard_affected_paths(&repo, &head_tree, &head_tree)?;
    workdir_paths.retain(|path| !merged.contains(path));
    staged_paths.retain(|path| !merged.contains(path));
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

fn untouched_merge_paths(repo: &mut Repository) -> Result<PathSet, Error> {
    let mut heads = Vec::new();
    repo.mergehead_foreach(|oid| {
        heads.push(*oid);
        true
    })
    .map_err(git_error)?;
    let index = repo.index().map_err(git_error)?;
    let ours = repo.head().and_then(|head| head.peel_to_commit()).map_err(git_error)?;
    let ours_tree = ours.tree().map_err(git_error)?;
    let mut merged = PathSet::new();
    for head in heads {
        let bases = match repo.merge_bases(ours.id(), head) {
            Ok(bases) => bases,
            Err(error) if error.code() == ErrorCode::NotFound => continue,
            Err(error) => return Err(git_error(error)),
        };
        let mut changed_by_us = PathSet::new();
        for base in bases.iter() {
            let base = repo.find_commit(*base).and_then(|base| base.tree()).map_err(git_error)?;
            let diff = repo.diff_tree_to_tree(Some(&base), Some(&ours_tree), None);
            changed_by_us.extend(diff_paths(&diff.map_err(git_error)?));
        }
        let tree = repo.find_commit(head).and_then(|commit| commit.tree()).map_err(git_error)?;
        let resolved = index.iter().filter(|entry| {
            entry.flags & INDEX_STAGE_MASK == 0 && !changed_by_us.contains(&entry.path)
        });
        for entry in resolved {
            match tree.get_path(Path::new(OsStr::from_bytes(&entry.path))) {
                Ok(found) if found.id() == entry.id && found.filemode() as u32 == entry.mode => {
                    merged.insert(entry.path);
                }
                Ok(_) => {}
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_error(error)),
            }
        }
    }
    let edited = diff_paths(&repo.diff_index_to_workdir(Some(&index), None).map_err(git_error)?);
    let resized = resized_paths(repo, &index)?;
    let marked = marked_changes(repo, &index)?;
    merged.retain(|path| ![&edited, &resized, &marked].iter().any(|paths| paths.contains(path)));
    Ok(merged)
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
