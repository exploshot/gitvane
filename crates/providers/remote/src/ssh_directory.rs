use std::collections::HashSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use shared_errors::SshDirectoryError as Error;
use shared_types::remote_connect::{
    is_absolute_remote_path, is_browsable_remote_path, ssh_label, RemoteDirectoryEntry,
    RemoteDirectoryListing, RemoteDirectoryRequest, RemoteEntryKind, HOST_BYTES,
    MAX_REMOTE_DIRECTORY_ENTRIES, MAX_REMOTE_DIRECTORY_PATH_BYTES, MAX_REMOTE_ENTRY_NAME_BYTES,
    REMOTE_HOME_ALIAS, REMOTE_HOME_PREFIX, USER_BYTES,
};
use tokio::process::{Child, Command};

use crate::ssh_capture::{
    self, ReapOutcome, SessionFailure, CONNECT_TIMEOUT_SECONDS, EMPTY_KNOWN_HOSTS,
};
use crate::ssh_invocation::{quote, HARDENED_SSH_ARGUMENTS};

type Result<T> = std::result::Result<T, Error>;

const SCRIPT: &str = include_str!("directory_list.sh");
pub const LISTING_LIMIT: Duration = Duration::from_secs(20);
const READ_CHUNK: usize = 4096;
const STDERR_LIMIT: usize = 8 * 1024;
const SSH_DIRECTORY_NAME: &str = ".ssh";
const KNOWN_HOSTS_FILE_NAME: &str = "known_hosts";
const EXECUTABLE_BITS: u32 = 0o111;
const FIELD_TERMINATOR: u8 = 0;
const HEADER: &[u8] = b"GITVANE_DIR_V1";
const RECORD_ENTRY: &[u8] = b"e";
const RECORD_REPOSITORY: &[u8] = b"g";
const KIND_DIRECTORY: &[u8] = b"d";
const KIND_FILE: &[u8] = b"f";
const KIND_SYMLINK: &[u8] = b"l";
const ENTRY_RECORD_FIELDS: usize = 3;
const REPOSITORY_RECORD_FIELDS: usize = 2;
const FRAMED_PREFIX_FIELDS: usize = 2;
const TERMINATOR_FIELDS: usize = 1;
const SSH_FAILURE_EXIT: i32 = 255;
const REMOTE_EXIT_ARGUMENTS: i32 = 70;
const REMOTE_EXIT_PATH_REFUSED: i32 = 71;
const REMOTE_EXIT_MISSING: i32 = 72;
const REMOTE_EXIT_DENIED: i32 = 73;
const REMOTE_EXIT_INCOMPLETE: i32 = 74;
const REMOTE_EXIT_UNSUPPORTED: i32 = 75;

const ENTRY_RECORD_BYTES: usize =
    RECORD_ENTRY.len() + KIND_DIRECTORY.len() + MAX_REMOTE_ENTRY_NAME_BYTES + ENTRY_RECORD_FIELDS;
const REPOSITORY_RECORD_BYTES: usize =
    RECORD_REPOSITORY.len() + MAX_REMOTE_ENTRY_NAME_BYTES + REPOSITORY_RECORD_FIELDS;
const FRAMED_PREFIX_BYTES: usize =
    HEADER.len() + MAX_REMOTE_DIRECTORY_PATH_BYTES + FRAMED_PREFIX_FIELDS;
const MAX_LISTING_BYTES: usize = FRAMED_PREFIX_BYTES
    + (MAX_REMOTE_DIRECTORY_ENTRIES + 1) * (ENTRY_RECORD_BYTES + REPOSITORY_RECORD_BYTES);

pub struct SshDirectoryConfig {
    pub ssh_binary: PathBuf,
    pub known_hosts: PathBuf,
    pub timeout: Duration,
}

struct Captured {
    status: ExitStatus,
    stdout: Vec<u8>,
    capped: bool,
    stderr: Vec<u8>,
}

pub async fn list_remote_directory(
    config: SshDirectoryConfig,
    request: &RemoteDirectoryRequest,
) -> Result<RemoteDirectoryListing> {
    validate(&config, request)?;
    let mut child =
        command(&config, request)?.spawn().map_err(|source| io("spawn_ssh_directory", source))?;
    let captured = capture(&mut child, config.timeout).await?;
    let refusal = if captured.capped { None } else { failure(captured.status, &captured.stderr) };
    if let Some(error) = refusal {
        return Err(error);
    }
    parse(&captured.stdout, captured.capped, request.path())
}

async fn capture(child: &mut Child, timeout: Duration) -> Result<Captured> {
    let pipes = (child.stdout.take(), child.stderr.take());
    let (Some(stdout), Some(stderr)) = pipes else {
        return Err(reap(child, Error::SupervisorStopped).await);
    };
    let drained = tokio::time::timeout(timeout, async {
        let out = tokio::spawn(async move {
            ssh_capture::read_bounded(stdout, MAX_LISTING_BYTES, READ_CHUNK)
                .await
                .map_err(|source| io("read_directory_stdout", source))
        });
        let err = tokio::spawn(async move {
            ssh_capture::read_bounded(stderr, STDERR_LIMIT, READ_CHUNK)
                .await
                .map_err(|source| io("read_directory_stderr", source))
        });
        let status = child.wait().await.map_err(|source| io("wait_ssh_directory", source))?;
        let (stdout, capped) = out.await.map_err(|_| Error::SupervisorStopped)??;
        let (stderr, _) = err.await.map_err(|_| Error::SupervisorStopped)??;
        Ok::<_, Error>(Captured { status, stdout, capped, stderr })
    })
    .await;
    match drained {
        Ok(Ok(captured)) => Ok(captured),
        Ok(Err(error)) => Err(reap(child, error).await),
        Err(_) => Err(reap(child, Error::Timeout).await),
    }
}

async fn reap(child: &mut Child, primary: Error) -> Error {
    match ssh_capture::reap(child).await {
        ReapOutcome::Killed => primary,
        ReapOutcome::KillFailed(source) => io("kill_ssh_directory", source),
        ReapOutcome::TimedOut => Error::CleanupTimeout,
    }
}

fn failure(status: ExitStatus, stderr: &[u8]) -> Option<Error> {
    match status.code() {
        Some(0) => None,
        Some(SSH_FAILURE_EXIT) => Some(match ssh_capture::classify_session_failure(stderr) {
            SessionFailure::HostKeyUnverified => Error::HostKeyUnverified,
            SessionFailure::AuthenticationFailed => Error::AuthenticationFailed,
            SessionFailure::HostUnreachable => Error::HostUnreachable,
            SessionFailure::SessionFailed => Error::SessionFailed,
        }),
        Some(REMOTE_EXIT_PATH_REFUSED) => Some(Error::PathRefused),
        Some(REMOTE_EXIT_MISSING) => Some(Error::DirectoryMissing),
        Some(REMOTE_EXIT_DENIED) => Some(Error::PermissionDenied),
        Some(REMOTE_EXIT_INCOMPLETE) => Some(Error::ListingIncomplete),
        Some(REMOTE_EXIT_UNSUPPORTED) => Some(Error::UnsupportedHost),
        Some(REMOTE_EXIT_ARGUMENTS) => Some(Error::MalformedOutput),
        Some(_) | None => Some(Error::UnexpectedExit),
    }
}

fn accepted_entry(kind: &[u8], name: &[u8]) -> Option<RemoteDirectoryEntry> {
    let kind = if kind == KIND_DIRECTORY {
        RemoteEntryKind::Directory
    } else if kind == KIND_FILE {
        RemoteEntryKind::File
    } else if kind == KIND_SYMLINK {
        RemoteEntryKind::Symlink
    } else {
        return None;
    };
    let name = std::str::from_utf8(name).ok()?;
    if !RemoteDirectoryEntry::is_valid_name(name) {
        return None;
    }
    Some(RemoteDirectoryEntry { name: name.to_owned(), kind, is_git_repository: false })
}

fn parse(stdout: &[u8], capped: bool, requested: &str) -> Result<RemoteDirectoryListing> {
    let fields: Vec<&[u8]> = stdout.split(|byte| *byte == FIELD_TERMINATOR).collect();
    let tail = fields.len().checked_sub(TERMINATOR_FIELDS).ok_or(Error::MalformedOutput)?;
    if tail < FRAMED_PREFIX_FIELDS {
        return Err(Error::MalformedOutput);
    }
    let (Some(header), Some(path), Some(terminator)) =
        (fields.first(), fields.get(1), fields.get(tail))
    else {
        return Err(Error::MalformedOutput);
    };
    if *header != HEADER || (!capped && !terminator.is_empty()) {
        return Err(Error::MalformedOutput);
    }
    let path = std::str::from_utf8(path).map_err(|_| Error::MalformedOutput)?;
    if !is_absolute_remote_path(path) {
        return Err(Error::MalformedOutput);
    }
    let expanded = requested == REMOTE_HOME_ALIAS || requested.starts_with(REMOTE_HOME_PREFIX);
    if !expanded && requested != path {
        return Err(Error::MalformedOutput);
    }
    let body = fields.get(FRAMED_PREFIX_FIELDS..tail).ok_or(Error::MalformedOutput)?;
    let mut entries: Vec<RemoteDirectoryEntry> = Vec::new();
    let mut repositories: HashSet<String> = HashSet::new();
    let mut truncated = capped;
    let mut index = 0;
    while let Some(tag) = body.get(index) {
        if *tag == RECORD_ENTRY {
            let (Some(kind), Some(name)) = (body.get(index + 1), body.get(index + 2)) else {
                return truncate_or_reject(capped, path, entries, repositories);
            };
            index += ENTRY_RECORD_FIELDS;
            if let Some(entry) = accepted_entry(kind, name) {
                if entries.len() >= MAX_REMOTE_DIRECTORY_ENTRIES {
                    truncated = true;
                    break;
                }
                entries.push(entry);
            }
        } else if *tag == RECORD_REPOSITORY {
            let Some(name) = body.get(index + 1) else {
                return truncate_or_reject(capped, path, entries, repositories);
            };
            index += REPOSITORY_RECORD_FIELDS;
            if let Some(name) = accepted_repository(name) {
                repositories.insert(name);
            }
        } else {
            return Err(Error::MalformedOutput);
        }
    }
    finish(path, entries, repositories, truncated)
}

fn accepted_repository(name: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(name).ok()?;
    if !RemoteDirectoryEntry::is_valid_name(name) {
        return None;
    }
    Some(name.to_owned())
}

fn truncate_or_reject(
    capped: bool,
    path: &str,
    entries: Vec<RemoteDirectoryEntry>,
    repositories: HashSet<String>,
) -> Result<RemoteDirectoryListing> {
    if !capped {
        return Err(Error::MalformedOutput);
    }
    finish(path, entries, repositories, true)
}

fn finish(
    path: &str,
    mut entries: Vec<RemoteDirectoryEntry>,
    repositories: HashSet<String>,
    truncated: bool,
) -> Result<RemoteDirectoryListing> {
    for entry in &mut entries {
        entry.is_git_repository = repositories.contains(&entry.name);
    }
    RemoteDirectoryListing::new(path.to_owned(), entries, truncated)
}

fn command(config: &SshDirectoryConfig, request: &RemoteDirectoryRequest) -> Result<Command> {
    let known_hosts = config.known_hosts.to_str().ok_or_else(|| invalid("known_hosts"))?;
    let mut command = Command::new(&config.ssh_binary);
    command.args(HARDENED_SSH_ARGUMENTS);
    command
        .arg("-o")
        .arg(format!("UserKnownHostsFile={known_hosts}"))
        .arg("-o")
        .arg(format!("ConnectTimeout={CONNECT_TIMEOUT_SECONDS}"))
        .arg("-p")
        .arg(request.port().to_string());
    if let Some(user) = request.user() {
        command.arg("-l").arg(user);
    }
    command
        .arg("--")
        .arg(request.host())
        .arg(format!("sh -c {} sh {}", quote(SCRIPT), quote(request.path())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(command)
}

pub fn user_known_hosts() -> Result<PathBuf> {
    match std::env::var_os("HOME") {
        Some(home) => user_known_hosts_at(Path::new(&home)),
        None => Ok(PathBuf::from(EMPTY_KNOWN_HOSTS)),
    }
}

pub fn user_known_hosts_at(home: &Path) -> Result<PathBuf> {
    if !home.is_absolute() {
        return Ok(PathBuf::from(EMPTY_KNOWN_HOSTS));
    }
    let candidate = home.join(SSH_DIRECTORY_NAME).join(KNOWN_HOSTS_FILE_NAME);
    ssh_capture::trusted_anchor(&candidate).map_err(|refusal| unusable(refusal.reason))?;
    Ok(candidate)
}

fn validate(config: &SshDirectoryConfig, request: &RemoteDirectoryRequest) -> Result<()> {
    if !ssh_label(request.host(), HOST_BYTES) {
        return Err(invalid("host"));
    }
    if request.user().is_some_and(|user| !ssh_label(user, USER_BYTES)) {
        return Err(invalid("user"));
    }
    if request.port() == 0 {
        return Err(invalid("port"));
    }
    if !is_browsable_remote_path(request.path()) {
        return Err(invalid("path"));
    }
    if config.timeout.is_zero() || config.timeout > LISTING_LIMIT {
        return Err(invalid("timeout"));
    }
    ssh_capture::trusted_anchor(&config.known_hosts).map_err(|refusal| unusable(refusal.reason))?;
    if !config.ssh_binary.is_absolute() || !config.ssh_binary.is_file() {
        return Err(invalid("ssh_binary"));
    }
    let metadata =
        config.ssh_binary.metadata().map_err(|source| io("inspect_ssh_binary", source))?;
    if metadata.permissions().mode() & EXECUTABLE_BITS == 0 {
        return Err(invalid("ssh_binary"));
    }
    Ok(())
}

fn invalid(field: &'static str) -> Error {
    Error::InvalidRequest { field }
}
fn unusable(reason: &'static str) -> Error {
    Error::HostTrustUnusable { reason }
}
fn io(operation: &'static str, source: std::io::Error) -> Error {
    Error::Io { operation, source }
}
