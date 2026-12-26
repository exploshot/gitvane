use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::num::NonZeroU32;
use std::process::Command;
use std::sync::Arc;

use git2::{Config, Repository};
use percent_encoding::percent_decode_str;
use shared_errors::{Error, LfsDownloadRefusal};
use shared_types::LfsAllowance;
use url::Url;

use crate::GitEnvironmentPolicy;
use crate::checkout_filters::filter_command;
use crate::credential_config::{Specificity, specificity};
use crate::credentials::{
    CredentialSource, RemoteIdentity, RemoteScheme, SecretBytes, split_scp_address,
};
use crate::external_filter::quoted;
use crate::git_environment::optional_config;
use crate::http_settings::{Audience, HttpConfig, HttpSettings};
use crate::lfs_endpoint::{https_url_of_ssh_remote, lfs_info_url, remote_lfs_url_key};
use crate::lfs_pointer::lfs_temporary_directory;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::remotes::remote_urls::effective_fetch_url;
use crate::remotes::{
    SshContext, fetch_url, is_filesystem_url, rewritten_configured_url, run_over_ssh, ssh_host_name,
};
use crate::repository::git_err;

const OPERATION: &str = "lfs_server";
const LFS_URL: &str = "lfs.url";
const LFS_PUSH_URL: &str = "lfs.pushurl";
const LFS_ENTRIES: &str = "^lfs\\.";
const LFS_PREFIX: &str = "lfs.";
const KEY_SEPARATOR: char = '.';
const STANDALONE_TRANSFER: &str = "standalonetransferagent";
const CUSTOM_TRANSFER: &str = "customtransfer.";
const TRANSFER_PATH: &str = "path";
const TRANSFER_ARGUMENTS: &str = "args";
const TRANSFER_DIRECTION: &str = "direction";
const UPLOAD: &str = "upload";
const LOCKS_VERIFY: &str = "locksverify";
const BASIC_TRANSFERS_ONLY: &str = "basictransfersonly";
const PARALLEL_TRANSFERS: &str = "concurrenttransfers";
const DEFAULT_PARALLEL_TRANSFERS: u32 = 8;
const PARALLEL_TRANSFERS_INVALID: &str = "lfs.concurrenttransfers is not a number above zero";
const ARGUMENT_SEPARATOR: &str = " ";
const SSH_TRANSFER: &str = "sshtransfer";
const ONLY_SSH_TRANSFER: &str = "always";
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LfsPermission {
    Server(String),
    ServerInside(String),
    Storage(String),
    Workspace { address: String, is_inside: bool },
    WorkspaceOnce { address: String, remembered: String, is_inside: bool },
}

impl LfsPermission {
    pub fn asked_by(error: &Error) -> Option<Self> {
        match error {
            Error::LfsDownload {
                host: Some(origin),
                reason: LfsDownloadRefusal::RepositoryNamesOtherServer,
            } => Some(Self::Server(origin.clone())),
            Error::LfsDownload {
                host: Some(origin),
                reason: LfsDownloadRefusal::RepositoryServerInside,
            } => Some(Self::ServerInside(origin.clone())),
            Error::LfsDownload {
                host: Some(origin),
                reason: LfsDownloadRefusal::StorageNeedsConsent,
            } => Some(Self::Storage(origin.clone())),
            Error::LfsAddressChanged { address, remembered, is_inside } => {
                Some(Self::WorkspaceOnce {
                    address: address.clone(),
                    remembered: remembered.clone(),
                    is_inside: *is_inside,
                })
            }
            Error::LfsDownload {
                host: Some(address),
                reason: LfsDownloadRefusal::RemoteNeedsConsent,
            } => Some(Self::Workspace { address: address.clone(), is_inside: false }),
            Error::LfsDownload {
                host: Some(address),
                reason: LfsDownloadRefusal::RemoteInsideNeedsConsent,
            } => Some(Self::Workspace { address: address.clone(), is_inside: true }),
            _ => None,
        }
    }

    pub fn push_allowance(&self) -> Option<LfsAllowance> {
        match self {
            Self::Server(origin) => Some(LfsAllowance::Server(origin.clone())),
            Self::ServerInside(origin) => Some(LfsAllowance::ServerInside(origin.clone())),
            Self::Storage(origin) => Some(LfsAllowance::Storage(origin.clone())),
            Self::Workspace { .. } | Self::WorkspaceOnce { .. } => None,
        }
    }

    pub fn allowed_for_push(allowance: &LfsAllowance) -> Self {
        match allowance {
            LfsAllowance::Server(origin) => Self::Server(origin.clone()),
            LfsAllowance::ServerInside(origin) => Self::ServerInside(origin.clone()),
            LfsAllowance::Storage(origin) => Self::Storage(origin.clone()),
        }
    }

    pub fn origin(&self) -> &str {
        match self {
            Self::Server(origin) | Self::ServerInside(origin) | Self::Storage(origin) => origin,
            Self::Workspace { address, .. } | Self::WorkspaceOnce { address, .. } => address,
        }
    }
}

pub fn lfs_origin(url: &Url) -> String {
    let origin = url.origin().ascii_serialization();
    match origin.strip_prefix(HTTPS_PREFIX) {
        Some(host) => host.to_owned(),
        None => origin,
    }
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
            None => split_scp_address(url).ok_or_else(invalid)?.1.to_owned(),
        };
        if path.is_empty() || path.starts_with(OPTION_PREFIX) || path.chars().any(char::is_control)
        {
            return Err(invalid());
        }
        Ok(Self { url: url.to_owned(), path })
    }

    fn command(&self, operation: &str) -> String {
        let is_plain = self.path.chars().all(|character| {
            character.is_ascii_alphanumeric() || PLAIN_PATH_CHARACTERS.contains(character)
        });
        if is_plain {
            format!("{AUTHENTICATE} {} {operation}", self.path)
        } else {
            let path = self.path.replace(QUOTE, QUOTED_QUOTE);
            format!("{AUTHENTICATE} {QUOTE}{path}{QUOTE} {operation}")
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
        if is_ssh_remote(url) {
            return Self::over_ssh(url);
        }
        Ok(Self { address: Some(LfsAddress::parse(url)?), ssh: None })
    }

    fn from_remote(url: &str) -> Result<Self, Error> {
        if is_filesystem_url(url) || is_ssh_remote(url) {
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
        let identity = RemoteIdentity::of_ssh_remote(url)?;
        let address = https_url_of_ssh_remote(url, identity.host())
            .map(|url| LfsAddress::parse(&lfs_info_url(&url)))
            .transpose()?;
        Ok(Self { address, ssh: Some(SshRemote::parse(url)?) })
    }

    fn named_by_repository(url: &str, remote: Option<Self>) -> Result<(Self, NamedBy), Error> {
        if is_filesystem_url(url) {
            return Err(refused(None, LfsDownloadRefusal::RepositoryNamesOtherServer));
        }
        if is_ssh_remote(url) {
            let of_remote =
                remote.filter(|place| place.ssh.as_ref().is_some_and(|ssh| ssh.url == url));
            let host = RemoteIdentity::of_ssh_remote(url)?.host().to_owned();
            return of_remote
                .map(|remote| (remote, NamedBy::Remote))
                .ok_or_else(|| refused(Some(&host), LfsDownloadRefusal::EndpointNotHttps));
        }
        let url = LfsAddress::parse(url)?.url;
        if let Some(remote) = remote
            && remote.address.as_ref().is_some_and(|address| address.url == url)
        {
            return Ok((remote, NamedBy::Remote));
        }
        if url.scheme() != HTTPS {
            return Err(refused(url.host_str(), LfsDownloadRefusal::EndpointNotHttps));
        }
        let address = LfsAddress { url, username: None, password: None };
        Ok((Self { address: Some(address), ssh: None }, NamedBy::Repository))
    }
}

fn is_ssh_remote(url: &str) -> bool {
    !is_filesystem_url(url)
        && RemoteIdentity::of_ssh_remote(url)
            .is_ok_and(|identity| identity.scheme() == RemoteScheme::Ssh)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LfsHop {
    Server,
    Storage,
    Redirected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NamedBy {
    User,
    Remote,
    Repository,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferAgent {
    name: String,
    script: OsString,
}

impl TransferAgent {
    pub fn name(&self) -> &str {
        &self.name
    }
}

struct Transfers {
    agents: Vec<TransferAgent>,
    standalone: Option<TransferAgent>,
    parallel: u32,
    locks_verify: Option<bool>,
}

pub struct LfsServer {
    repo_path: String,
    environment: GitEnvironmentPolicy,
    remote_name: Option<String>,
    place: Place,
    named_by: NamedBy,
    permissions: Vec<LfsPermission>,
    http: HttpConfig,
    transfers: Transfers,
    push_url: Option<String>,
}

pub(crate) struct LfsDestination<'a> {
    pub(crate) remote_name: Option<&'a str>,
    pub(crate) push_url: Option<&'a str>,
}

impl LfsServer {
    pub(crate) fn resolve(
        repo: &Repository,
        repo_path: &str,
        config: &Config,
        tracked: Option<&Config>,
        permission: Option<LfsPermission>,
        environment: GitEnvironmentPolicy,
    ) -> Result<Arc<Self>, Error> {
        let name = remote_name(repo, config)?;
        let destination = LfsDestination { remote_name: name.as_deref(), push_url: None };
        let permissions = permission.into_iter().collect();
        Self::towards(repo, repo_path, (config, tracked), &destination, permissions, environment)
    }

    pub(crate) fn resolve_for_upload(
        repo: &Repository,
        repo_path: &str,
        (config, tracked): (&Config, Option<&Config>),
        destination: &LfsDestination<'_>,
        allowed: &[LfsAllowance],
        environment: GitEnvironmentPolicy,
    ) -> Result<Arc<Self>, Error> {
        let configs = (config, tracked);
        let permissions = allowed.iter().map(LfsPermission::allowed_for_push).collect();
        Self::towards(repo, repo_path, configs, destination, permissions, environment)
    }

    fn towards(
        repo: &Repository,
        repo_path: &str,
        (config, tracked): (&Config, Option<&Config>),
        destination: &LfsDestination<'_>,
        permissions: Vec<LfsPermission>,
        environment: GitEnvironmentPolicy,
    ) -> Result<Arc<Self>, Error> {
        let remote_name = destination.remote_name.map(str::to_owned);
        let named = named_place(repo, repo_path, (config, tracked), environment, destination);
        let mut transfers = Transfers::read(config, named.as_ref().ok().map(|(place, _)| place))?;
        let (place, named_by) = match named {
            Err(_) if transfers.standalone.is_some() => {
                (Place { address: None, ssh: None }, NamedBy::Repository)
            }
            named => named?,
        };
        if named_by == NamedBy::Repository {
            transfers.agents.clear();
            if let Some(address) = &place.address
                && transfers.standalone.is_none()
            {
                let origin = lfs_origin(&address.url);
                let is_permitted = permissions.iter().any(|permission| {
                    matches!(
                        permission,
                        LfsPermission::Server(allowed) | LfsPermission::ServerInside(allowed)
                            if *allowed == origin
                    )
                });
                if !is_permitted {
                    let reason = LfsDownloadRefusal::RepositoryNamesOtherServer;
                    return Err(refused(Some(&origin), reason));
                }
            }
        }
        let settings = crate::caller_config::open(repo_path, environment)?;
        let settings = settings.config().map_err(failed)?;
        Ok(Arc::new(Self {
            repo_path: repo_path.to_owned(),
            environment,
            http: HttpConfig::read(&settings, remote_name.as_deref())?,
            remote_name,
            place,
            named_by,
            permissions,
            transfers,
            push_url: destination.push_url.map(str::to_owned),
        }))
    }

    pub fn remote_name(&self) -> &str {
        match &self.remote_name {
            Some(name) => name,
            None => ORIGIN,
        }
    }

    pub fn agents(&self) -> &[TransferAgent] {
        &self.transfers.agents
    }

    pub fn standalone_agent(&self) -> Option<&TransferAgent> {
        self.transfers.standalone.as_ref()
    }

    pub fn verifies_locks(&self) -> Option<bool> {
        self.transfers.locks_verify
    }

    pub fn parallel_transfers(&self) -> u32 {
        self.transfers.parallel
    }

    pub fn agent_command(&self, agent: &TransferAgent) -> Result<Command, Error> {
        let repo = crate::caller_config::open(&self.repo_path, self.environment)?;
        let temporary = lfs_temporary_directory(&repo)?;
        std::fs::create_dir_all(&temporary).map_err(|error| Error::Repo {
            operation: OPERATION,
            path: Some(temporary),
            detail: error.to_string(),
        })?;
        filter_command(&repo, self.environment, &agent.script)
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

    pub fn may_sign_in(&self) -> bool {
        self.named_by != NamedBy::Repository
    }

    pub fn is_own(&self, url: &Url) -> bool {
        self.may_sign_in() && self.address().is_some_and(|own| own.url.origin() == url.origin())
    }

    pub fn is_permitted_storage(&self, url: &Url) -> bool {
        let origin = lfs_origin(url);
        let is_allowed = self.permissions.iter().any(|permission| {
            matches!(
                permission,
                LfsPermission::ServerInside(allowed) | LfsPermission::Storage(allowed)
                    if *allowed == origin
            )
        });
        is_allowed && !self.is_own(url)
    }

    pub fn trusted_hosts(&self) -> Result<Vec<String>, Error> {
        let mut hosts = Vec::new();
        if self.named_by == NamedBy::User {
            hosts.extend(match (&self.place.ssh, &self.place.address) {
                (Some(ssh), _) => Some(ssh_host_name(&ssh.url)?),
                (None, Some(address)) => address.url.host_str().map(str::to_owned),
                (None, None) => None,
            });
        }
        let url = match (&self.push_url, &self.remote_name) {
            (Some(url), _) => url.clone(),
            (None, Some(name)) => {
                let repo = crate::caller_config::open(&self.repo_path, self.environment)?;
                remote_url(&repo, &self.repo_path, name, self.environment)?
            }
            (None, None) => return Ok(hosts),
        };
        if is_ssh_remote(&url) {
            hosts.push(ssh_host_name(&url)?);
        } else if let Ok(url) = Url::parse(&url) {
            hosts.extend(url.host_str().map(str::to_owned));
        }
        Ok(hosts)
    }

    pub fn ssh_access(
        &self,
        source: &dyn CredentialSource,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, Error> {
        let ssh = self
            .place
            .ssh
            .as_ref()
            .ok_or_else(|| refused(None, LfsDownloadRefusal::EndpointInvalid))?;
        let repo = crate::caller_config::open(&self.repo_path, self.environment)?;
        let context = SshContext {
            remote_name: self.remote_name.as_deref(),
            cancelled: Some(cancelled),
            ..SshContext::new(&repo, self.environment)
        };
        let operation = if self.push_url.is_some() { UPLOAD } else { DOWNLOAD };
        let command = ssh.command(operation);
        run_over_ssh(&ssh.url, source, context, &command, MAX_ACCESS_BYTES)
    }

    pub fn http_settings(&self, url: &Url, hop: LfsHop) -> Result<HttpSettings, Error> {
        let audience = match hop {
            LfsHop::Redirected => Audience::Nobody,
            LfsHop::Server | LfsHop::Storage if self.is_own(url) => Audience::Own,
            LfsHop::Server | LfsHop::Storage
                if self.may_sign_in() && !self.is_permitted_storage(url) =>
            {
                Audience::Named
            }
            LfsHop::Server | LfsHop::Storage => Audience::Nobody,
        };
        let mut scope = url.clone();
        if let Some(username) = self.address().and_then(LfsAddress::username)
            && audience == Audience::Own
        {
            scope
                .set_username(username)
                .map_err(|()| refused(url.host_str(), LfsDownloadRefusal::EndpointInvalid))?;
        }
        self.http.settings(&scope, hop == LfsHop::Server, audience)
    }
}

fn named_place(
    repo: &Repository,
    repo_path: &str,
    (config, tracked): (&Config, Option<&Config>),
    environment: GitEnvironmentPolicy,
    destination: &LfsDestination<'_>,
) -> Result<(Place, NamedBy), Error> {
    let LfsDestination { remote_name, push_url } = *destination;
    let is_push = push_url.is_some();
    match named_url(config, remote_name, is_push)? {
        Some(url) => {
            let url = rewritten_configured_url(repo_path, environment, &url)?;
            Ok((Place::from_user(&url)?, NamedBy::User))
        }
        None => {
            let remote = match (push_url, remote_name) {
                (Some(url), _) => Some(Place::from_remote(url)),
                (None, Some(name)) => {
                    let url = remote_url(repo, repo_path, name, environment)?;
                    Some(Place::from_remote(&url))
                }
                (None, None) => None,
            };
            let tracked = match tracked {
                Some(tracked) => named_url(tracked, remote_name, is_push)?,
                None => None,
            };
            match tracked {
                Some(url) => {
                    let url = rewritten_configured_url(repo_path, environment, &url)?;
                    Place::named_by_repository(&url, remote.and_then(Result::ok))
                }
                None => {
                    let missing = || refused(None, LfsDownloadRefusal::NoRemote);
                    Ok((remote.ok_or_else(missing)??, NamedBy::Remote))
                }
            }
        }
    }
}

#[derive(Default)]
struct Program {
    path: Option<String>,
    arguments: String,
    only_uploads: bool,
}

#[derive(Default)]
struct Closest {
    closeness: Option<Specificity>,
    value: Option<String>,
}

impl Closest {
    fn offer(&mut self, closeness: Option<Specificity>, value: &str) {
        if closeness >= self.closeness {
            *self = Self { closeness, value: Some(value.to_owned()) };
        }
    }
}

impl Transfers {
    fn read(config: &Config, place: Option<&Place>) -> Result<Self, Error> {
        let address = place.and_then(|place| place.address.as_ref());
        let mut programs: BTreeMap<String, Program> = BTreeMap::new();
        let (mut standalone, mut ssh, mut parallel) =
            (Closest::default(), Closest::default(), Closest::default());
        let mut locks_verify = Closest::default();
        let mut is_basic_only = false;
        let mut entries = config.entries(Some(LFS_ENTRIES)).map_err(failed)?;
        while let Some(entry) = entries.next() {
            let entry = entry.map_err(failed)?;
            let name = entry.name().map_err(failed)?;
            let Some(name) = name.strip_prefix(LFS_PREFIX) else { continue };
            if !entry.has_value() {
                continue;
            }
            let value = entry.value().map_err(failed)?;
            let (pattern, key) = match name.rsplit_once(KEY_SEPARATOR) {
                Some((pattern, key)) => (Some(pattern), key),
                None => (None, name),
            };
            if let Some(agent) = pattern.and_then(|pattern| pattern.strip_prefix(CUSTOM_TRANSFER)) {
                let program = programs.entry(agent.to_owned()).or_default();
                match key {
                    TRANSFER_PATH => program.path = Some(value.to_owned()),
                    TRANSFER_ARGUMENTS => value.clone_into(&mut program.arguments),
                    TRANSFER_DIRECTION => program.only_uploads = value.eq_ignore_ascii_case(UPLOAD),
                    _ => {}
                }
                continue;
            }
            let closeness = match pattern {
                None => None,
                Some(pattern) => {
                    let applies = address.and_then(|address| specificity(pattern, &address.url));
                    let Some(closeness) = applies else { continue };
                    Some(closeness)
                }
            };
            match (key, pattern) {
                (STANDALONE_TRANSFER, _) => standalone.offer(closeness, value),
                (SSH_TRANSFER, _) => ssh.offer(closeness, value),
                (LOCKS_VERIFY, _) => locks_verify.offer(closeness, value),
                (PARALLEL_TRANSFERS, None) => parallel.offer(closeness, value),
                (BASIC_TRANSFERS_ONLY, None) => {
                    is_basic_only = Config::parse_bool(value).map_err(failed)?;
                }
                _ => {}
            }
        }
        let mut agents: Vec<_> = programs
            .into_iter()
            .filter(|(_, program)| !program.only_uploads)
            .filter_map(|(name, program)| {
                let mut script = quoted(OsStr::new(&program.path?));
                script.push(ARGUMENT_SEPARATOR);
                script.push(program.arguments);
                Some(TransferAgent { name, script })
            })
            .collect();
        let standalone = standalone
            .value
            .and_then(|name| agents.iter().find(|agent| agent.name == name).cloned());
        let only_ssh = ssh.value.is_some_and(|value| value.eq_ignore_ascii_case(ONLY_SSH_TRANSFER));
        if only_ssh && standalone.is_none() && place.is_some_and(|place| place.ssh.is_some()) {
            return Err(refused(None, LfsDownloadRefusal::TransferUnsupported));
        }
        if is_basic_only {
            agents.clear();
        }
        let parallel = match parallel.value {
            Some(value) => value
                .trim()
                .parse::<NonZeroU32>()
                .map_err(|_| Error::Validation { reason: PARALLEL_TRANSFERS_INVALID.to_owned() })?
                .get(),
            None => DEFAULT_PARALLEL_TRANSFERS,
        };
        let locks_verify = match locks_verify.value {
            Some(value) => Some(Config::parse_bool(value).map_err(failed)?),
            None => None,
        };
        Ok(Self { agents, standalone, parallel, locks_verify })
    }
}

pub(crate) fn configured_file_addresses(
    repo: &Repository,
    config: &Config,
) -> Result<Vec<String>, Error> {
    let configured = configured_url(config, remote_name(repo, config)?.as_deref())?;
    Ok(configured.into_iter().filter(|url| is_filesystem_url(url)).collect())
}

pub(crate) enum PushAddress {
    User(String),
    Repository,
    Remote,
}

pub(crate) fn push_address(
    config: &Config,
    tracked: Option<&Config>,
    remote_name: Option<&str>,
) -> Result<PushAddress, Error> {
    if let Some(url) = named_url(config, remote_name, true)? {
        return Ok(PushAddress::User(url));
    }
    let named = match tracked {
        Some(tracked) => named_url(tracked, remote_name, true)?.is_some(),
        None => false,
    };
    Ok(if named { PushAddress::Repository } else { PushAddress::Remote })
}

fn named_url(
    config: &Config,
    remote_name: Option<&str>,
    is_push: bool,
) -> Result<Option<String>, Error> {
    if is_push {
        let of_remote = match remote_name {
            Some(name) => {
                let key = format!("remote.{name}.lfspushurl");
                optional_config(config.get_string(&key), OPERATION)?
            }
            None => None,
        };
        let pushed = match of_remote {
            Some(url) => Some(url),
            None => optional_config(config.get_string(LFS_PUSH_URL), OPERATION)?,
        };
        if pushed.is_some() {
            return Ok(pushed);
        }
    }
    configured_url(config, remote_name)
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
    if environment == GitEnvironmentPolicy::HonourCaller || is_ssh_remote(configured) {
        return effective_fetch_url(repo_path, remote_name, environment);
    }
    Ok(configured.to_owned())
}
