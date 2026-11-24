use git2::Repository;
use shared_errors::Error;
use shared_types::PushRefspecRequest;

use crate::{
    GitEnvironmentPolicy,
    git_environment::configured_pull_value,
    pull::branch_upstream_config,
    ref_prefixes::LOCAL_BRANCH_REF_PREFIX,
    repository::{git_err, open_repository},
};

const PUSH: &str = "push";
const FETCH: &str = "fetch";
const DEFAULT_FETCH_REMOTE: &str = "origin";
const PUSH_DEFAULT_CONFIG: &str = "push.default";
const PUSH_DEFAULT_REMOTE_CONFIG: &str = "remote.pushDefault";
const BRANCH_CONFIG_PREFIX: &str = "branch.";
const PUSH_REMOTE_CONFIG_SUFFIX: &str = ".pushRemote";
const REMOTE_CONFIG_PREFIX: &str = "remote.";
const REMOTE_PUSH_CONFIG_SUFFIX: &str = ".push";
const REMOTE_MIRROR_CONFIG_SUFFIX: &str = ".mirror";
const LOCAL_REMOTE: &str = ".";
const SIMPLE: &str = "simple";
const UPSTREAM: &str = "upstream";
const TRACKING: &str = "tracking";
const CURRENT: &str = "current";
const DETACHED_HEAD: &str = "push needs a branch: HEAD is detached";
const INVALID_BRANCH_NAME: &str = "push branch name is not a valid local branch";

pub fn configured_push_target(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<PushRefspecRequest, Error> {
    let repo = open_repository(repo_path)?;
    let head = repo.head().map_err(|err| git_err(PUSH, err))?;
    if !head.is_branch() {
        return Err(validation(DETACHED_HEAD.to_owned()));
    }
    let branch_ref = head.name().map_err(|_| validation(INVALID_BRANCH_NAME.to_owned()))?;
    let branch = branch_ref
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .ok_or_else(|| validation(INVALID_BRANCH_NAME.to_owned()))?;
    let Some((upstream_remote, merge_ref)) =
        branch_upstream_config(&repo, branch_ref, branch, PUSH, environment)?
    else {
        return Err(validation(format!("branch {branch} has no configured upstream")));
    };
    let upstream_branch = merge_ref.strip_prefix(LOCAL_BRANCH_REF_PREFIX).ok_or_else(|| {
        validation(format!("branch {branch} upstream {merge_ref} is not a branch"))
    })?;
    if upstream_remote == LOCAL_REMOTE {
        return Err(validation(format!("branch {branch} tracks a local branch, not a remote")));
    }
    let remote_name = push_remote(&repo, branch, upstream_remote.clone(), environment)?;
    for suffix in [REMOTE_PUSH_CONFIG_SUFFIX, REMOTE_MIRROR_CONFIG_SUFFIX] {
        let key = format!("{REMOTE_CONFIG_PREFIX}{remote_name}{suffix}");
        if configured_pull_value(&repo, &key, environment)?.is_some() {
            return Err(validation(format!(
                "remote {remote_name} configures {key}; push without an explicit refspec is not supported"
            )));
        }
    }
    let triangular = remote_name != upstream_remote;
    let push_default = configured_pull_value(&repo, PUSH_DEFAULT_CONFIG, environment)?;
    let destination_branch = match push_default.as_deref() {
        None | Some(SIMPLE) if triangular || upstream_branch == branch => branch.to_owned(),
        None | Some(SIMPLE) => {
            return Err(validation(format!(
                "branch {branch} tracks {upstream_branch}; push.default=simple refuses the name mismatch"
            )));
        }
        Some(UPSTREAM | TRACKING) if triangular => {
            return Err(validation(format!(
                "branch {branch} pushes to {remote_name} but tracks {upstream_remote}; push.default=upstream refuses"
            )));
        }
        Some(UPSTREAM | TRACKING) => upstream_branch.to_owned(),
        Some(CURRENT) => branch.to_owned(),
        Some(other) => {
            return Err(validation(format!("push.default={other} is not supported")));
        }
    };
    Ok(PushRefspecRequest {
        remote_name,
        source_branch: branch_ref.to_owned(),
        destination_branch,
        expected_remote_oid: None,
    })
}

pub fn configured_fetch_remote(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    let repo = open_repository(repo_path)?;
    let head = match repo.head() {
        Ok(head) => head,
        Err(err) if err.code() == git2::ErrorCode::UnbornBranch => {
            return Ok(DEFAULT_FETCH_REMOTE.to_owned());
        }
        Err(err) => return Err(git_err(FETCH, err)),
    };
    if !head.is_branch() {
        return Ok(DEFAULT_FETCH_REMOTE.to_owned());
    }
    let branch_ref = head.name().map_err(|_| validation(INVALID_BRANCH_NAME.to_owned()))?;
    let branch = branch_ref
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .ok_or_else(|| validation(INVALID_BRANCH_NAME.to_owned()))?;
    let upstream = branch_upstream_config(&repo, branch_ref, branch, FETCH, environment)?;
    Ok(match upstream {
        Some((remote, _)) if remote != LOCAL_REMOTE => remote,
        _ => DEFAULT_FETCH_REMOTE.to_owned(),
    })
}

fn push_remote(
    repo: &Repository,
    branch: &str,
    upstream_remote: String,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    let branch_key = format!("{BRANCH_CONFIG_PREFIX}{branch}{PUSH_REMOTE_CONFIG_SUFFIX}");
    if let Some(remote) = configured_pull_value(repo, &branch_key, environment)? {
        return Ok(remote);
    }
    match configured_pull_value(repo, PUSH_DEFAULT_REMOTE_CONFIG, environment)? {
        Some(remote) => Ok(remote),
        None => Ok(upstream_remote),
    }
}

fn validation(reason: String) -> Error {
    Error::Validation { reason }
}
