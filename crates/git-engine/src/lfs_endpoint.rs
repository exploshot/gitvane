use git2::{ErrorCode, Repository};
use shared_errors::{Error, LfsDownloadRefusal};

use crate::credentials::{RemoteIdentity, RemoteIntent, RemoteScheme};
use crate::git_environment::GitEnvironmentPolicy;
use crate::repository::git_err;

const LFS_ENDPOINT_OPERATION: &str = "lfs_endpoint_source";
const LFS_REMOTE_URL_CONFIG_SUFFIX: &str = ".lfsurl";
const LFS_URL_CONFIG_KEY: &str = "lfs.url";
const GIT_SUFFIX: &str = ".git";
const LFS_INFO_SUFFIX: &str = "/info/lfs";
const LFSCONFIG_FILE_NAME: &str = ".lfsconfig";

pub struct LfsEndpointSource {
    url: String,
    remote: RemoteIdentity,
}

impl LfsEndpointSource {
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn remote(&self) -> &RemoteIdentity {
        &self.remote
    }
}

pub fn lfs_endpoint_source(
    repo_path: &str,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<LfsEndpointSource, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let remote_name = crate::remotes::validated_remote_name(remote_name)?;
    let config = repo.config().map_err(|error| git_err(LFS_ENDPOINT_OPERATION, error))?;
    if let Some(configured) = configured_lfs_url(&config, &remote_name)? {
        let rewritten =
            crate::remotes::rewritten_configured_url(repo_path, environment, &configured)?;
        return validated_https_endpoint(rewritten);
    }
    let fetch_url = crate::remotes::effective_remote_url(
        &repo,
        repo_path,
        &remote_name,
        environment,
        RemoteIntent::Fetch,
    )
    .map_err(|_| Error::LfsDownload { host: None, reason: LfsDownloadRefusal::NoRemote })?;
    let identity = RemoteIdentity::parse(&fetch_url).map_err(|_| Error::LfsDownload {
        host: None,
        reason: LfsDownloadRefusal::EndpointInvalid,
    })?;
    if identity.scheme() != RemoteScheme::Https {
        return Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::SshNeedsAccount });
    }
    let default_url = lfs_info_url(&fetch_url);
    let Some(tracked) = tracked_lfs_url(&repo, repo_path, &remote_name, environment)? else {
        return validated_https_endpoint(default_url);
    };
    let rewritten = crate::remotes::rewritten_configured_url(repo_path, environment, &tracked)?;
    validated_https_endpoint(default_or_refuse(default_url, &rewritten)?)
}

fn default_or_refuse(default_url: String, candidate_url: &str) -> Result<String, Error> {
    let candidate = RemoteIdentity::parse(candidate_url).map_err(|_| Error::LfsDownload {
        host: None,
        reason: LfsDownloadRefusal::EndpointInvalid,
    })?;
    if candidate_url == default_url {
        Ok(default_url)
    } else {
        Err(Error::LfsDownload {
            host: Some(candidate.host().to_owned()),
            reason: LfsDownloadRefusal::RepositoryNamesOtherServer,
        })
    }
}

fn tracked_lfs_url(
    repo: &Repository,
    repo_path: &str,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    let Some(workdir) = repo.workdir() else {
        return Ok(None);
    };
    let path = workdir.join(LFSCONFIG_FILE_NAME);
    if !path.is_file() {
        return Ok(None);
    }
    let read = |key: &str| crate::remotes::file_config_url(repo_path, environment, &path, key);
    match read(&remote_lfs_url_key(remote_name))? {
        Some(configured) => Ok(Some(configured)),
        None => read(LFS_URL_CONFIG_KEY),
    }
}

fn remote_lfs_url_key(remote_name: &str) -> String {
    format!("remote.{remote_name}{LFS_REMOTE_URL_CONFIG_SUFFIX}")
}

fn configured_lfs_url(config: &git2::Config, remote_name: &str) -> Result<Option<String>, Error> {
    match config_string(config, &remote_lfs_url_key(remote_name))? {
        Some(configured) => Ok(Some(configured)),
        None => config_string(config, LFS_URL_CONFIG_KEY),
    }
}

fn config_string(config: &git2::Config, key: &str) -> Result<Option<String>, Error> {
    match config.get_string(key) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(LFS_ENDPOINT_OPERATION, error)),
    }
}

fn lfs_info_url(fetch_url: &str) -> String {
    let base = match fetch_url.strip_suffix('/') {
        Some(trimmed) => trimmed,
        None => fetch_url,
    };
    if base.ends_with(GIT_SUFFIX) {
        format!("{base}{LFS_INFO_SUFFIX}")
    } else {
        format!("{base}{GIT_SUFFIX}{LFS_INFO_SUFFIX}")
    }
}

fn validated_https_endpoint(url: String) -> Result<LfsEndpointSource, Error> {
    let parsed = url::Url::parse(&url).map_err(|_| Error::LfsDownload {
        host: None,
        reason: LfsDownloadRefusal::EndpointInvalid,
    })?;
    if parsed.scheme() != "https" {
        return Err(Error::LfsDownload {
            host: None,
            reason: LfsDownloadRefusal::EndpointNotHttps,
        });
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.host_str().is_none()
    {
        return Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::EndpointInvalid });
    }
    let remote = RemoteIdentity::parse(&url).map_err(|_| Error::LfsDownload {
        host: None,
        reason: LfsDownloadRefusal::EndpointInvalid,
    })?;
    let agrees = remote.scheme() == RemoteScheme::Https
        && parsed.host_str() == Some(remote.host())
        && parsed.port_or_known_default() == Some(remote.port());
    if !agrees {
        return Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::EndpointInvalid });
    }
    Ok(LfsEndpointSource { url, remote })
}

#[cfg(test)]
#[path = "../tests/unit/lfs_endpoint.rs"]
mod lfs_endpoint_tests;
