use git2::{Branch, BranchType, ErrorCode, Repository};
use shared_errors::Error;
use shared_types::BranchRenameRequest;

use crate::repository::{git_err, open_repository};
use crate::sequence_state::refuse_open_sequence;
use crate::validation::local_branch_name_is_valid;

const RENAME_BRANCH: &str = "rename_branch";
const FORCE_RENAME: bool = false;
const INVALID_CURRENT_DETAIL: &str = "the current name is not a legal local branch name";
const INVALID_NEW_DETAIL: &str = "the new name is not a legal local branch name";
const IDENTICAL_NAME_DETAIL: &str = "the new name is identical to the current name";
const COLLISION_DETAIL: &str = "a different local branch already uses the new name";
const MISSING_BRANCH_DETAIL: &str = "the branch does not exist";
const OPERATION_IN_PROGRESS_DETAIL: &str =
    "branch rename requires a repository without an operation in progress";
const NON_UTF8_REF_DETAIL: &str = "the branch reference name is not UTF-8";

pub fn rename_branch(repo_path: &str, request: &BranchRenameRequest) -> Result<(), Error> {
    validate_branch_name(&request.current_name, &request.current_name, INVALID_CURRENT_DETAIL)?;
    validate_branch_name(&request.new_name, &request.current_name, INVALID_NEW_DETAIL)?;
    if request.new_name == request.current_name {
        return Err(refused(&request.current_name, IDENTICAL_NAME_DETAIL));
    }
    let repository = open_repository(repo_path)?;
    crate::ref_transaction::refuse_branch_use(&repository, &request.current_name, |_| true)
        .map_err(|error| match error {
            Error::WorktreeBranchCheckedOut { .. } => {
                refused(&request.current_name, OPERATION_IN_PROGRESS_DETAIL)
            }
            error => error,
        })?;
    refuse_open_sequence(&repository)?;
    let mut branch = find_local_branch(&repository, &request.current_name)?
        .ok_or_else(|| refused(&request.current_name, MISSING_BRANCH_DETAIL))?;
    let current_ref = full_reference_name(&branch, &request.current_name)?;
    if let Some(existing) = find_local_branch(&repository, &request.new_name)?
        && full_reference_name(&existing, &request.current_name)? != current_ref
    {
        return Err(refused(&request.current_name, COLLISION_DETAIL));
    }
    branch.rename(&request.new_name, FORCE_RENAME).map(drop).map_err(|err| {
        if err.code() == ErrorCode::Exists {
            refused(&request.current_name, COLLISION_DETAIL)
        } else {
            git_err(RENAME_BRANCH, err)
        }
    })
}

fn find_local_branch<'repo>(
    repository: &'repo Repository,
    name: &str,
) -> Result<Option<Branch<'repo>>, Error> {
    match repository.find_branch(name, BranchType::Local) {
        Ok(branch) => Ok(Some(branch)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(None),
        Err(err) => Err(git_err(RENAME_BRANCH, err)),
    }
}

fn full_reference_name(branch: &Branch<'_>, subject: &str) -> Result<String, Error> {
    branch.get().name().map(str::to_string).map_err(|_| refused(subject, NON_UTF8_REF_DETAIL))
}

fn validate_branch_name(name: &str, subject: &str, detail: &'static str) -> Result<(), Error> {
    if name.is_empty() || name.as_bytes().contains(&0) {
        return Err(refused(subject, detail));
    }
    if !local_branch_name_is_valid(name).map_err(|err| git_err(RENAME_BRANCH, err))? {
        return Err(refused(subject, detail));
    }
    Ok(())
}

fn refused(branch_name: &str, detail: &'static str) -> Error {
    Error::BranchRenameRefused { branch_name: branch_name.to_string(), detail: detail.to_string() }
}
