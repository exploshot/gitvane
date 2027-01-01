use std::ffi::{CStr, CString, OsStr};
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use git2::{Config, Repository};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};
use shared_errors::Error;

use super::ssh_session::{checked_destination, classify_failure, transport_failed};
use crate::capped_output::read_capped_output;
use crate::credentials::{
    CredentialRequest, IPV6_LITERAL_CLOSE, IPV6_LITERAL_OPEN, PORT_SEPARATOR, RemoteIdentity,
    SCHEME_SEPARATOR, SSH_SCHEME, USERINFO_SEPARATOR, after_userinfo, up_to,
};
use crate::network_timeouts::{NetworkTimeouts, SERVER_TIMEOUT_ENV};

const STDERR_LIMIT: usize = 8192;
const MAX_SSH_CONFIG_BYTES: usize = 64 * 1024;
const SSH: &str = "ssh";
const SSH_CONFIG_QUERY: &str = "-G";
const SSH_CONFIG_FILE_FLAG: &str = "-F";
const SSH_CONFIG_PORT_FLAG: &str = "-p";
const SSH_EMPTY_CONFIG: &str = "/dev/null";
const GIT_SSH_COMMAND: &str = "GIT_SSH_COMMAND";
const GIT_SSH: &str = "GIT_SSH";
const CORE_SSH_COMMAND: &str = "core.sshCommand";
const SSH_NONE: &str = "none";
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const TIMEOUT_CONFIGURATION_INVALID: &str = "SSH command timeout is invalid";
const PASSWD_BUFFER_BYTES: usize = 16384;
const SSH_IDENTITY_UNAVAILABLE: &str =
    "the SSH key set for this host is missing or unreadable; check IdentityFile in your SSH config";
const SSH_CONFIG_UNAVAILABLE: &str = "the SSH configuration could not be read; check ~/.ssh/config";
const SSH_LOCAL_USER_UNAVAILABLE: &str = "local account name could not be resolved";
const TRANSPORT_PROGRAM_MISSING: &str = "the ssh program was not found; install OpenSSH";
const SSH_OUTPUT_LIMIT: &str = "SSH command output exceeded the limit";
const SSH_COMMAND_TIMEOUT: &str = "SSH transport command timed out";
const SSH_ACCEPTED_KEYS: [&str; 2] = ["pubkeyacceptedalgorithms", "pubkeyacceptedkeytypes"];
const SSH_PROXY_KEYS: [&str; 2] = ["proxyjump", "proxycommand"];
const ROUTE_SEPARATOR: &str = "; ";
const SSH_BATCH_MODE_KEY: &str = "batchmode ";
const SSH_BATCH_MODE_ENABLED: &str = "yes";
const SSH_SECURITY_KEY_PREFIX: &str = "sk-";
const SSH_SECURITY_PROVIDER_KEY: &str = "securitykeyprovider ";
const SSH_DISABLE_SECURITY_PROVIDER: &str = " -o SecurityKeyProvider=none";
const SSH_IDENTITY_KEY: &str = "identityfile ";
const SSH_IDENTITY_AGENT_KEY: &str = "identityagent ";
const INTERACTIVE_AGENT_MARKERS: [&str; 5] =
    ["1password", "secretive", "gpg-agent", "bitwarden", "yubikey-agent"];
const SSH_AGENT_SOCKET_UNREADABLE: &str = "SSH agent socket could not be resolved";
const SSH_AGENT_VARIABLE: &str = "SSH_AUTH_SOCK";
const SSH_HOSTNAME_KEY: &str = "hostname ";
const SSH_USER_KEY: &str = "user ";
const SSH_PORT_KEY: &str = "port ";
const SSH_IDENTITY_EXPANSION_PREFIX: &str = "${";
const SSH_TOKEN_MARKER: char = '%';
const SSH_TOKEN_HOST: char = 'h';
const SSH_TOKEN_ORIGINAL_HOST: char = 'n';
const SSH_TOKEN_REMOTE_USER: char = 'r';
const SSH_TOKEN_PORT: char = 'p';
const SSH_TOKEN_HOME: char = 'd';
const SSH_HOME_PREFIX: &str = "~/";
const SSH_USER_HOME_PREFIX: char = '~';
const PATH_SEPARATOR: char = '/';

pub(super) fn prepare(repo: &Repository, config: &Config, url: &str) -> Result<(), Error> {
    let core_command = match config.get_string(CORE_SSH_COMMAND) {
        Ok(command) => Some(command),
        Err(error) if error.code() == git2::ErrorCode::NotFound => None,
        Err(_) => return Err(config_unavailable()),
    };
    if std::env::var_os(GIT_SSH_COMMAND).is_some()
        || std::env::var_os(GIT_SSH).is_some()
        || core_command.is_some()
    {
        return Ok(());
    }
    let destination = checked_destination(url)?;
    let original_host = after_userinfo(&destination);
    let configured = ssh_config(&mut shared_types::child_environment::command(SSH), url)?;
    let defaults = ssh_config(
        shared_types::child_environment::command(SSH)
            .args([SSH_CONFIG_FILE_FLAG, SSH_EMPTY_CONFIG]),
        url,
    )?;
    let configured_identities = configured.identities();
    let default_identities = defaults.identities();
    if configured_identities == default_identities {
        return Ok(());
    }
    let custom: Vec<_> =
        configured_identities.iter().filter(|path| !default_identities.contains(path)).collect();
    let selected = if custom.is_empty() { configured_identities.iter().collect() } else { custom };
    let repository_directory = repository_directory(repo)?;
    for path in selected {
        let Some(path) = expand_identity(path, &configured, original_host, repository_directory)?
        else {
            return Ok(());
        };
        if identity_usable(&path)? {
            return Ok(());
        }
    }
    if agent_available() {
        return Ok(());
    }
    Err(Error::RemoteTransport { reason: SSH_IDENTITY_UNAVAILABLE })
}

pub(super) fn offered_keys(
    config: &SshConfig,
    url: &str,
    repository_directory: &Path,
) -> Result<Vec<String>, Error> {
    let destination = checked_destination(url)?;
    let original_host = after_userinfo(&destination);
    let mut names = Vec::new();
    for identity in config.identities() {
        let Some(path) = expand_identity(identity, config, original_host, repository_directory)?
        else {
            continue;
        };
        if let Some(name) = path.file_name()
            && identity_usable(&path)?
        {
            names.push(name.to_string_lossy().escape_debug().to_string());
        }
    }
    Ok(names)
}

pub(super) fn agent_available() -> bool {
    std::env::var_os(SSH_AGENT_VARIABLE).is_some_and(|socket| !socket.is_empty())
}

fn identity_usable(path: &Path) -> Result<bool, Error> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if identity_skipped(&error) => return Ok(false),
        Err(_) => return Err(Error::RemoteTransport { reason: SSH_IDENTITY_UNAVAILABLE }),
    };
    if !metadata.is_file() {
        return Ok(false);
    }
    match File::open(path) {
        Ok(_) => Ok(true),
        Err(error) if identity_skipped(&error) => Ok(false),
        Err(_) => Err(Error::RemoteTransport { reason: SSH_IDENTITY_UNAVAILABLE }),
    }
}

fn identity_skipped(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied)
        || error.raw_os_error() == Some(libc::ENOTDIR)
}

pub fn ssh_login_user(request: &CredentialRequest) -> Result<String, Error> {
    if let Some(user) = request.username_from_url() {
        return Ok(user.to_owned());
    }
    match ssh_config(&mut shared_types::child_environment::command(SSH), request.url()) {
        Ok(config) => Ok(config.value(SSH_USER_KEY)?.to_owned()),
        Err(Error::RemoteTransport { reason: TRANSPORT_PROGRAM_MISSING }) => current_account_name(),
        Err(error) => Err(error),
    }
}

pub(crate) fn ssh_host_name(url: &str) -> Result<String, Error> {
    match ssh_config(&mut shared_types::child_environment::command(SSH), url) {
        Ok(config) => Ok(config.value(SSH_HOSTNAME_KEY)?.to_owned()),
        Err(Error::RemoteTransport { reason: TRANSPORT_PROGRAM_MISSING }) => {
            Ok(RemoteIdentity::of_ssh_remote(url)?.host().to_owned())
        }
        Err(error) => Err(error),
    }
}

pub(super) struct SshConfig(String);

impl SshConfig {
    fn value(&self, key: &str) -> Result<&str, Error> {
        self.0.lines().find_map(|line| line.strip_prefix(key)).ok_or_else(config_unavailable)
    }

    fn identities(&self) -> Vec<&str> {
        self.0
            .lines()
            .filter_map(|line| line.strip_prefix(SSH_IDENTITY_KEY))
            .filter(|path| *path != SSH_NONE)
            .collect()
    }

    fn accepted_algorithms(&self) -> Result<(&str, &str), Error> {
        self.0
            .lines()
            .filter_map(|line| line.split_once(' '))
            .find(|(key, _)| SSH_ACCEPTED_KEYS.contains(key))
            .ok_or_else(config_unavailable)
    }

    pub(super) fn route(&self) -> Option<String> {
        let lines: Vec<&str> = self
            .0
            .lines()
            .filter(|line| {
                line.split_once(' ')
                    .is_some_and(|(key, value)| SSH_PROXY_KEYS.contains(&key) && value != SSH_NONE)
            })
            .collect();
        (!lines.is_empty()).then(|| lines.join(ROUTE_SEPARATOR))
    }

    pub(super) fn may_ask(&self) -> Result<bool, Error> {
        let (_, algorithms) = self.accepted_algorithms()?;
        let batch_mode = self.0.lines().find_map(|line| line.strip_prefix(SSH_BATCH_MODE_KEY));
        Ok(batch_mode != Some(SSH_BATCH_MODE_ENABLED)
            || algorithms
                .split(',')
                .any(|algorithm| algorithm.starts_with(SSH_SECURITY_KEY_PREFIX)))
    }

    pub(super) fn unattended_options(
        &self,
        url: &str,
        directory: &Path,
    ) -> Result<Option<(String, Option<String>)>, Error> {
        let destination = checked_destination(url)?;
        let original_host = after_userinfo(&destination);
        let socket = match self.0.lines().find_map(|line| line.strip_prefix(SSH_IDENTITY_AGENT_KEY))
        {
            Some(SSH_NONE) => None,
            Some(SSH_AGENT_VARIABLE) | None => {
                std::env::var_os(SSH_AGENT_VARIABLE).map(PathBuf::from)
            }
            Some(path) => {
                let Some(socket) = expand_identity(path, self, original_host, directory)? else {
                    return Ok(None);
                };
                Some(socket)
            }
        };
        let agent = match socket {
            Some(socket) if asking_agent(&socket)? => Some(socket.display().to_string()),
            _ => None,
        };
        let (key, algorithms) = self.accepted_algorithms()?;
        let algorithms = algorithms
            .split(',')
            .filter(|algorithm| !algorithm.starts_with(SSH_SECURITY_KEY_PREFIX))
            .collect::<Vec<_>>()
            .join(",");
        if algorithms.is_empty() {
            return Err(config_unavailable());
        }
        let mut options = format!(" -o '{key}={}'", algorithms.replace('\'', "'\\''"));
        if self.0.lines().any(|line| line.starts_with(SSH_SECURITY_PROVIDER_KEY)) {
            options.push_str(SSH_DISABLE_SECURITY_PROVIDER);
        }
        Ok(Some((options, agent)))
    }
}

fn asking_agent(socket: &Path) -> Result<bool, Error> {
    if named_interactive_agent(socket) {
        return Ok(true);
    }
    match std::fs::canonicalize(socket) {
        Ok(resolved) => Ok(named_interactive_agent(&resolved)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::Git {
            operation: SSH,
            detail: format!("{SSH_AGENT_SOCKET_UNREADABLE}: {error}"),
        }),
    }
}

fn named_interactive_agent(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    INTERACTIVE_AGENT_MARKERS.iter().any(|marker| lower.contains(marker))
}

pub(super) fn ssh_config(command: &mut Command, url: &str) -> Result<SshConfig, Error> {
    RemoteIdentity::of_ssh_remote(url)?;
    if let (_, Some(port)) = ssh_url_options(url) {
        command.arg(SSH_CONFIG_PORT_FLAG).arg(port);
    }
    command.arg(SSH_CONFIG_QUERY).arg(checked_destination(url)?);
    let stdout = query(command)?;
    let config = SshConfig(String::from_utf8(stdout).map_err(|_| config_unavailable())?);
    for key in [SSH_HOSTNAME_KEY, SSH_USER_KEY, SSH_PORT_KEY] {
        config.value(key)?;
    }
    Ok(config)
}

fn config_unavailable() -> Error {
    Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE }
}

fn expand_identity(
    path: &str,
    config: &SshConfig,
    original_host: &str,
    repository_directory: &Path,
) -> Result<Option<PathBuf>, Error> {
    if path.contains(SSH_IDENTITY_EXPANSION_PREFIX) {
        return Ok(None);
    }
    let home = current_user_home()?;
    let mut expanded = String::new();
    let mut chars = path.chars();
    while let Some(character) = chars.next() {
        if character != SSH_TOKEN_MARKER {
            expanded.push(character);
            continue;
        }
        let token = chars.next().ok_or_else(config_unavailable)?;
        match token {
            SSH_TOKEN_MARKER => expanded.push(SSH_TOKEN_MARKER),
            SSH_TOKEN_HOST => expanded.push_str(config.value(SSH_HOSTNAME_KEY)?),
            SSH_TOKEN_ORIGINAL_HOST => expanded.push_str(original_host),
            SSH_TOKEN_REMOTE_USER => expanded.push_str(config.value(SSH_USER_KEY)?),
            SSH_TOKEN_PORT => expanded.push_str(config.value(SSH_PORT_KEY)?),
            SSH_TOKEN_HOME => expanded.push_str(&home.to_string_lossy()),
            _ => return Ok(None),
        }
    }
    if let Some(rest) = expanded.strip_prefix(SSH_HOME_PREFIX) {
        return Ok(Some(home.join(rest)));
    }
    if let Some((user, rest)) = expanded
        .strip_prefix(SSH_USER_HOME_PREFIX)
        .and_then(|value| value.split_once(PATH_SEPARATOR))
    {
        return Ok(Some(user_home(user)?.join(rest)));
    }
    let expanded = PathBuf::from(expanded);
    if expanded.is_absolute() {
        return Ok(Some(expanded));
    }
    Ok(Some(repository_directory.join(expanded)))
}

pub(super) fn repository_directory(repo: &Repository) -> Result<&Path, Error> {
    if repo.is_bare() {
        return Ok(repo.path());
    }
    repo.workdir().ok_or_else(transport_failed)
}

fn current_user_home() -> Result<PathBuf, Error> {
    current_account(account_home)
}

fn current_account_name() -> Result<String, Error> {
    current_account(account_name)
}

fn current_account<T>(
    read: impl FnOnce(libc::c_int, *mut libc::passwd) -> Result<T, Error>,
) -> Result<T, Error> {
    let uid = unsafe { libc::getuid() };
    let mut account = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buffer = vec![0_u8; PASSWD_BUFFER_BYTES];
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            account.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    read(status, result)
}

fn user_home(user: &str) -> Result<PathBuf, Error> {
    let name = CString::new(user).map_err(|_| config_unavailable())?;
    let mut account = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buffer = vec![0_u8; PASSWD_BUFFER_BYTES];
    let status = unsafe {
        libc::getpwnam_r(
            name.as_ptr(),
            account.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    account_home(status, result)
}

fn account_home(status: libc::c_int, account: *mut libc::passwd) -> Result<PathBuf, Error> {
    if status != 0 || account.is_null() {
        return Err(config_unavailable());
    }
    let directory_pointer = unsafe { (*account).pw_dir };
    if directory_pointer.is_null() {
        return Err(config_unavailable());
    }
    let directory = unsafe { CStr::from_ptr(directory_pointer) };
    Ok(PathBuf::from(OsStr::from_bytes(directory.to_bytes())))
}

fn account_name(status: libc::c_int, account: *mut libc::passwd) -> Result<String, Error> {
    let unavailable = || Error::RemoteTransport { reason: SSH_LOCAL_USER_UNAVAILABLE };
    if status != 0 || account.is_null() {
        return Err(unavailable());
    }
    let name_pointer = unsafe { (*account).pw_name };
    if name_pointer.is_null() {
        return Err(unavailable());
    }
    let name = unsafe { CStr::from_ptr(name_pointer) }.to_str().map_err(|_| unavailable())?;
    if name.is_empty() {
        return Err(unavailable());
    }
    Ok(name.to_owned())
}

pub(super) fn ssh_url_options(url: &str) -> (Option<&str>, Option<&str>) {
    if let Some(authority) =
        url.strip_prefix(SSH_SCHEME).and_then(|remainder| remainder.strip_prefix(SCHEME_SEPARATOR))
    {
        let authority = up_to(authority, PATH_SEPARATOR);
        let (user, host_port) = match authority.rsplit_once(USERINFO_SEPARATOR) {
            Some((user, host_port)) => (Some(user), host_port),
            None => (None, authority),
        };
        return (user, host_and_port(host_port).1);
    }
    (up_to(url, PORT_SEPARATOR).rsplit_once(USERINFO_SEPARATOR).map(|(user, _)| user), None)
}

pub(super) fn host_and_port(authority: &str) -> (&str, Option<&str>) {
    let bracketed = authority
        .strip_prefix(IPV6_LITERAL_OPEN)
        .and_then(|address| address.split_once(IPV6_LITERAL_CLOSE));
    match (bracketed, authority.rsplit_once(PORT_SEPARATOR)) {
        (Some((host, port)), _) => (host, port.strip_prefix(PORT_SEPARATOR)),
        (None, Some((host, port))) => (host, Some(port)),
        (None, None) => (authority, None),
    }
}

fn query(command: &mut Command) -> Result<Vec<u8>, Error> {
    unsafe {
        command.pre_exec(|| rustix::process::setsid().map(|_| ()).map_err(std::io::Error::from));
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => {
                Error::RemoteTransport { reason: TRANSPORT_PROGRAM_MISSING }
            }
            _ => transport_failed(),
        })?;
    let stdout = child.stdout.take().ok_or_else(transport_failed)?;
    let stderr = child.stderr.take().ok_or_else(transport_failed)?;
    let stdout = std::thread::spawn(move || read_capped_output(stdout, MAX_SSH_CONFIG_BYTES));
    let stderr = std::thread::spawn(move || read_capped_output(stderr, STDERR_LIMIT));
    let timeout = command_timeout()?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|_| transport_failed())? {
            break Ok(status);
        }
        if started.elapsed() >= timeout {
            break Err(Error::RemoteTransport { reason: SSH_COMMAND_TIMEOUT });
        }
        std::thread::sleep(POLL_INTERVAL);
    };
    if status.is_err() {
        let pid =
            i32::try_from(child.id()).ok().and_then(Pid::from_raw).ok_or_else(transport_failed)?;
        match kill_process_group(pid, Signal::KILL) {
            Ok(()) | Err(Errno::SRCH) => {}
            Err(_) => return Err(transport_failed()),
        }
        child.wait().map_err(|_| transport_failed())?;
    }
    let (stdout, truncated) =
        stdout.join().map_err(|_| transport_failed())?.map_err(|_| transport_failed())?;
    let (stderr, _) =
        stderr.join().map_err(|_| transport_failed())?.map_err(|_| transport_failed())?;
    let status = status?;
    if !status.success() {
        return Err(classify_failure(SSH, &stderr));
    }
    if truncated {
        return Err(Error::RemoteTransport { reason: SSH_OUTPUT_LIMIT });
    }
    Ok(stdout)
}

pub(super) fn command_timeout() -> Result<Duration, Error> {
    let configured = std::env::var_os(SERVER_TIMEOUT_ENV)
        .map(|value| {
            value
                .into_string()
                .map_err(|_| Error::Validation { reason: TIMEOUT_CONFIGURATION_INVALID.to_owned() })
        })
        .transpose()?;
    let milliseconds =
        NetworkTimeouts::from_overrides(None, configured.as_deref())?.server_milliseconds;
    let milliseconds = u64::try_from(milliseconds)
        .map_err(|_| Error::Validation { reason: TIMEOUT_CONFIGURATION_INVALID.to_owned() })?;
    Ok(Duration::from_millis(milliseconds))
}
