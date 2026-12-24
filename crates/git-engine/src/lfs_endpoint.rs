use git2::{ErrorCode, ObjectType, Repository};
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
const MAX_ENDPOINT_URL_BYTES: usize = 8 * 1024;
const MAX_HOST_BYTES: usize = 253;
const MAX_LFSCONFIG_BYTES: usize = 64 * 1024;

pub struct LfsEndpointSource {
    url: String,
    remote: RemoteIdentity,
    foreign: bool,
}

impl LfsEndpointSource {
    pub fn is_foreign(&self) -> bool {
        self.foreign
    }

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
    accepted_server: Option<&str>,
) -> Result<LfsEndpointSource, Error> {
    let candidate = resolve_lfs_endpoint(repo_path, remote_name, environment)?;
    if candidate.is_foreign() && accepted_server != Some(candidate.remote().host()) {
        return Err(Error::LfsDownload {
            host: Some(candidate.remote().host().to_owned()),
            reason: LfsDownloadRefusal::RepositoryNamesOtherServer,
        });
    }
    Ok(candidate)
}

pub fn remote_workspace_lfs_endpoint(
    repo_path: &str,
    remote_name: &str,
) -> Result<LfsEndpointSource, Error> {
    let mut source =
        resolve_lfs_endpoint(repo_path, remote_name, GitEnvironmentPolicy::ScrubInherited)?;
    source.foreign = true;
    Ok(source)
}

impl LfsEndpointSource {
    pub fn from_remote_workspace(
        url: String,
        host: &str,
        accepted_server: Option<&str>,
    ) -> Result<Self, Error> {
        let mut source = validated_https_endpoint(url)?;
        if source.remote().host() != host {
            return Err(Error::LfsDownload {
                host: None,
                reason: LfsDownloadRefusal::EndpointInvalid,
            });
        }
        if accepted_server != Some(source.remote().host()) {
            return Err(Error::LfsDownload {
                host: Some(source.remote().host().to_owned()),
                reason: LfsDownloadRefusal::RemoteNeedsConsent,
            });
        }
        source.foreign = true;
        Ok(source)
    }
}

fn resolve_lfs_endpoint(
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
    let mut candidate = validated_https_endpoint(rewritten)?;
    if candidate.url() != default_url {
        candidate.foreign = true;
    }
    Ok(candidate)
}

fn tracked_lfs_url(
    repo: &Repository,
    repo_path: &str,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    let head = match repo.head() {
        Ok(head) => head,
        Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) => {
            return Ok(None);
        }
        Err(error) => return Err(git_err(LFS_ENDPOINT_OPERATION, error)),
    };
    let tree = head.peel_to_tree().map_err(|error| git_err(LFS_ENDPOINT_OPERATION, error))?;
    let Some(entry) = tree.get_name(LFSCONFIG_FILE_NAME) else {
        return Ok(None);
    };
    let (size, kind) = repo
        .odb()
        .and_then(|odb| odb.read_header(entry.id()))
        .map_err(|error| git_err(LFS_ENDPOINT_OPERATION, error))?;
    if kind != ObjectType::Blob || size > MAX_LFSCONFIG_BYTES {
        return Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::EndpointInvalid });
    }
    let read = |key: &str| {
        crate::remotes::blob_config_url(repo_path, environment, &entry.id().to_string(), key)
    };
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
    if url.len() > MAX_ENDPOINT_URL_BYTES {
        return Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::EndpointInvalid });
    }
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
        || parsed.host_str().is_some_and(|host| host.len() > MAX_HOST_BYTES)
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
    Ok(LfsEndpointSource { url, remote, foreign: false })
}

#[cfg(test)]
#[path = "../tests/unit/lfs_endpoint.rs"]
mod lfs_endpoint_tests;
