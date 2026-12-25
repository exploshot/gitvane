use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use git2::{Config, Repository};
use percent_encoding::percent_decode_str;
use shared_errors::{Error, LfsDownloadRefusal};
use url::Url;

use crate::GitEnvironmentPolicy;
use crate::credentials::{CredentialSource, RemoteIdentity, RemoteIntent, SecretBytes};
use crate::git_environment::optional_config;
use crate::http_settings::{HttpSettings, http_settings};
use crate::lfs_endpoint::{https_url_of_ssh_remote, lfs_info_url, remote_lfs_url_key};
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::remotes::{
    SshContext, effective_remote_url, fetch_url, is_filesystem_url, is_ssh,
    rewritten_configured_url, run_over_ssh,
};
use crate::repository::git_err;

const OPERATION: &str = "lfs_server";
const LFS_URL: &str = "lfs.url";
const DEFAULT_REMOTE: &str = "remote.lfsdefault";
const ORIGIN: &str = "origin";
const HEAD: &str = "HEAD";
const HTTP: &str = "http";
const HTTPS: &str = "https";
const GIT_PREFIX: &str = "git://";
const HTTPS_PREFIX: &str = "https://";
const SCHEME_SEPARATOR: &str = "://";
const PATH_SEPARATOR: char = '/';
const HOME_PATH_PREFIX: &str = "/~";
const MAX_URL_BYTES: usize = 8 * 1024;
const MAX_ACCESS_BYTES: usize = 64 * 1024;
const AUTHENTICATE: &str = "git-lfs-authenticate";
const DOWNLOAD: &str = "download";
const PLAIN_PATH_CHARACTERS: &str = "/._-~+@,:=";
const QUOTE: char = '\'';
const QUOTED_QUOTE: &str = "'\\''";
const OPTION_PREFIX: char = '-';

fn refused(host: Option<&str>, reason: LfsDownloadRefusal) -> Error {
    Error::LfsDownload { host: host.map(str::to_owned), reason }
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

pub struct LfsAddress {
    url: Url,
    username: Option<String>,
    password: Option<SecretBytes>,
}

impl LfsAddress {
    fn parse(address: &str) -> Result<Self, Error> {
        let invalid = || refused(None, LfsDownloadRefusal::EndpointInvalid);
        if address.len() > MAX_URL_BYTES || address.chars().any(char::is_control) {
            return Err(invalid());
        }
        let mut url = Url::parse(address).map_err(|_| invalid())?;
        if !matches!(url.scheme(), HTTP | HTTPS) {
            return Err(refused(url.host_str(), LfsDownloadRefusal::EndpointNotHttps));
        }
        if url.host_str().is_none() || url.fragment().is_some() {
            return Err(invalid());
        }
        let decoded = |text: &str| -> Result<String, Error> {
            Ok(percent_decode_str(text).decode_utf8().map_err(|_| invalid())?.into_owned())
        };
        let username =
            if url.username().is_empty() { None } else { Some(decoded(url.username())?) };
        let password = url.password().map(decoded).transpose()?;
        url.set_username("").and_then(|()| url.set_password(None)).map_err(|()| invalid())?;
        Ok(Self { url, username, password: password.map(|password| password.into_bytes().into()) })
    }

    pub fn url(&self) -> &Url {
        &self.url
    }

    pub fn username(&self) -> Option<&str> {
        self.username.as_deref()
    }

    pub fn password(&self) -> Option<&SecretBytes> {
        self.password.as_ref()
    }
}

struct SshRemote {
    url: String,
    path: String,
}

impl SshRemote {
    fn parse(url: &str) -> Result<Self, Error> {
        let invalid = || refused(None, LfsDownloadRefusal::EndpointInvalid);
        let path = match url.split_once(SCHEME_SEPARATOR) {
            Some((_, remainder)) => {
                let start = remainder.find(PATH_SEPARATOR).ok_or_else(invalid)?;
                let path = percent_decode_str(&remainder[start..])
                    .decode_utf8()
                    .map_err(|_| invalid())?
                    .into_owned();
                match path.strip_prefix(PATH_SEPARATOR) {
                    Some(home) if path.starts_with(HOME_PATH_PREFIX) => home.to_owned(),
                    _ => path,
                }
            }
            None => url.split_once(':').ok_or_else(invalid)?.1.to_owned(),
        };
        if path.is_empty() || path.starts_with(OPTION_PREFIX) || path.chars().any(char::is_control)
        {
            return Err(invalid());
        }
        Ok(Self { url: url.to_owned(), path })
    }

    fn command(&self) -> String {
        let is_plain = self.path.chars().all(|character| {
            character.is_ascii_alphanumeric() || PLAIN_PATH_CHARACTERS.contains(character)
        });
        if is_plain {
            format!("{AUTHENTICATE} {} {DOWNLOAD}", self.path)
        } else {
            let path = self.path.replace(QUOTE, QUOTED_QUOTE);
            format!("{AUTHENTICATE} {QUOTE}{path}{QUOTE} {DOWNLOAD}")
        }
    }
}

struct Place {
    address: Option<LfsAddress>,
    ssh: Option<SshRemote>,
}

impl Place {
    fn from_user(url: &str) -> Result<Self, Error> {
        if is_filesystem_url(url) {
            return Err(refused(None, LfsDownloadRefusal::NotOnServer));
        }
        if is_ssh(url).is_ok_and(|ssh| ssh) {
            return Self::over_ssh(url);
        }
        Ok(Self { address: Some(LfsAddress::parse(url)?), ssh: None })
    }

    fn from_remote(url: &str) -> Result<Self, Error> {
        if is_filesystem_url(url) || is_ssh(url).is_ok_and(|ssh| ssh) {
            return Self::from_user(url);
        }
        let url = match url.strip_prefix(GIT_PREFIX) {
            Some(rest) => {
                let parsed = Url::parse(url).ok();
                let host = parsed.as_ref().and_then(Url::host_str);
                let path = rest.split_once(PATH_SEPARATOR);
                match (host, path) {
                    (Some(host), Some((_, path))) => format!("{HTTPS_PREFIX}{host}/{path}"),
                    _ => return Err(refused(None, LfsDownloadRefusal::EndpointInvalid)),
                }
            }
            None => url.to_owned(),
        };
        Ok(Self { address: Some(LfsAddress::parse(&lfs_info_url(&url))?), ssh: None })
    }

    fn over_ssh(url: &str) -> Result<Self, Error> {
        let identity = RemoteIdentity::parse(url)?;
        let address = match https_url_of_ssh_remote(url, identity.host()) {
            Ok(url) => Some(LfsAddress::parse(&lfs_info_url(&url))?),
            Err(error) => {
                tracing::debug!(%error, "the SSH remote has no https address");
                None
            }
        };
        Ok(Self { address, ssh: Some(SshRemote::parse(url)?) })
    }

    fn named_by_repository(url: &str, remote: Option<Self>) -> Result<Named, Error> {
        if is_filesystem_url(url) {
            return Err(refused(None, LfsDownloadRefusal::RepositoryNamesOtherServer));
        }
        if is_ssh(url).is_ok_and(|ssh| ssh) {
            let host = RemoteIdentity::parse(url)?.host().to_owned();
            let of_remote = remote.as_ref().and_then(|place| place.ssh.as_ref());
            if !of_remote.is_some_and(|ssh| ssh_login(&ssh.url) == ssh_login(url)) {
                return Err(refused(Some(&host), LfsDownloadRefusal::RepositoryNamesOtherServer));
            }
            return Ok(Named { place: Self::over_ssh(url)?, is_remote: true });
        }
        let named = LfsAddress::parse(url)?;
        let of_remote = remote.as_ref().and_then(|place| place.address.as_ref());
        let is_remote = of_remote.is_some_and(|address| address.url.origin() == named.url.origin());
        if named.url.scheme() == HTTP && !is_remote {
            return Err(refused(named.url.host_str(), LfsDownloadRefusal::EndpointNotHttps));
        }
        if let Some(remote) = remote
            && remote.address.as_ref().is_some_and(|address| address.url == named.url)
        {
            return Ok(Named { place: remote, is_remote });
        }
        let address = LfsAddress { url: named.url, username: None, password: None };
        Ok(Named { place: Self { address: Some(address), ssh: None }, is_remote })
    }
}

fn ssh_login(url: &str) -> &str {
    let (start, separator) = match url.find(SCHEME_SEPARATOR) {
        Some(index) => (index + SCHEME_SEPARATOR.len(), PATH_SEPARATOR),
        None => (0, ':'),
    };
    let login = &url[start..];
    match login.find(separator) {
        Some(end) => &login[..end],
        None => login,
    }
}

struct Named {
    place: Place,
    is_remote: bool,
}

pub struct LfsServer {
    repo_path: String,
    environment: GitEnvironmentPolicy,
    remote_name: Option<String>,
    place: Place,
    asks: bool,
}

impl LfsServer {
    pub(crate) fn resolve(
        repo: &Repository,
        repo_path: &str,
        config: &Config,
        tracked: Option<&Config>,
        environment: GitEnvironmentPolicy,
    ) -> Result<Arc<Self>, Error> {
        let remote_name = remote_name(repo, config)?;
        let (place, asks) = match configured_url(config, remote_name.as_deref())? {
            Some(url) => {
                let url = rewritten_configured_url(repo_path, environment, &url)?;
                (Place::from_user(&url)?, true)
            }
            None => {
                let remote = match &remote_name {
                    Some(name) => {
                        let url = remote_url(repo, repo_path, name, environment)?;
                        Some(Place::from_remote(&url))
                    }
                    None => None,
                };
                let tracked = match tracked {
                    Some(tracked) => configured_url(tracked, remote_name.as_deref())?,
                    None => None,
                };
                match tracked {
                    Some(url) => {
                        let url = rewritten_configured_url(repo_path, environment, &url)?;
                        let remote = remote.and_then(Result::ok);
                        let Named { place, is_remote } = Place::named_by_repository(&url, remote)?;
                        (place, is_remote)
                    }
                    None => {
                        let missing = || refused(None, LfsDownloadRefusal::NoRemote);
                        (remote.ok_or_else(missing)??, true)
                    }
                }
            }
        };
        Ok(Arc::new(Self {
            repo_path: repo_path.to_owned(),
            environment,
            remote_name,
            place,
            asks,
        }))
    }

    pub fn repo_path(&self) -> &str {
        &self.repo_path
    }

    pub fn address(&self) -> Option<&LfsAddress> {
        self.place.address.as_ref()
    }

    pub fn uses_ssh(&self) -> bool {
        self.place.ssh.is_some()
    }

    pub fn may_ask(&self) -> bool {
        self.asks
    }

    pub fn ssh_access(
        &self,
        source: &dyn CredentialSource,
        stopped: &AtomicBool,
    ) -> Result<Vec<u8>, Error> {
        let ssh = self
            .place
            .ssh
            .as_ref()
            .ok_or_else(|| refused(None, LfsDownloadRefusal::EndpointInvalid))?;
        let repo = crate::caller_config::open(&self.repo_path, self.environment)?;
        let cancelled = || stopped.load(Ordering::Relaxed);
        let context = SshContext {
            remote_name: self.remote_name.as_deref(),
            cancelled: Some(&cancelled),
            ..SshContext::new(&repo, self.environment)
        };
        run_over_ssh(&ssh.url, source, context, &ssh.command(), MAX_ACCESS_BYTES)
    }

    pub fn server_settings(&self, url: &Url) -> Result<HttpSettings, Error> {
        self.settings(self.remote_name.as_deref(), url)
    }

    pub fn storage_settings(&self, url: &Url) -> Result<HttpSettings, Error> {
        self.settings(None, url)
    }

    fn settings(&self, remote_name: Option<&str>, url: &Url) -> Result<HttpSettings, Error> {
        let repo = crate::caller_config::open(&self.repo_path, self.environment)?;
        http_settings(&repo.config().map_err(failed)?, remote_name, url)
    }
}

pub(crate) fn configured_file_addresses(
    repo: &Repository,
    config: &Config,
) -> Result<Vec<String>, Error> {
    let configured = configured_url(config, remote_name(repo, config)?.as_deref())?;
    Ok(configured.into_iter().filter(|url| is_filesystem_url(url)).collect())
}

fn configured_url(config: &Config, remote_name: Option<&str>) -> Result<Option<String>, Error> {
    let of_remote = match remote_name {
        Some(name) => optional_config(config.get_string(&remote_lfs_url_key(name)), OPERATION)?,
        None => None,
    };
    match of_remote {
        Some(url) => Ok(Some(url)),
        None => optional_config(config.get_string(LFS_URL), OPERATION),
    }
}

fn remote_name(repo: &Repository, config: &Config) -> Result<Option<String>, Error> {
    let remotes = repo.remotes().map_err(failed)?;
    let names = remotes.iter().collect::<Result<Vec<_>, _>>().map_err(failed)?;
    let head = optional_config(repo.find_reference(HEAD), OPERATION)?;
    let branch = match &head {
        Some(head) => head.symbolic_target().map_err(failed)?,
        None => None,
    };
    let of_branch = branch
        .and_then(|branch| branch.strip_prefix(LOCAL_BRANCH_REF_PREFIX))
        .map(|branch| format!("branch.{branch}.remote"));
    for key in of_branch.as_deref().into_iter().chain([DEFAULT_REMOTE]) {
        if let Some(name) = optional_config(config.get_string(key), OPERATION)?
            && names.contains(&name.as_str())
        {
            return Ok(Some(name));
        }
    }
    Ok(match names.as_slice() {
        [only] => Some((*only).to_owned()),
        names => names.contains(&ORIGIN).then(|| ORIGIN.to_owned()),
    })
}

fn remote_url(
    repo: &Repository,
    repo_path: &str,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    let remote = repo.find_remote(remote_name).map_err(failed)?;
    let configured = fetch_url(&remote)?;
    if environment == GitEnvironmentPolicy::HonourCaller || is_ssh(configured).is_ok_and(|ssh| ssh)
    {
        return effective_remote_url(
            repo,
            repo_path,
            remote_name,
            environment,
            RemoteIntent::Fetch,
        );
    }
    Ok(configured.to_owned())
}
