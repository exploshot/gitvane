use git2::{BranchType, Config, ConfigLevel, ErrorCode, Oid, Reference, Repository};
use shared_errors::Error;
use shared_types::forge_repository::{normalized_remote_identity, sibling_repository_url};
use shared_types::remote_clone::CloneUrl;
use shared_types::{
    BranchFastForwardRequest, PullRequestBranch, PullRequestBranchRequest, PullRequestHeadSource,
};

use crate::git_environment::{config_values, optional_config};
use crate::ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX};
use crate::remotes::{add_remote, fetch_url, validated_remote_name};
use crate::repository::{git_err, open_repository};

pub(crate) const PULL_REQUEST_REMOTE_KEY: &str = "gitvanePullRequest";
pub(crate) const NO_PUSH_REMOTE: &str = "gitvane-no-push";
const OPERATION: &str = "prepare_pull_request_branch";
const REFLOG: &str = "gitvane: pull request head";
const FORK_REMOTE_PREFIX: &str = "fork-";
const NO_TAGS: &str = "--no-tags";
const APPEND_ONLY: &str = "^$";
const ANY_VALUE: &str = ".*";
const GIT_SUFFIX: &str = ".git";
const WEB_SCHEME_PREFIX: &str = "http";
const REMOTE_TAKEN: &str = "is a remote GitVane did not finish or did not add; rename or remove it";
const INVALID_HEAD: &str = "the pull request head cannot be checked out";
const BRANCH_DIVERGED: &str = "local branches for this pull request are already taken";

pub fn prepare_pull_request_branch(
    path: &str,
    request: &PullRequestBranchRequest,
) -> Result<PullRequestBranch, Error> {
    let failure = |error| git_err(OPERATION, error);
    let repo = open_repository(path)?;
    let head =
        crate::validation::parse_repository_oid(&repo, &request.head_oid).map_err(failure)?;
    let tracked = match &request.head {
        PullRequestHeadSource::Tracked { remote, branch } => Some((remote.clone(), branch)),
        PullRequestHeadSource::Fork { base_remote, base_path, path: fork, url, branch } => {
            let url = fork_url(&repo, base_remote.as_deref(), base_path, fork, url)?;
            Some((fork_remote(path, &repo, fork, &url, branch)?, branch))
        }
        PullRequestHeadSource::Unknown {} => None,
    };
    let numbered = format!("{}-{}", request.number, request.branch_name);
    let mut free = None;
    for name in [request.branch_name.clone(), numbered] {
        let tip = match repo.find_branch(&name, BranchType::Local) {
            Ok(branch) => branch.get().target(),
            Err(error) if error.code() == ErrorCode::NotFound => {
                free.get_or_insert(name);
                continue;
            }
            Err(error) => return Err(failure(error)),
        };
        let config = repo.config().map_err(failure)?;
        let Some(tip) = tip.filter(|_| holds(&config, &name, &tracked)) else {
            continue;
        };
        if let Some((remote, branch)) = &tracked {
            set_tracking_ref(&repo, remote, branch, head)?;
        }
        let behind = tip != head && repo.graph_descendant_of(head, tip).map_err(failure)?;
        if behind {
            let forward = BranchFastForwardRequest {
                branch_name: name.clone(),
                target: Some(head.to_string()),
                expected_tip_oid: Some(tip.to_string()),
            };
            crate::branch_fast_forward::fast_forward_branch(path, &forward)?;
        }
        return Ok(PullRequestBranch { branch_name: name, local_commits: tip != head && !behind });
    }
    let name = free.ok_or_else(|| Error::Validation { reason: BRANCH_DIVERGED.to_owned() })?;
    let mut config = local_config(&repo)?;
    let mut set = |key: &str, value: &str| {
        config.set_str(&format!("branch.{name}.{key}"), value).map_err(failure)
    };
    match &tracked {
        Some((remote, branch)) => {
            let merge = format!("{LOCAL_BRANCH_REF_PREFIX}{branch}");
            if !Reference::is_valid_name(&merge) {
                return Err(Error::Validation { reason: INVALID_HEAD.to_owned() });
            }
            set_tracking_ref(&repo, remote, branch, head)?;
            set("remote", remote)?;
            set("merge", &merge)?;
            set("pushRemote", remote)?;
            set("gitvanePushRef", &merge)?;
        }
        None => set("pushRemote", NO_PUSH_REMOTE)?,
    }
    let commit = repo.find_commit(head).map_err(failure)?;
    repo.branch(&name, &commit, false).map_err(failure)?;
    Ok(PullRequestBranch { branch_name: name, local_commits: false })
}

fn holds(config: &Config, name: &str, tracked: &Option<(String, &String)>) -> bool {
    let is = |key: &str, value: &str| matches!(config.get_string(&format!("branch.{name}.{key}")), Ok(held) if held == value);
    match tracked {
        Some((remote, branch)) => {
            is("remote", remote) && is("merge", &format!("{LOCAL_BRANCH_REF_PREFIX}{branch}"))
        }
        None => is("pushRemote", NO_PUSH_REMOTE),
    }
}

fn set_tracking_ref(repo: &Repository, remote: &str, branch: &str, head: Oid) -> Result<(), Error> {
    let tracking = format!("{REMOTE_BRANCH_REF_PREFIX}{remote}/{branch}");
    repo.reference(&tracking, head, true, REFLOG).map_err(|error| git_err(OPERATION, error))?;
    Ok(())
}

fn local_config(repo: &Repository) -> Result<Config, Error> {
    repo.config()
        .and_then(|config| config.open_level(ConfigLevel::Local))
        .map_err(|error| git_err(OPERATION, error))
}

fn fork_url(
    repo: &Repository,
    base_remote: Option<&str>,
    base_path: &str,
    fork_path: &str,
    web_url: &str,
) -> Result<String, Error> {
    let mut url = web_url.to_owned();
    if let Some(name) = base_remote {
        let remote = repo.find_remote(name).map_err(|error| git_err(OPERATION, error))?;
        let base = fetch_url(&remote)?;
        if !base.starts_with(WEB_SCHEME_PREFIX)
            && let Some(sibling) = sibling_repository_url(base, base_path, fork_path)
        {
            url = format!("{sibling}{GIT_SUFFIX}");
        }
    }
    Ok(CloneUrl::try_from(url)?.into())
}

fn fork_remote(
    path: &str,
    repo: &Repository,
    fork_path: &str,
    url: &str,
    branch: &str,
) -> Result<String, Error> {
    let failure = |error| git_err(OPERATION, error);
    let name = format!("{FORK_REMOTE_PREFIX}{}", fork_path.replace('/', "-"));
    let name = validated_remote_name(&name.to_ascii_lowercase())?;
    let key = |suffix: &str| format!("remote.{name}.{suffix}");
    let refspec =
        format!("+{LOCAL_BRANCH_REF_PREFIX}{branch}:{REMOTE_BRANCH_REF_PREFIX}{name}/{branch}");
    let mut taken = false;
    for held in repo.remotes().map_err(failure)?.iter() {
        taken |= held.map_err(failure)?.eq_ignore_ascii_case(&name);
    }
    if taken {
        let config = repo.config().map_err(failure)?;
        let ours = optional_config(config.get_bool(&key(PULL_REQUEST_REMOTE_KEY)), OPERATION)?;
        let remote = repo.find_remote(&name).map_err(failure)?;
        let held = fetch_url(&remote)?;
        let wanted = normalized_remote_identity(url);
        let same = held == url || (wanted.is_some() && normalized_remote_identity(held) == wanted);
        if ours != Some(true) || !same {
            return Err(Error::Validation { reason: format!("{name} {REMOTE_TAKEN}") });
        }
        let mut config = local_config(repo)?;
        if !config_values(&config, &key("fetch"))?.contains(&refspec) {
            config.set_multivar(&key("fetch"), APPEND_ONLY, &refspec).map_err(failure)?;
        }
    } else {
        if add_remote(path, &name, url)?.exit_code != 0 {
            return Err(Error::Validation { reason: format!("{name} {REMOTE_TAKEN}") });
        }
        let mut config = local_config(repo)?;
        config.set_multivar(&key("fetch"), ANY_VALUE, &refspec).map_err(failure)?;
        config.set_str(&key("tagOpt"), NO_TAGS).map_err(failure)?;
        config.set_bool(&key("skipFetchAll"), true).map_err(failure)?;
        config.set_bool(&key(PULL_REQUEST_REMOTE_KEY), true).map_err(failure)?;
    }
    Ok(name)
}
