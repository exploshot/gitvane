use git2::Repository;
use shared_errors::Error;
use shared_types::PushRefspecRequest;

use crate::{
    GitEnvironmentPolicy,
    git_environment::configured_pull_value,
    ref_prefixes::LOCAL_BRANCH_REF_PREFIX,
    repository::{git_err, open_repository},
};

const PUSH: &str = "push";
const PUSH_DEFAULT_CONFIG: &str = "push.default";
const BRANCH_CONFIG_PREFIX: &str = "branch.";
const REMOTE_CONFIG_SUFFIX: &str = ".remote";
const MERGE_CONFIG_SUFFIX: &str = ".merge";
const LOCAL_REMOTE: &str = ".";
const SIMPLE: &str = "simple";
const UPSTREAM: &str = "upstream";
const TRACKING: &str = "tracking";
const CURRENT: &str = "current";

pub fn configured_push_target(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<PushRefspecRequest, Error> {
    let repo = open_repository(repo_path)?;
    let head = repo.head().map_err(|err| git_err(PUSH, err))?;
    if !head.is_branch() {
        return Err(validation("push needs a branch: HEAD is detached".to_owned()));
    }
    let branch = head
        .name()
        .and_then(|name| name.strip_prefix(LOCAL_BRANCH_REF_PREFIX))
        .ok_or_else(|| validation("push branch name is not a valid local branch".to_owned()))?
        .to_owned();
    let remote_name = branch_config(&repo, &branch, REMOTE_CONFIG_SUFFIX, environment)?;
    let merge_ref = branch_config(&repo, &branch, MERGE_CONFIG_SUFFIX, environment)?;
    let (Some(remote_name), Some(merge_ref)) = (remote_name, merge_ref) else {
        return Err(validation(format!(
            "branch {branch} has no upstream; pass REMOTE BRANCH or set one with --set-upstream"
        )));
    };
    let upstream_branch = merge_ref
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .ok_or_else(|| validation(format!("branch {branch} upstream {merge_ref} is not a branch")))?
        .to_owned();
    if remote_name == LOCAL_REMOTE {
        return Err(validation(format!("branch {branch} tracks a local branch, not a remote")));
    }
    let push_default = configured_pull_value(&repo, PUSH_DEFAULT_CONFIG, environment)?;
    let destination_branch = match push_default.as_deref() {
        None | Some(SIMPLE) if upstream_branch == branch => branch.clone(),
        None | Some(SIMPLE) => {
            return Err(validation(format!(
                "branch {branch} tracks {upstream_branch}; push.default=simple refuses the name mismatch"
            )));
        }
        Some(UPSTREAM) | Some(TRACKING) => upstream_branch,
        Some(CURRENT) => branch.clone(),
        Some(other) => {
            return Err(validation(format!("push.default={other} is not supported")));
        }
    };
    Ok(PushRefspecRequest {
        remote_name,
        source_branch: branch,
        destination_branch,
        expected_remote_oid: None,
    })
}

fn branch_config(
    repo: &Repository,
    branch: &str,
    suffix: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    configured_pull_value(repo, &format!("{BRANCH_CONFIG_PREFIX}{branch}{suffix}"), environment)
}

fn validation(reason: String) -> Error {
    Error::Validation { reason }
}
