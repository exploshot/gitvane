use git2::{BranchType, Direction, ErrorCode, Reference};
use shared_errors::{BranchUpstreamRejection as Rejection, Error};
use shared_types::BranchUpstreamRequest;

use crate::ref_prefixes::REMOTE_BRANCH_REF_PREFIX;
use crate::repository::{git_err, open_repository};
use crate::validation::{local_branch_name_is_valid, repository_operation_in_progress};

const OPERATION: &str = "set_branch_upstream";

pub fn set_branch_upstream(repo_path: &str, request: &BranchUpstreamRequest) -> Result<(), Error> {
    let refused = |reason| Error::BranchUpstreamRefused {
        branch_name: request.branch_name.clone(),
        upstream_ref: request.upstream_ref.clone(),
        reason,
    };
    if request.branch_name.is_empty()
        || request.branch_name.as_bytes().contains(&0)
        || !local_branch_name_is_valid(&request.branch_name)
            .map_err(|err| git_err(OPERATION, err))?
    {
        return Err(refused(Rejection::InvalidLocalBranch));
    }
    let short_target = request
        .upstream_ref
        .strip_prefix(REMOTE_BRANCH_REF_PREFIX)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| refused(Rejection::InvalidTarget))?;
    if !Reference::is_valid_name(&request.upstream_ref) {
        return Err(refused(Rejection::InvalidTarget));
    }
    let repo = open_repository(repo_path)?;
    if repository_operation_in_progress(&repo) {
        return Err(refused(Rejection::OperationInProgress));
    }
    let mut local = repo.find_branch(&request.branch_name, BranchType::Local).map_err(|err| {
        if err.code() == ErrorCode::NotFound {
            refused(Rejection::LocalBranchMissing)
        } else {
            git_err(OPERATION, err)
        }
    })?;
    let target = repo.find_reference(&request.upstream_ref).map_err(|err| {
        if err.code() == ErrorCode::NotFound {
            refused(Rejection::TargetMissing)
        } else {
            git_err(OPERATION, err)
        }
    })?;
    let oid = target.target().ok_or_else(|| refused(Rejection::TargetNotCommit))?;
    repo.find_commit(oid).map_err(|_| refused(Rejection::TargetNotCommit))?;
    let remote_name = repo
        .branch_remote_name(&request.upstream_ref)
        .map_err(|_| refused(Rejection::RemoteMappingInvalid))?;
    let remote = repo
        .find_remote(remote_name.as_str().map_err(|_| refused(Rejection::RemoteMappingInvalid))?)
        .map_err(|err| git_err(OPERATION, err))?;
    let reverse = remote
        .refspecs()
        .find(|spec| {
            spec.direction() == Direction::Fetch && spec.dst_matches(&request.upstream_ref)
        })
        .ok_or_else(|| refused(Rejection::RemoteMappingInvalid))?;
    let source =
        reverse.rtransform(&request.upstream_ref).map_err(|err| git_err(OPERATION, err))?;
    let source = source.as_str().map_err(|_| refused(Rejection::RemoteMappingInvalid))?;
    let forward = remote
        .refspecs()
        .find(|spec| spec.direction() == Direction::Fetch && spec.src_matches(source))
        .ok_or_else(|| refused(Rejection::RemoteMappingInvalid))?;
    let resolved = forward.transform(source).map_err(|err| git_err(OPERATION, err))?;
    if resolved.as_str().map_err(|_| refused(Rejection::RemoteMappingInvalid))?
        != request.upstream_ref
    {
        return Err(refused(Rejection::RemoteMappingInvalid));
    }
    match repo.find_branch(short_target, BranchType::Local) {
        Ok(_) => return Err(refused(Rejection::RemoteMappingInvalid)),
        Err(err) if err.code() == ErrorCode::NotFound => {}
        Err(err) => return Err(git_err(OPERATION, err)),
    }
    local.set_upstream(Some(short_target)).map_err(|err| git_err(OPERATION, err))
}
