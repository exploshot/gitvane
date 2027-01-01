use git2::{Config, ErrorCode, ObjectType};
use shared_errors::Error;

use super::is_filesystem_url;
use crate::{
    GitEnvironmentPolicy,
    credentials::{RemoteIdentity, RemoteScheme},
    repository::git_err,
};

const VALUE_NOT_UTF8: &str = "configuration value is not UTF-8";
const REMOTE: &str = "remote";
const CONFIG: &str = "config";
const URL_PREFIX: &str = "url.";
const INSTEAD_OF: &str = ".insteadof";
const PUSH_INSTEAD_OF: &str = ".pushinsteadof";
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
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
];
pub(super) const NO_SUCH_REMOTE: &str = "no such remote";
const MULTIPLE_PUSH_URLS_UNSUPPORTED: &str =
    "this remote has several push URLs; keep one in the remote settings to push over SSH";
const SSH_REMOTE_URL_INVALID: &str =
    "the SSH address of this remote is invalid; correct it in the remote settings";

pub(crate) fn is_ssh(url: &str) -> Result<bool, Error> {
    Ok(!is_filesystem_url(url) && RemoteIdentity::parse(url)?.scheme() == RemoteScheme::Ssh)
}

pub(crate) fn effective_fetch_url(
    repo_path: &str,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let config = repo.config().map_err(|error| git_err(REMOTE, error))?;
    let urls = match configured_urls(&config, remote_name, false) {
        Ok(urls) => urls,
        Err(Error::Git { operation: REMOTE, detail })
            if environment == GitEnvironmentPolicy::HonourCaller && detail == NO_SUCH_REMOTE =>
        {
            vec![rewrite_or_original(&config, remote_name, false)?]
        }
        Err(error) => return Err(error),
    };
    urls.into_iter().next().ok_or(Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID })
}

pub(super) fn rewritten_url(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    url: &str,
) -> Result<String, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let config = repo.config().map_err(|error| git_err(REMOTE, error))?;
    rewrite_or_original(&config, url, false)
}

pub(crate) fn blob_config_url(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    blob: &str,
    key: &str,
) -> Result<Option<String>, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let oid = crate::validation::parse_repository_oid(&repo, blob)
        .map_err(|error| git_err(CONFIG, error))?;
    let odb = repo.odb().map_err(|error| git_err(CONFIG, error))?;
    let object = odb.read(oid).map_err(|error| git_err(CONFIG, error))?;
    if object.kind() != ObjectType::Blob {
        return Err(Error::Validation { reason: "configuration object is not a blob".to_owned() });
    }
    let contents = String::from_utf8_lossy(object.data());
    let replaced = matches!(contents, std::borrow::Cow::Owned(_));
    let config = Config::create_from_str(&contents).map_err(|error| git_err(CONFIG, error))?;
    match config.get_string(key) {
        Ok(value) if replaced && value.contains(char::REPLACEMENT_CHARACTER) => {
            Err(Error::Git { operation: CONFIG, detail: VALUE_NOT_UTF8.to_owned() })
        }
        Ok(value) => {
            validate_url(&value)?;
            Ok(Some(value))
        }
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(CONFIG, error)),
    }
}

pub(super) fn effective_push_url(
    repo_path: &str,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let config = repo.config().map_err(|error| git_err(REMOTE, error))?;
    let urls = configured_urls(&config, remote_name, true)?;
    if urls.len() != 1 {
        return Err(Error::RemoteTransport { reason: MULTIPLE_PUSH_URLS_UNSUPPORTED });
    }
    urls.into_iter().next().ok_or(Error::RemoteTransport { reason: MULTIPLE_PUSH_URLS_UNSUPPORTED })
}

fn configured_urls(config: &Config, remote: &str, push: bool) -> Result<Vec<String>, Error> {
    let mut urls =
        if push { values(config, &format!("remote.{remote}.pushurl"))? } else { Vec::new() };
    let explicit_push = !urls.is_empty();
    if urls.is_empty() {
        urls = values(config, &format!("remote.{remote}.url"))?;
    }
    if urls.is_empty() {
        return Err(Error::Git { operation: REMOTE, detail: NO_SUCH_REMOTE.to_owned() });
    }
    urls.into_iter().map(|url| rewrite_or_original(config, &url, push && !explicit_push)).collect()
}

fn values(config: &Config, key: &str) -> Result<Vec<String>, Error> {
    let mut entries = match config.multivar(key, None) {
        Ok(entries) => entries,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(git_err(REMOTE, error)),
    };
    let mut values = Vec::new();
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(REMOTE, error))?;
        if !entry.has_value() {
            return Err(Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID });
        }
        let value = entry.value().map_err(|error| git_err(REMOTE, error))?;
        if value.is_empty() {
            values.clear();
        } else {
            validate_url(value)?;
            values.push(value.to_owned());
        }
    }
    Ok(values)
}

fn rewritten(config: &Config, url: &str, push: bool) -> Result<Option<String>, Error> {
    let suffix = if push { PUSH_INSTEAD_OF } else { INSTEAD_OF };
    let mut entries = config.entries(None).map_err(|error| git_err(REMOTE, error))?;
    let mut best: Option<(usize, String)> = None;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(REMOTE, error))?;
        let key = entry.name().map_err(|error| git_err(REMOTE, error))?;
        let Some(base) = key.strip_prefix(URL_PREFIX).and_then(|key| key.strip_suffix(suffix))
        else {
            continue;
        };
        if !entry.has_value() {
            return Err(Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID });
        }
        let prefix = entry.value().map_err(|error| git_err(REMOTE, error))?;
        if let Some(rest) = url.strip_prefix(prefix)
            && best.as_ref().is_none_or(|(length, _)| prefix.len() > *length)
        {
            best = Some((prefix.len(), format!("{base}{rest}")));
        }
    }
    Ok(best.map(|(_, url)| url))
}

fn rewrite_or_original(config: &Config, url: &str, push: bool) -> Result<String, Error> {
    validate_url(url)?;
    let rewritten = if push {
        match rewritten(config, url, true)? {
            Some(url) => Some(url),
            None => rewritten(config, url, false)?,
        }
    } else {
        rewritten(config, url, false)?
    };
    let result = match rewritten {
        Some(url) => url,
        None => url.to_owned(),
    };
    validate_url(&result)?;
    Ok(result)
}

fn validate_url(url: &str) -> Result<(), Error> {
    if url.is_empty() || url.chars().any(char::is_control) {
        return Err(Error::RemoteTransport { reason: SSH_REMOTE_URL_INVALID });
    }
    Ok(())
}
