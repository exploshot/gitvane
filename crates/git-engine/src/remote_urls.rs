use std::process::{Command, Output, Stdio};

use git2::ErrorCode;
use shared_errors::Error;

use super::is_filesystem_url;
use super::ssh_session::{classify_failure, transport_failed};
use crate::credentials::{RemoteIdentity, RemoteScheme};
use crate::git_environment::config_values;

const GIT: &str = "git";
const LS_REMOTE: &str = "ls-remote";
const REMOTE: &str = "remote";
const GET_URL: &str = "get-url";
const GET_URL_FLAG: &str = "--get-url";
const ALL_URLS_FLAG: &str = "--all";
const PUSH_URLS_FLAG: &str = "--push";
const GIT_DIRECTORY_FLAG: &str = "-C";
const GIT_TERMINAL_PROMPT: &str = "GIT_TERMINAL_PROMPT";
const PROMPT_DISABLED: &str = "0";
const ARGUMENT_END: &str = "--";
const CONFIG: &str = "config";
const GIT_NO_REPLACE_OBJECTS: &str = "GIT_NO_REPLACE_OBJECTS";
const REPLACEMENTS_DISABLED: &str = "1";
const CONFIG_BLOB_FLAG: &str = "--blob";
const CONFIG_NO_INCLUDES_FLAG: &str = "--no-includes";
const CONFIG_GET_FLAG: &str = "--get";
const CONFIG_KEY_ABSENT: i32 = 1;
pub(super) const REPOSITORY_ENVIRONMENT: [&str; 14] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_CONFIG",
    "GIT_PREFIX",
    "GIT_GRAFT_FILE",
    GIT_NO_REPLACE_OBJECTS,
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
];
pub(super) const NO_SUCH_REMOTE: &str = "no such remote";
const MULTIPLE_PUSH_URLS_UNSUPPORTED: &str = "SSH push has multiple configured push URLs";
const SSH_REMOTE_URL_INVALID: &str = "SSH remote URL configuration is invalid";
const REMOTE_URL_LINE_END: char = '\n';

pub(crate) fn is_ssh(url: &str) -> Result<bool, Error> {
    Ok(!is_filesystem_url(url) && RemoteIdentity::parse(url)?.scheme() == RemoteScheme::Ssh)
}

pub(super) fn effective_fetch_url(
    repo_path: &str,
    remote_name: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<String, Error> {
    let urls = match configured_urls(repo_path, remote_name, false, environment) {
        Ok(urls) => urls,
        Err(Error::Git { operation: REMOTE, detail })
            if environment == crate::GitEnvironmentPolicy::HonourCaller
                && detail == NO_SUCH_REMOTE =>
        {
            let mut command = git(repo_path, environment)?;
            command.arg(LS_REMOTE).arg(GET_URL_FLAG).arg(ARGUMENT_END).arg(remote_name);
            let output = run_url_lookup(&mut command, LS_REMOTE)?;
            parse_urls(output.stdout)?
        }
        Err(error) => return Err(error),
    };
    urls.into_iter().next().ok_or(Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID })
}

pub(super) fn rewritten_url(
    repo_path: &str,
    environment: crate::GitEnvironmentPolicy,
    url: &str,
) -> Result<String, Error> {
    let mut command = git(repo_path, environment)?;
    command.arg(LS_REMOTE).arg(GET_URL_FLAG).arg(ARGUMENT_END).arg(url);
    let output = run_url_lookup(&mut command, LS_REMOTE)?;
    let urls = parse_urls(output.stdout)?;
    urls.into_iter().next().ok_or(Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID })
}

pub(crate) fn blob_config_url(
    repo_path: &str,
    environment: crate::GitEnvironmentPolicy,
    blob: &str,
    key: &str,
) -> Result<Option<String>, Error> {
    let mut command = git(repo_path, environment)?;
    command.env(GIT_NO_REPLACE_OBJECTS, REPLACEMENTS_DISABLED);
    command.arg(CONFIG).arg(CONFIG_BLOB_FLAG).arg(blob);
    command.arg(CONFIG_NO_INCLUDES_FLAG).arg(CONFIG_GET_FLAG).arg(key);
    let output = command.stdin(Stdio::null()).output().map_err(|_| transport_failed())?;
    match output.status.code() {
        Some(0) => Ok(parse_urls(output.stdout)?.into_iter().next()),
        Some(CONFIG_KEY_ABSENT) => Ok(None),
        _ => Err(classify_failure(CONFIG, &output.stderr)),
    }
}

pub(super) fn effective_push_url(
    repo_path: &str,
    remote_name: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<String, Error> {
    let urls = match configured_urls(repo_path, remote_name, true, environment) {
        Ok(urls) => urls,
        Err(Error::Git { operation: REMOTE, detail })
            if environment == crate::GitEnvironmentPolicy::HonourCaller
                && detail == NO_SUCH_REMOTE =>
        {
            caller_push_urls(repo_path, remote_name, environment)?
        }
        Err(error) => return Err(error),
    };
    if urls.len() != 1 {
        return Err(Error::RemoteTransport { reason: MULTIPLE_PUSH_URLS_UNSUPPORTED });
    }
    urls.into_iter().next().ok_or(Error::RemoteTransport { reason: MULTIPLE_PUSH_URLS_UNSUPPORTED })
}

fn caller_push_urls(
    repo_path: &str,
    remote_name: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Vec<String>, Error> {
    let repository = crate::caller_config::open(repo_path, environment)?;
    let remote = repository.find_remote(remote_name).map_err(|error| match error.code() {
        ErrorCode::NotFound => Error::Git { operation: REMOTE, detail: NO_SUCH_REMOTE.to_owned() },
        _ => crate::repository::git_err(REMOTE, error),
    })?;
    let config = repository.config().map_err(|error| crate::repository::git_err(CONFIG, error))?;
    let mut configured = config_values(&config, &format!("remote.{remote_name}.pushurl"))?;
    if configured.is_empty() {
        configured = config_values(&config, &format!("remote.{remote_name}.url"))?;
    }
    if configured.len() > 1 {
        return Err(Error::RemoteTransport { reason: MULTIPLE_PUSH_URLS_UNSUPPORTED });
    }
    Ok(vec![super::push_url(&remote)?.to_owned()])
}

fn configured_urls(
    repo_path: &str,
    remote_name: &str,
    push: bool,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Vec<String>, Error> {
    let mut command = git(repo_path, environment)?;
    command.arg(REMOTE).arg(GET_URL).arg(ALL_URLS_FLAG);
    if push {
        command.arg(PUSH_URLS_FLAG);
    }
    command.arg(ARGUMENT_END).arg(remote_name);
    let output = run_url_lookup(&mut command, REMOTE)?;
    if push && output.stdout.iter().all(|byte| *byte == b'\n') {
        return configured_urls(repo_path, remote_name, false, environment);
    }
    parse_urls(output.stdout)
}

fn parse_urls(stdout: Vec<u8>) -> Result<Vec<String>, Error> {
    let urls = String::from_utf8(stdout)
        .map_err(|_| Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID })?;
    if !urls.ends_with(REMOTE_URL_LINE_END) {
        return Err(Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID });
    }
    urls.lines()
        .map(|url| {
            if url.is_empty() || url.chars().any(char::is_control) {
                return Err(Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID });
            }
            Ok(url.to_owned())
        })
        .collect()
}

fn git(repo_path: &str, environment: crate::GitEnvironmentPolicy) -> Result<Command, Error> {
    let mut command = shared_types::child_environment::command(GIT);
    command.arg(GIT_DIRECTORY_FLAG).arg(repo_path).env(GIT_TERMINAL_PROMPT, PROMPT_DISABLED);
    for variable in REPOSITORY_ENVIRONMENT {
        command.env_remove(variable);
    }
    let repository = crate::repository::open_repository(repo_path)?;
    crate::git_environment::select_repository_location_with_optional_worktree(
        &mut command,
        &repository,
        environment,
    )?;
    Ok(command)
}

fn run_url_lookup(command: &mut Command, operation: &'static str) -> Result<Output, Error> {
    let output = command.stdin(Stdio::null()).output().map_err(|_| transport_failed())?;
    if !output.status.success() {
        return Err(classify_failure(operation, &output.stderr));
    }
    Ok(output)
}
