use git2::{ErrorCode, Reference, Repository};
use shared_errors::Error;
use shared_types::ForkTrackingRequest;
use shared_types::forge_repository::normalized_remote_identity;
use shared_types::remote_clone::CloneUrl;

use crate::ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX};
use crate::remotes::{fetch_url, validated_remote_name};
use crate::repository::{git_err, open_repository};

const OPERATION: &str = "track_fork_branch";
const REFLOG: &str = "gitvane: pull request head";
const GIT_SUFFIX: &str = ".git";
const WEB_SCHEME_PREFIX: &str = "http";
const MAX_NAME_ATTEMPTS: u32 = 20;
const INVALID_FORK: &str = "the fork of this pull request cannot be tracked";

pub fn track_fork_branch(path: &str, request: &ForkTrackingRequest) -> Result<String, Error> {
    let failure = |error| git_err(OPERATION, error);
    let refused = || Error::Validation { reason: INVALID_FORK.to_owned() };
    let repo = open_repository(path)?;
    let url = String::from(CloneUrl::try_from(fork_url(&repo, request)?)?);
    let branch = &request.branch_name;
    repo.find_reference(&format!("{LOCAL_BRANCH_REF_PREFIX}{branch}")).map_err(failure)?;
    let merge = format!("{LOCAL_BRANCH_REF_PREFIX}{}", request.head_branch);
    if !Reference::is_valid_name(&merge) {
        return Err(refused());
    }
    let owner = request.fork_path.split('/').next().ok_or_else(refused)?;
    let remote = fork_remote(&repo, owner, &url)?;
    let tracking = format!("{REMOTE_BRANCH_REF_PREFIX}{remote}/{}", request.head_branch);
    let head = git2::Oid::from_str(&request.head_oid).map_err(failure)?;
    repo.reference(&tracking, head, true, REFLOG).map_err(failure)?;
    let mut config = repo.config().map_err(failure)?;
    for (key, value) in [("remote", &remote), ("merge", &merge), ("pushRemote", &remote)] {
        config.set_str(&format!("branch.{branch}.{key}"), value).map_err(failure)?;
    }
    Ok(remote)
}

fn fork_url(repo: &Repository, request: &ForkTrackingRequest) -> Result<String, Error> {
    let Some(name) = &request.base_remote else {
        return Ok(request.fork_url.clone());
    };
    let remote = repo.find_remote(name).map_err(|error| git_err(OPERATION, error))?;
    let base = fetch_url(&remote)?;
    if base.starts_with(WEB_SCHEME_PREFIX) {
        return Ok(request.fork_url.clone());
    }
    let trimmed = base.trim_end_matches('/');
    let stem = match trimmed.strip_suffix(GIT_SUFFIX) {
        Some(stem) => stem,
        None => trimmed,
    };
    let prefix = stem
        .len()
        .checked_sub(request.base_path.len())
        .and_then(|start| stem.split_at_checked(start))
        .filter(|(_, path)| path.eq_ignore_ascii_case(&request.base_path));
    Ok(match prefix {
        Some((prefix, _)) => format!("{prefix}{}{GIT_SUFFIX}", request.fork_path),
        None => request.fork_url.clone(),
    })
}

fn fork_remote(repo: &Repository, owner: &str, url: &str) -> Result<String, Error> {
    let failure = |error| git_err(OPERATION, error);
    let wanted = normalized_remote_identity(url);
    for name in repo.remotes().map_err(failure)?.iter() {
        let Some(name) = name.map_err(failure)? else {
            continue;
        };
        let remote = repo.find_remote(name).map_err(failure)?;
        let held = fetch_url(&remote)?;
        if held == url || (wanted.is_some() && normalized_remote_identity(held) == wanted) {
            return Ok(name.to_owned());
        }
    }
    for attempt in 1..=MAX_NAME_ATTEMPTS {
        let name = match attempt {
            1 => validated_remote_name(owner)?,
            _ => validated_remote_name(&format!("{owner}-{attempt}"))?,
        };
        match repo.find_remote(&name) {
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {
                repo.remote(&name, url).map_err(failure)?;
                return Ok(name);
            }
            Err(error) => return Err(failure(error)),
        }
    }
    Err(Error::Validation { reason: INVALID_FORK.to_owned() })
}
