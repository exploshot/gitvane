use git2::{Branch, BranchType, Config, Direction, ErrorCode, Reference, Repository};
use shared_errors::{BranchUpstreamRejection as Rejection, Error};
use shared_types::BranchUpstreamRequest;

use crate::git_environment::config_values;
use crate::repository::{git_err, open_repository};
use crate::sequence_state::repository_operation_in_progress;
use crate::validation::local_branch_name_is_valid;
use crate::{
    branch_integration::short_branch_name,
    ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX},
};

const OPERATION: &str = "set_branch_upstream";
const AUTO_SETUP_MERGE_KEY: &str = "branch.autoSetupMerge";

pub fn set_branch_upstream(repo_path: &str, request: &BranchUpstreamRequest) -> Result<(), Error> {
    let refused = |reason| Error::BranchUpstreamRefused {
        branch_name: request.branch_name.clone(),
        upstream_ref: request.upstream_ref.clone(),
        reason,
    };
    if request.branch_name.is_empty() || request.branch_name.as_bytes().contains(&0) {
        return Err(refused(Rejection::InvalidLocalBranch));
    }
    let branch_ref = if let Some(name) = request.branch_name.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        if !Branch::name_is_valid(name).map_err(|err| git_err(OPERATION, err))? {
            return Err(refused(Rejection::InvalidLocalBranch));
        }
        request.branch_name.clone()
    } else if local_branch_name_is_valid(&request.branch_name)
        .map_err(|err| git_err(OPERATION, err))?
    {
        format!("{LOCAL_BRANCH_REF_PREFIX}{}", request.branch_name)
    } else {
        return Err(refused(Rejection::InvalidLocalBranch));
    };
    let short_target = short_branch_name(&request.upstream_ref)
        .or_else(|| request.upstream_ref.strip_prefix(REMOTE_BRANCH_REF_PREFIX))
        .filter(|name| !name.is_empty())
        .ok_or_else(|| refused(Rejection::InvalidTarget))?;
    let local_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{short_target}");
    let remote_ref = format!("{REMOTE_BRANCH_REF_PREFIX}{short_target}");
    if !Reference::is_valid_name(&local_ref) || !Reference::is_valid_name(&remote_ref) {
        return Err(refused(Rejection::InvalidTarget));
    }
    let repo = open_repository(repo_path)?;
    if request.automatic && !auto_setup_merge(&repo)? {
        return Ok(());
    }
    if repository_operation_in_progress(&repo)? {
        return Err(refused(Rejection::OperationInProgress));
    }
    let mut local = repo.find_reference(&branch_ref).map(Branch::wrap).map_err(|err| {
        if err.code() == ErrorCode::NotFound {
            refused(Rejection::LocalBranchMissing)
        } else {
            git_err(OPERATION, err)
        }
    })?;
    let reference_exists = |name: &str| -> Result<bool, Error> {
        match repo.find_reference(name) {
            Ok(_) => Ok(true),
            Err(err) if err.code() == ErrorCode::NotFound => Ok(false),
            Err(err) => Err(git_err(OPERATION, err)),
        }
    };
    let local_target = if request.upstream_ref.starts_with(LOCAL_BRANCH_REF_PREFIX) {
        true
    } else if request.upstream_ref.starts_with(REMOTE_BRANCH_REF_PREFIX) {
        false
    } else {
        let local_exists = reference_exists(&local_ref)?;
        let remote_exists = reference_exists(&remote_ref)?;
        if local_exists && remote_exists {
            return Err(refused(Rejection::RemoteMappingInvalid));
        }
        local_exists
    };
    let target_ref = if local_target { &local_ref } else { &remote_ref };
    let target = repo.find_reference(target_ref).map_err(|err| {
        if err.code() == ErrorCode::NotFound {
            refused(Rejection::TargetMissing)
        } else {
            git_err(OPERATION, err)
        }
    })?;
    let oid = target.target().ok_or_else(|| refused(Rejection::TargetNotCommit))?;
    repo.find_commit(oid).map_err(|_| refused(Rejection::TargetNotCommit))?;
    if local_target {
        return local.set_upstream(Some(short_target)).map_err(|err| git_err(OPERATION, err));
    }
    let remote_name = repo
        .branch_remote_name(target_ref)
        .map_err(|_| refused(Rejection::RemoteMappingInvalid))?;
    let remote = repo
        .find_remote(remote_name.as_str().map_err(|_| refused(Rejection::RemoteMappingInvalid))?)
        .map_err(|err| git_err(OPERATION, err))?;
    let reverse = remote
        .refspecs()
        .find(|spec| spec.direction() == Direction::Fetch && spec.dst_matches(target_ref))
        .ok_or_else(|| refused(Rejection::RemoteMappingInvalid))?;
    let source = reverse.rtransform(target_ref).map_err(|err| git_err(OPERATION, err))?;
    let source = source.as_str().map_err(|_| refused(Rejection::RemoteMappingInvalid))?;
    let forward = remote
        .refspecs()
        .find(|spec| spec.direction() == Direction::Fetch && spec.src_matches(source))
        .ok_or_else(|| refused(Rejection::RemoteMappingInvalid))?;
    let resolved = forward.transform(source).map_err(|err| git_err(OPERATION, err))?;
    if resolved.as_str().map_err(|_| refused(Rejection::RemoteMappingInvalid))?
        != target_ref.as_str()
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

fn auto_setup_merge(repo: &Repository) -> Result<bool, Error> {
    let config = repo.config().map_err(|err| git_err(OPERATION, err))?;
    let value = config_values(&config, AUTO_SETUP_MERGE_KEY)?.pop();
    Ok(!value.is_some_and(|value| matches!(Config::parse_bool(value.as_str()), Ok(false))))
}
