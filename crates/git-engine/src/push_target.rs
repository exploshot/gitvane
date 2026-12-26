use git2::{Config, ErrorCode, Repository};
use shared_errors::Error;
use shared_types::{PushRefspecRequest, branch_push_ref};

use crate::{
    GitEnvironmentPolicy, credentials::RemoteIntent, git_environment::optional_config,
    pull::branch_upstream_config, ref_prefixes::LOCAL_BRANCH_REF_PREFIX,
    remotes::effective_remote_url, repository::git_err,
};

const PUSH: &str = "push";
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
const NOTHING: &str = "nothing";
const DETACHED_HEAD: &str = "push needs a branch: HEAD is detached";
const INVALID_BRANCH_NAME: &str = "push branch name is not a valid local branch";
const UNBORN_HEAD: &str = "there is nothing to push yet: make the first commit";
pub(crate) const DEFAULT_REMOTE: &str = "origin";
const NO_PUBLISH_REMOTE: &str =
    "no remote to push this branch to: add a remote, or name one for this branch";

pub fn push_address_digest(
    repo_path: &str,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let address =
        effective_remote_url(&repo, repo_path, remote_name, environment, RemoteIntent::Push)?;
    git2::Oid::hash_object(git2::ObjectType::Blob, address.as_bytes())
        .map(|oid| oid.to_string())
        .map_err(|error| git_err(PUSH, error))
}

pub fn publish_push_target(
    repo_path: &str,
    remote_name: Option<&str>,
    environment: GitEnvironmentPolicy,
) -> Result<PushRefspecRequest, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let config = repo.config().map_err(|error| git_err(PUSH, error))?;
    let (branch_ref, branch) = current_branch(&repo)?;
    let upstream = branch_upstream_config(&config, &branch)?;
    let upstream_remote = upstream.as_ref().map(|(remote, _)| remote.clone());
    let (remote_name, tracked) = match remote_name {
        Some(remote) => (remote.to_owned(), None),
        None => {
            let resolved = match push_remote(&config, &branch, upstream_remote)? {
                Some(remote) => remote,
                None => default_remote(&repo)?,
            };
            let tracked = upstream
                .as_ref()
                .map(|(remote, merge_ref)| {
                    upstream_branch_name(&branch, remote, merge_ref)
                        .map(|tracked_branch| (remote.as_str(), tracked_branch))
                })
                .transpose()?;
            (resolved, tracked)
        }
    };
    reject_mapped_push(&config, &remote_name)?;
    let push_default = optional_config(config.get_string(PUSH_DEFAULT_CONFIG), PUSH)?;
    let destination_branch =
        destination_branch(push_default.as_deref(), &branch, &remote_name, tracked, true)?;
    Ok(PushRefspecRequest {
        expected_local_oid: None,
        remote_name,
        source_branch: branch_ref,
        destination_branch: branch_push_ref(&destination_branch),
        expected_remote_oid: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
    })
}

fn upstream_branch_name<'a>(
    branch: &str,
    upstream_remote: &str,
    merge_ref: &'a str,
) -> Result<&'a str, Error> {
    let upstream_branch = merge_ref.strip_prefix(LOCAL_BRANCH_REF_PREFIX).ok_or_else(|| {
        validation(format!("branch {branch} upstream {merge_ref} is not a branch"))
    })?;
    if upstream_remote == LOCAL_REMOTE {
        return Err(validation(format!("branch {branch} tracks a local branch, not a remote")));
    }
    Ok(upstream_branch)
}

fn destination_branch(
    push_default: Option<&str>,
    branch: &str,
    remote_name: &str,
    upstream: Option<(&str, &str)>,
    publish: bool,
) -> Result<String, Error> {
    match push_default {
        None | Some(SIMPLE) => match upstream {
            Some((remote, upstream_branch))
                if !publish && remote == remote_name && upstream_branch != branch =>
            {
                Err(Error::PushNameMismatch {
                    branch: branch.to_owned(),
                    upstream_branch: upstream_branch.to_owned(),
                })
            }
            _ => Ok(branch.to_owned()),
        },
        Some(UPSTREAM | TRACKING) => match upstream {
            Some((remote, _)) if remote != remote_name => Err(validation(format!(
                "branch {branch} pushes to {remote_name} but tracks {remote}; push.default=upstream refuses"
            ))),
            Some((_, upstream_branch)) => Ok(upstream_branch.to_owned()),
            None => Ok(branch.to_owned()),
        },
        Some(CURRENT) => Ok(branch.to_owned()),
        Some(NOTHING) => Err(validation(format!("push.default={NOTHING} refuses every push"))),
        Some(other) => Err(validation(format!("push.default={other} is not supported"))),
    }
}

fn current_branch(repo: &Repository) -> Result<(String, String), Error> {
    let head = repo.head().map_err(|err| match err.code() {
        ErrorCode::UnbornBranch => validation(UNBORN_HEAD.to_owned()),
        _ => git_err(PUSH, err),
    })?;
    if !head.is_branch() {
        return Err(validation(DETACHED_HEAD.to_owned()));
    }
    let branch_ref = head.name().map_err(|_| validation(INVALID_BRANCH_NAME.to_owned()))?;
    let branch = branch_ref
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .ok_or_else(|| validation(INVALID_BRANCH_NAME.to_owned()))?;
    Ok((branch_ref.to_owned(), branch.to_owned()))
}

fn default_remote(repo: &Repository) -> Result<String, Error> {
    let remotes = repo.remotes().map_err(|err| git_err(PUSH, err))?;
    if remotes.iter_bytes().any(|name| name == DEFAULT_REMOTE.as_bytes()) {
        return Ok(DEFAULT_REMOTE.to_owned());
    }
    let config = repo.config().map_err(|err| git_err(PUSH, err))?;
    let mut own = Vec::new();
    for name in remotes.iter_bytes() {
        let marker = [
            REMOTE_CONFIG_PREFIX.as_bytes(),
            name,
            b".",
            PULL_REQUEST_REMOTE_KEY.as_bytes(),
        ]
        .concat();
        let marker = String::from_utf8(marker)
            .map_err(|_| validation(INVALID_BRANCH_NAME.to_owned()))?;
        if optional_config(config.get_bool(&marker), PUSH)? != Some(true) {
            own.push(name);
        }
    }
    let mut named = own.into_iter();
    match (named.next(), named.next()) {
        (Some(only), None) => std::str::from_utf8(only)
            .map(str::to_owned)
            .map_err(|_| validation(INVALID_BRANCH_NAME.to_owned())),
        _ => Err(validation(NO_PUBLISH_REMOTE.to_owned())),
    }
}

pub fn configured_push_target(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<PushRefspecRequest, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let config = repo.config().map_err(|error| git_err(PUSH, error))?;
    let (_, branch) = current_branch(&repo)?;
    let Some(upstream) = branch_upstream_config(&config, &branch)? else {
        return Err(validation(format!("branch {branch} has no configured upstream")));
    };
    tracked_target(&config, &branch, upstream)
}

pub fn branch_push_target(
    repo_path: &str,
    branch: Option<&str>,
    remembered: Option<&str>,
    environment: GitEnvironmentPolicy,
) -> Result<PushRefspecRequest, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let config = repo.config().map_err(|error| git_err(PUSH, error))?;
    let branch = match branch {
        Some(branch) => branch.to_owned(),
        None => current_branch(&repo)?.1,
    };
    if let Some(upstream) = branch_upstream_config(&config, &branch)? {
        return tracked_target(&config, &branch, upstream);
    }
    let remote_name = match push_remote(&config, &branch, None)? {
        Some(remote) => remote,
        None => {
            let remotes = repo.remotes().map_err(|err| git_err(PUSH, err))?;
            let kept =
                remembered.filter(|held| remotes.iter_bytes().any(|name| name == held.as_bytes()));
            match kept {
                Some(remote) => remote.to_owned(),
                None => default_remote(&repo)?,
            }
        }
    };
    reject_mapped_push(&config, &remote_name)?;
    let push_default = optional_config(config.get_string(PUSH_DEFAULT_CONFIG), PUSH)?;
    let destination =
        destination_branch(push_default.as_deref(), &branch, &remote_name, None, true)?;
    Ok(request(&branch, remote_name, &destination))
}

fn tracked_target(
    config: &Config,
    branch: &str,
    (upstream_remote, merge_ref): (String, String),
) -> Result<PushRefspecRequest, Error> {
    let upstream_branch = upstream_branch_name(branch, &upstream_remote, &merge_ref)?;
    let remote_name = push_remote(config, branch, Some(upstream_remote.clone()))?
        .ok_or_else(|| validation(NO_PUBLISH_REMOTE.to_owned()))?;
    reject_mapped_push(config, &remote_name)?;
    let push_default = optional_config(config.get_string(PUSH_DEFAULT_CONFIG), PUSH)?;
    let pinned = optional_config(
        config.get_string(&format!("{BRANCH_CONFIG_PREFIX}{branch}{PUSH_REMOTE_CONFIG_SUFFIX}")),
        PUSH,
    )?;
    let destination = if matches!(push_default.as_deref(), None | Some(SIMPLE))
        && pinned.as_deref() == Some(upstream_remote.as_str())
        && remote_name == upstream_remote
        && is_numbered_checkout(branch, upstream_branch)
    {
        upstream_branch.to_owned()
    } else {
        destination_branch(
            push_default.as_deref(),
            branch,
            &remote_name,
            Some((&upstream_remote, upstream_branch)),
            false,
        )?
    };
    Ok(request(branch, remote_name, &destination))
}

fn is_numbered_checkout(branch: &str, upstream_branch: &str) -> bool {
    branch.split_once('-').is_some_and(|(number, rest)| {
        !number.is_empty()
            && number.bytes().all(|byte| byte.is_ascii_digit())
            && rest.strip_prefix(upstream_branch).is_some_and(|tail| {
                tail.is_empty()
                    || tail.strip_prefix('-').is_some_and(|head| {
                        !head.is_empty() && head.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
            })
    })
}

fn request(branch: &str, remote_name: String, destination: &str) -> PushRefspecRequest {
    PushRefspecRequest {
        expected_local_oid: None,
        remote_name,
        source_branch: format!("{LOCAL_BRANCH_REF_PREFIX}{branch}"),
        destination_branch: branch_push_ref(destination),
        expected_remote_oid: None,
        skip_lfs_push: false,
        no_verify: false,
        lfs_allowed: Vec::new(),
    }
}

pub fn reject_push_mapped_remote(
    repo_path: &str,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    reject_mapped_push(&repo.config().map_err(|error| git_err(PUSH, error))?, remote_name)
}

fn reject_mapped_push(config: &Config, remote_name: &str) -> Result<(), Error> {
    let remote_key = |suffix: &str| format!("{REMOTE_CONFIG_PREFIX}{remote_name}{suffix}");
    let push_key = remote_key(REMOTE_PUSH_CONFIG_SUFFIX);
    let mirror_key = remote_key(REMOTE_MIRROR_CONFIG_SUFFIX);
    let configured_key = if optional_config(config.get_string(&push_key), PUSH)?.is_some() {
        Some(push_key)
    } else if optional_config(config.get_bool(&mirror_key), PUSH)? == Some(true) {
        Some(mirror_key)
    } else {
        None
    };
    match configured_key {
        Some(key) => Err(validation(format!(
            "remote {remote_name} configures {key}; push without an explicit refspec is not supported"
        ))),
        None => Ok(()),
    }
}

fn push_remote(
    config: &Config,
    branch: &str,
    upstream_remote: Option<String>,
) -> Result<Option<String>, Error> {
    let branch_key = format!("{BRANCH_CONFIG_PREFIX}{branch}{PUSH_REMOTE_CONFIG_SUFFIX}");
    if let Some(remote) = optional_config(config.get_string(&branch_key), PUSH)? {
        return Ok(Some(remote));
    }
    match optional_config(config.get_string(PUSH_DEFAULT_REMOTE_CONFIG), PUSH)? {
        Some(remote) => Ok(Some(remote)),
        None => Ok(upstream_remote),
    }
}

fn validation(reason: String) -> Error {
    Error::Validation { reason }
}
