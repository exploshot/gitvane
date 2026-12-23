use git2::ErrorCode;
use shared_errors::{Error, LfsDownloadRefusal};

use crate::credentials::{RemoteIdentity, RemoteIntent, RemoteScheme};
use crate::git_environment::GitEnvironmentPolicy;
use crate::repository::git_err;

const LFS_ENDPOINT_OPERATION: &str = "lfs_endpoint_source";
const LFS_REMOTE_URL_CONFIG_SUFFIX: &str = ".lfsurl";
const LFS_URL_CONFIG_KEY: &str = "lfs.url";
const GIT_SUFFIX: &str = ".git";
const LFS_INFO_SUFFIX: &str = "/info/lfs";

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
    if let Some(configured) =
        config_string(&config, &format!("remote.{remote_name}{LFS_REMOTE_URL_CONFIG_SUFFIX}"))?
    {
        let rewritten =
            crate::remotes::rewritten_configured_url(repo_path, environment, &configured)?;
        return validated_https_endpoint(rewritten);
    }
    if let Some(configured) = config_string(&config, LFS_URL_CONFIG_KEY)? {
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
    validated_https_endpoint(lfs_info_url(&fetch_url))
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
    Ok(LfsEndpointSource { url, remote })
}

#[cfg(test)]
#[path = "../tests/unit/lfs_endpoint.rs"]
mod lfs_endpoint_tests;
