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

use super::ssh_session::{classify_failure, transport_failed};
use crate::capped_output::read_capped_output;
use crate::credentials::{
    CredentialRequest, PORT_SEPARATOR, RemoteIdentity, SCHEME_SEPARATOR, SSH_SCHEME,
    USERINFO_SEPARATOR, up_to,
};
use crate::network_timeouts::{NetworkTimeouts, SERVER_TIMEOUT_ENV};

const STDERR_LIMIT: usize = 8192;
const MAX_SSH_CONFIG_BYTES: usize = 64 * 1024;
const SSH: &str = "ssh";
const SSH_CONFIG_QUERY: &str = "-G";
const SSH_CONFIG_FILE_FLAG: &str = "-F";
const SSH_CONFIG_USER_FLAG: &str = "-l";
const SSH_CONFIG_PORT_FLAG: &str = "-p";
const SSH_EMPTY_CONFIG: &str = "/dev/null";
const GIT_SSH_COMMAND: &str = "GIT_SSH_COMMAND";
const GIT_SSH: &str = "GIT_SSH";
const CORE_SSH_COMMAND: &str = "core.sshCommand";
const IDENTITY_NONE: &str = "none";
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const TIMEOUT_CONFIGURATION_INVALID: &str = "SSH command timeout is invalid";
const PASSWD_BUFFER_BYTES: usize = 16384;
const SSH_IDENTITY_UNAVAILABLE: &str = "configured SSH identity is missing or unreadable";
const SSH_CONFIG_UNAVAILABLE: &str = "SSH configuration could not be resolved";
const SSH_LOCAL_USER_UNAVAILABLE: &str = "local account name could not be resolved";
const TRANSPORT_PROGRAM_MISSING: &str = "SSH transport program was not found";
const SSH_OUTPUT_LIMIT: &str = "SSH command output exceeded the limit";
const SSH_COMMAND_TIMEOUT: &str = "SSH transport command timed out";
const SSH_IDENTITY_KEY: &str = "identityfile ";
const SSH_IDENTITY_AGENT_KEY: &str = "identityagent ";
const IDENTITY_AGENT_NONE: &str = "none";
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
const ROOT_DIRECTORY: &str = "/";

pub(super) fn prepare(repo: &Repository, config: &Config, url: &str) -> Result<(), Error> {
    let core_command = match config.get_string(CORE_SSH_COMMAND) {
        Ok(command) => Some(command),
        Err(error) if error.code() == git2::ErrorCode::NotFound => None,
        Err(_) => return Err(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE }),
    };
    if std::env::var_os(GIT_SSH_COMMAND).is_some()
        || std::env::var_os(GIT_SSH).is_some()
        || core_command.is_some()
    {
        return Ok(());
    }
    let identity = RemoteIdentity::parse(url)?;
    let (user, port) = ssh_url_options(url);
    let configured = ssh_config(identity.host(), user, port, None)?;
    let defaults = ssh_config(identity.host(), user, port, Some(Path::new(SSH_EMPTY_CONFIG)))?;
    if configured.identities == defaults.identities {
        return Ok(());
    }
    let custom: Vec<_> =
        configured.identities.iter().filter(|path| !defaults.identities.contains(path)).collect();
    let selected = if custom.is_empty() { configured.identities.iter().collect() } else { custom };
    let repository_directory = repository_directory(repo)?;
    for path in selected {
        let Some(path) = expand_identity(path, &configured, identity.host(), repository_directory)?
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

fn agent_available() -> bool {
    std::env::var_os(SSH_AGENT_VARIABLE).is_some_and(|socket| !socket.is_empty())
}

pub fn ssh_login_user(request: &CredentialRequest) -> Result<String, Error> {
    if let Some(user) = request.username_from_url() {
        return Ok(user.to_owned());
    }
    let (_, port) = ssh_url_options(request.url());
    match ssh_config(request.remote().host(), None, port, None) {
        Ok(config) => Ok(config.user),
        Err(Error::RemoteTransport { reason: TRANSPORT_PROGRAM_MISSING }) => current_account_name(),
        Err(error) => Err(error),
    }
}

struct SshConfig {
    identities: Vec<String>,
    identity_agent: Option<String>,
    hostname: String,
    user: String,
    port: String,
}

pub fn uses_interactive_agent(url: &str) -> Result<bool, Error> {
    let identity = RemoteIdentity::parse(url)?;
    let (user, port) = ssh_url_options(url);
    let config = ssh_config(identity.host(), user, port, None)?;
    let socket = match config.identity_agent.as_deref() {
        Some(IDENTITY_AGENT_NONE) => return Ok(false),
        Some(SSH_AGENT_VARIABLE) | None => match std::env::var_os(SSH_AGENT_VARIABLE) {
            Some(socket) => PathBuf::from(socket),
            None => return Ok(false),
        },
        Some(path) => {
            match expand_identity(path, &config, identity.host(), Path::new(ROOT_DIRECTORY))? {
                Some(expanded) => expanded,
                None => PathBuf::from(path),
            }
        }
    };
    if named_interactive_agent(&socket) {
        return Ok(true);
    }
    match std::fs::canonicalize(&socket) {
        Ok(resolved) => Ok(named_interactive_agent(&resolved)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Error::RemoteTransport { reason: SSH_AGENT_SOCKET_UNREADABLE }),
    }
}

fn named_interactive_agent(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    INTERACTIVE_AGENT_MARKERS.iter().any(|marker| lower.contains(marker))
}

fn ssh_config(
    host: &str,
    user: Option<&str>,
    port: Option<&str>,
    config: Option<&Path>,
) -> Result<SshConfig, Error> {
    let mut command = Command::new(SSH);
    if let Some(path) = config {
        command.arg(SSH_CONFIG_FILE_FLAG).arg(path);
    }
    if let Some(user) = user {
        command.arg(SSH_CONFIG_USER_FLAG).arg(user);
    }
    if let Some(port) = port {
        command.arg(SSH_CONFIG_PORT_FLAG).arg(port);
    }
    command.arg(SSH_CONFIG_QUERY).arg(host);
    let stdout = query(&mut command)?;
    let text = std::str::from_utf8(&stdout)
        .map_err(|_| Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })?;
    let identities = text
        .lines()
        .filter_map(|line| line.strip_prefix(SSH_IDENTITY_KEY))
        .filter(|path| *path != IDENTITY_NONE)
        .map(str::to_owned)
        .collect();
    let value = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key))
            .map(str::to_owned)
            .ok_or(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })
    };
    let identity_agent =
        text.lines().find_map(|line| line.strip_prefix(SSH_IDENTITY_AGENT_KEY)).map(str::to_owned);
    Ok(SshConfig {
        identities,
        identity_agent,
        hostname: value(SSH_HOSTNAME_KEY)?,
        user: value(SSH_USER_KEY)?,
        port: value(SSH_PORT_KEY)?,
    })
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
        let token =
            chars.next().ok_or(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })?;
        match token {
            SSH_TOKEN_MARKER => expanded.push(SSH_TOKEN_MARKER),
            SSH_TOKEN_HOST => expanded.push_str(&config.hostname),
            SSH_TOKEN_ORIGINAL_HOST => expanded.push_str(original_host),
            SSH_TOKEN_REMOTE_USER => expanded.push_str(&config.user),
            SSH_TOKEN_PORT => expanded.push_str(&config.port),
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
    let name = CString::new(user)
        .map_err(|_| Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE })?;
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
        return Err(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE });
    }
    let directory_pointer = unsafe { (*account).pw_dir };
    if directory_pointer.is_null() {
        return Err(Error::RemoteTransport { reason: SSH_CONFIG_UNAVAILABLE });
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
        return (user, host_port.rsplit_once(PORT_SEPARATOR).map(|(_, port)| port));
    }
    (up_to(url, PORT_SEPARATOR).split_once(USERINFO_SEPARATOR).map(|(user, _)| user), None)
}

fn query(command: &mut Command) -> Result<Vec<u8>, Error> {
    let mut child = command
        .process_group(0)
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
