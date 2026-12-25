use std::ffi::{CStr, CString, OsString};
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStderr, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use crate::GitEnvironmentPolicy;
use crate::credentials::{RemoteIntent, RepositoryCredentials};
use crate::git_environment::spawn_error;
use crate::remotes::{RemoteSession, SshContext, fetch_url, is_filesystem_url};
use crate::repository::git_err;
use git2::build::{CheckoutBuilder, RepoBuilder};
use git2::{ErrorCode, FetchOptions, Remote, RemoteRedirect, Repository};
use rustix::fs::{
    AtFlags, Dir, Mode, OFlags, fchmod, fstat, mkdirat, open, openat, statat, unlinkat,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use rustix::fs::{RenameFlags, renameat_with};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, geteuid, kill_process};
use shared_errors::{Error, RemoteCloneRefusal, Result, TransportCause};
use shared_types::remote_clone::{
    CloneCheckoutFailure, CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination,
    CloneFailure, CloneProgressUpdate, CloneStage, CloneUrl,
};
use shared_types::remote_protocol::{MAX_DETAIL_CHARACTERS, ProtocolText};
use shared_types::text_safety::is_bidi_control;

pub const GIT_PROGRAM: &str = "git";

const STAGE_LABELS: [(&str, CloneStage); 8] = [
    ("enumerating objects", CloneStage::Counting),
    ("counting objects", CloneStage::Counting),
    ("compressing objects", CloneStage::Compressing),
    ("receiving objects", CloneStage::Receiving),
    ("resolving deltas", CloneStage::Resolving),
    ("updating files", CloneStage::CheckingOut),
    ("checking out files", CloneStage::CheckingOut),
    ("filtering content", CloneStage::CheckingOut),
];

const PROGRESS_FLAG: &str = "--progress";
const LOCAL_TRANSFER_ARGUMENTS: [&str; 3] = ["clone", "--no-checkout", PROGRESS_FLAG];
const SHALLOW_TRANSFER_ARGUMENTS: [&str; 2] = ["--depth", "1"];
const CHECKOUT_ARGUMENTS: [&str; 6] =
    ["--git-dir=.git", "--work-tree=.", "checkout", "--force", PROGRESS_FLAG, "HEAD"];
const SHALLOW_TRANSFER_DEPTH: i32 = 1;
const ARGUMENT_TERMINATOR: &str = "--";

const PATH_VARIABLE: &str = "PATH";
const HOME_VARIABLE: &str = "HOME";
const SSH_AUTH_SOCK_VARIABLE: &str = "SSH_AUTH_SOCK";
const GIT_TERMINAL_PROMPT_VARIABLE: &str = "GIT_TERMINAL_PROMPT";
const GIT_TERMINAL_PROMPT_VALUE: &str = "0";
const GIT_ASKPASS_VARIABLE: &str = "GIT_ASKPASS";
const SSH_ASKPASS_VARIABLE: &str = "SSH_ASKPASS";
const ASKPASS_DISABLED: &str = "";
const LOCALE_VARIABLE: &str = "LC_ALL";
const LOCALE_VALUE: &str = "C";

const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(250);
const READER_POLL_INTERVAL: Duration = Duration::from_millis(20);
const CANCEL_GRACE: Duration = Duration::from_millis(2000);
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(25);
// A grandchild (e.g. an ssh ControlMaster) can inherit and hold the piped
// stderr fd past the child's own exit.
const STDERR_DRAIN_GRACE: Duration = Duration::from_millis(2000);

const MAX_RECORD_BYTES: usize = 4096;
const STDERR_EXCERPT_BYTES: usize = 8192;
const READ_CHUNK_BYTES: usize = 4096;
const MAX_REMOVAL_DEPTH: usize = 64;
const STARTING_UNITS: u32 = 0;
const STAGING_RANDOM_BYTES: usize = 16;
const STAGING_CREATE_ATTEMPTS: usize = 16;
const STAGING_PREFIX: &str = ".gitvane-clone-";

const READER_THREAD_NAME: &str = "gitvane-clone-progress";
const CLONE_OPERATION: &str = "remote_clone";
const CLEANUP_OPERATION: &str = "remote_clone_cleanup";
const MISSING_ENVIRONMENT_DETAIL: &str =
    "the daemon environment provides neither PATH nor HOME for host credentials";
const CANCELLED_DETAIL: &str = "the clone was cancelled";
const MISSING_PIPE_DETAIL: &str = "the clone child exposed no stderr pipe";
const REMOVAL_DEPTH_DETAIL: &str = "the partial clone destination is nested beyond the sweep limit";

const REMOTE_PREFIX: &str = "remote: ";
const LABEL_SEPARATOR: char = ':';
const GROUP_OPEN: char = '(';
const GROUP_CLOSE: char = ')';
const UNIT_SEPARATOR: char = '/';
const STAGE_DONE_MARKER: &str = ", done";
const CARRIAGE_RETURN: char = '\r';
const LINE_FEED: char = '\n';

const CURRENT_DIRECTORY: &[u8] = b".";
const PARENT_DIRECTORY: &[u8] = b"..";
const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const STAGING_MODE: Mode = Mode::RWXU;
const STAGING_INVALID_DETAIL: &str = "the private clone staging directory is invalid";
const STAGING_EXHAUSTED_DETAIL: &str = "private clone staging directory creation exhausted";

const DETAIL_SEPARATOR: &str = " ";
const SCHEME_SEPARATOR: &str = "://";
const PATH_SEPARATOR: char = '/';
const USERINFO_SEPARATOR: char = '@';
const REDACTED_USERINFO: &str = "***";

fn refusal(reason: RemoteCloneRefusal) -> Error {
    Error::RemoteClone { reason }
}

fn invalid_destination() -> Error {
    refusal(RemoteCloneRefusal::InvalidDestination)
}

fn spawn_refusal(detail: impl Into<String>) -> Error {
    Error::Git { operation: CLONE_OPERATION, detail: detail.into() }
}

fn cleanup_refusal(detail: impl Into<String>) -> Error {
    Error::Git { operation: CLEANUP_OPERATION, detail: detail.into() }
}

fn cleanup_errno(error: Errno) -> Error {
    cleanup_refusal(error.to_string())
}

#[derive(Debug, Clone, Default)]
pub struct CloneCancelHandle(Arc<AtomicBool>);

impl CloneCancelHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

pub struct CloneProcess {
    url: CloneUrl,
    destination: CloneDestination,
    credential_mode: CloneCredentialMode,
    depth_mode: CloneDepthMode,
    credentials: Arc<dyn RepositoryCredentials>,
    cancel: CloneCancelHandle,
}

impl CloneProcess {
    pub fn new(
        url: CloneUrl,
        destination: CloneDestination,
        credential_mode: CloneCredentialMode,
        depth_mode: CloneDepthMode,
        credentials: Arc<dyn RepositoryCredentials>,
    ) -> Self {
        let cancel = CloneCancelHandle::new();
        Self { url, destination, credential_mode, depth_mode, credentials, cancel }
    }

    pub fn cancel_handle(&self) -> CloneCancelHandle {
        self.cancel.clone()
    }

    pub fn run(self, mut on_progress: impl FnMut(CloneProgressUpdate)) -> Result<CloneCompletion> {
        self.run_inner(&mut on_progress, |_, _| Ok(()))
    }

    pub fn run_with_parent_guard<G>(
        self,
        mut on_progress: impl FnMut(CloneProgressUpdate),
        guard: impl FnOnce(&CloneDestination, &OwnedFd) -> Result<G>,
    ) -> Result<CloneCompletion> {
        self.run_inner(&mut on_progress, guard)
    }

    fn run_inner<G>(
        self,
        on_progress: &mut impl FnMut(CloneProgressUpdate),
        guard: impl FnOnce(&CloneDestination, &OwnedFd) -> Result<G>,
    ) -> Result<CloneCompletion> {
        supported_credential_mode(self.credential_mode)?;
        let parent = open_destination_parent(&self.destination)?;
        let segment = destination_segment(&self.destination)?;
        let parent_guard = guard(&self.destination, &parent)?;
        match statat(&parent, &segment, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => {}
            Ok(_) => return Err(invalid_destination()),
            Err(error) => return Err(spawn_refusal(error.to_string())),
        }
        let environment = scrubbed_environment()?;
        let (staging_name, staging) = create_staging_directory(&parent)?;
        drop(parent_guard);
        on_progress(CloneProgressUpdate {
            stage: CloneStage::Starting,
            completed_units: STARTING_UNITS,
            total_units: None,
        });
        let transferred =
            self.transfer(&parent, &staging_name, &staging, &environment, on_progress);
        let head_oid = match transferred {
            Ok(head_oid) => head_oid,
            Err(error) => {
                let removed = remove_staging_directory(&parent, &staging_name, &staging);
                if self.cancel.is_cancelled() {
                    return removed.map(|()| CloneCompletion::Cancelled);
                }
                let failure = transfer_failure(&error);
                let mut detail = failure_reason(error);
                if let Err(fault) = removed {
                    push_detail(&mut detail, &fault.to_string());
                }
                return Ok(CloneCompletion::Failed { failure, detail: failure_detail(&detail) });
            }
        };
        let checked_out = match &head_oid {
            Some(_) => {
                run_git(&CHECKOUT_ARGUMENTS, &staging, &environment, &self.cancel, on_progress)
            }
            None => Ok(()),
        };
        let checkout_failure = match checked_out {
            Ok(()) => None,
            Err(_) if self.cancel.is_cancelled() => {
                return remove_staging_directory(&parent, &staging_name, &staging)
                    .map(|()| CloneCompletion::Cancelled);
            }
            Err(error) => {
                Some(CloneCheckoutFailure { detail: failure_detail(&failure_reason(error)) })
            }
        };
        if let Err(error) = promote_staging(&parent, &staging_name, &segment) {
            remove_staging_directory(&parent, &staging_name, &staging)?;
            return Err(match error {
                Errno::EXIST => invalid_destination(),
                error => spawn_refusal(error.to_string()),
            });
        }
        Ok(CloneCompletion::Succeeded { head_oid, destination: self.destination, checkout_failure })
    }

    fn transfer(
        &self,
        parent: &OwnedFd,
        staging_name: &CStr,
        staging: &OwnedFd,
        environment: &[(&'static str, OsString)],
        on_progress: &mut impl FnMut(CloneProgressUpdate),
    ) -> Result<Option<String>> {
        let failed = |error| git_err(CLONE_OPERATION, error);
        let name = staging_name.to_string_lossy();
        let path = Path::new(self.destination.parent()).join(&*name);
        let remote = Remote::create_detached(self.url.as_str()).map_err(failed)?;
        let repository = if is_filesystem_url(fetch_url(&remote)?) {
            let mut arguments = LOCAL_TRANSFER_ARGUMENTS.to_vec();
            if self.depth_mode == CloneDepthMode::Shallow {
                arguments.extend(SHALLOW_TRANSFER_ARGUMENTS);
            }
            arguments.extend([ARGUMENT_TERMINATOR, self.url.as_str(), &*name]);
            run_git(&arguments, parent, environment, &self.cancel, on_progress)?;
            Repository::open(&path).map_err(failed)?
        } else {
            self.transfer_over_network(&remote, &path, on_progress)?
        };
        let named =
            openat(parent, staging_name, DIRECTORY_FLAGS, Mode::empty()).map_err(cleanup_errno)?;
        ensure_same_directory(&named, staging)?;
        match repository.head() {
            Ok(head) => Ok(Some(head.peel_to_commit().map_err(failed)?.id().to_string())),
            Err(error) if error.code() == ErrorCode::UnbornBranch => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    fn transfer_over_network(
        &self,
        remote: &Remote<'_>,
        path: &Path,
        on_progress: &mut impl FnMut(CloneProgressUpdate),
    ) -> Result<Repository> {
        let source = self.credentials.for_repository(path, Arc::clone(&self.cancel.0));
        let cancelled = || self.cancel.is_cancelled();
        let context = SshContext {
            cancelled: Some(&cancelled),
            ..SshContext::detached(GitEnvironmentPolicy::ScrubInherited)
        };
        let session =
            RemoteSession::open(fetch_url(remote)?, source.as_ref(), RemoteIntent::Fetch, context)?;
        let (mut callbacks, proxy) = session.connection_options(remote, RemoteIntent::Fetch)?;
        let mut last_stage = None;
        let mut last_emitted = Instant::now();
        callbacks.transfer_progress(move |progress| {
            let update = transfer_update(&progress);
            let now = Instant::now();
            if should_emit(&update, false, last_stage, last_emitted, now) {
                last_stage = Some(update.stage);
                last_emitted = now;
                on_progress(update);
            }
            !self.cancel.is_cancelled()
        });
        callbacks.sideband_progress(|_| !self.cancel.is_cancelled());
        let mut options = FetchOptions::new();
        options.remote_callbacks(callbacks).proxy_options(proxy);
        options.follow_redirects(RemoteRedirect::None);
        if self.depth_mode == CloneDepthMode::Shallow {
            options.depth(SHALLOW_TRANSFER_DEPTH);
        }
        let mut checkout = CheckoutBuilder::new();
        checkout.dry_run();
        let repository = RepoBuilder::new()
            .fetch_options(options)
            .with_checkout(checkout)
            .clone(self.url.as_str(), path)
            .map_err(|error| session.error(CLONE_OPERATION, error))?;
        session.authenticated()?;
        Ok(repository)
    }
}

fn run_git(
    arguments: &[&str],
    directory: &OwnedFd,
    environment: &[(&'static str, OsString)],
    cancel: &CloneCancelHandle,
    on_progress: &mut impl FnMut(CloneProgressUpdate),
) -> Result<()> {
    let working_directory =
        directory.try_clone().map_err(|error| spawn_refusal(error.to_string()))?;
    let mut command = Command::new(GIT_PROGRAM);
    command.args(arguments).env_clear().envs(environment.iter().cloned());
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    unsafe {
        command.pre_exec(move || {
            rustix::process::fchdir(&working_directory).map_err(std::io::Error::from)
        });
    }
    let mut child = command.spawn().map_err(|error| spawn_error(CLONE_OPERATION, &error))?;
    let mut excerpt = String::new();
    let driven = match start_reader(&mut child) {
        Ok(receiver) => drive(&mut child, &receiver, cancel, on_progress, &mut excerpt),
        Err(error) => Err(error),
    };
    match driven {
        Ok(Driven::Exited(status)) if status.success() => Ok(()),
        Ok(Driven::Exited(_)) => Err(spawn_refusal(excerpt)),
        Ok(Driven::Cancelled) => Err(spawn_refusal(CANCELLED_DETAIL)),
        Err(error) => {
            let outcome = terminate(&mut child)
                .map_err(|fault| spawn_refusal(format!("{error} ({fault})")))?;
            Err(spawn_refusal(format!("{error} ({outcome})")))
        }
    }
}

fn start_reader(child: &mut Child) -> std::io::Result<Receiver<ReaderEvent>> {
    let stderr = child.stderr.take().ok_or_else(|| std::io::Error::other(MISSING_PIPE_DETAIL))?;
    let (sender, receiver) = channel();
    std::thread::Builder::new()
        .name(READER_THREAD_NAME.to_owned())
        .spawn(move || read_progress(stderr, &sender))?;
    Ok(receiver)
}

fn transfer_update(progress: &git2::Progress<'_>) -> CloneProgressUpdate {
    let receiving = progress.received_objects() < progress.total_objects();
    let (stage, completed, total) = if receiving {
        (CloneStage::Receiving, progress.received_objects(), progress.total_objects())
    } else {
        (CloneStage::Resolving, progress.indexed_deltas(), progress.total_deltas())
    };
    CloneProgressUpdate {
        stage,
        completed_units: completed.min(u32::MAX as usize) as u32,
        total_units: u32::try_from(total).ok(),
    }
}

fn transfer_failure(error: &Error) -> CloneFailure {
    match error {
        Error::Authentication { .. } | Error::MissingCredential { .. } => {
            CloneFailure::AuthenticationRejected
        }
        Error::Transport { host, cause, .. }
            if shared_errors::local_network_may_block(host, *cause) =>
        {
            CloneFailure::LocalNetworkUnreachable
        }
        Error::Transport {
            cause:
                TransportCause::Dns
                | TransportCause::Unreachable
                | TransportCause::ConnectionRefused
                | TransportCause::TimedOut,
            ..
        } => CloneFailure::HostUnreachable,
        _ => CloneFailure::GitFailed,
    }
}

fn failure_reason(error: Error) -> String {
    match error {
        Error::Git { detail, .. } => detail,
        error => error.to_string(),
    }
}

fn parse_clone_progress_record(record: &str) -> Option<CloneProgressUpdate> {
    let trimmed = record.trim();
    let body = match trimmed.strip_prefix(REMOTE_PREFIX) {
        Some(rest) => rest.trim_start(),
        None => trimmed,
    };
    let (label, tail) = body.split_once(LABEL_SEPARATOR)?;
    let lowered = label.trim().to_ascii_lowercase();
    let stage = STAGE_LABELS.iter().find(|(name, _)| *name == lowered).map(|(_, stage)| *stage)?;
    let (completed_units, total_units) = parse_units(tail)?;
    Some(CloneProgressUpdate { stage, completed_units, total_units })
}

fn parse_units(tail: &str) -> Option<(u32, Option<u32>)> {
    match tail.find(GROUP_OPEN) {
        Some(start) => {
            let end = start + tail[start..].find(GROUP_CLOSE)?;
            let (completed, total) =
                tail[start + GROUP_OPEN.len_utf8()..end].split_once(UNIT_SEPARATOR)?;
            let completed = completed.trim().parse::<u32>().ok()?;
            let total = total.trim().parse::<u32>().ok()?;
            if completed > total {
                return None;
            }
            Some((completed, Some(total)))
        }
        None => {
            let digits: String =
                tail.trim_start().chars().take_while(char::is_ascii_digit).collect();
            let completed = digits.parse::<u32>().ok()?;
            Some((completed, None))
        }
    }
}

fn supported_credential_mode(mode: CloneCredentialMode) -> Result<()> {
    match mode {
        CloneCredentialMode::HostCredentials => Ok(()),
    }
}

fn scrubbed_environment() -> Result<Vec<(&'static str, OsString)>> {
    let path =
        std::env::var_os(PATH_VARIABLE).ok_or_else(|| spawn_refusal(MISSING_ENVIRONMENT_DETAIL))?;
    let home =
        std::env::var_os(HOME_VARIABLE).ok_or_else(|| spawn_refusal(MISSING_ENVIRONMENT_DETAIL))?;
    let mut variables = vec![
        (PATH_VARIABLE, path),
        (HOME_VARIABLE, home),
        (GIT_TERMINAL_PROMPT_VARIABLE, OsString::from(GIT_TERMINAL_PROMPT_VALUE)),
        (GIT_ASKPASS_VARIABLE, OsString::from(ASKPASS_DISABLED)),
        (SSH_ASKPASS_VARIABLE, OsString::from(ASKPASS_DISABLED)),
        (LOCALE_VARIABLE, OsString::from(LOCALE_VALUE)),
    ];
    if let Some(socket) = std::env::var_os(SSH_AUTH_SOCK_VARIABLE) {
        variables.push((SSH_AUTH_SOCK_VARIABLE, socket));
    }
    Ok(variables)
}

fn open_destination_parent(destination: &CloneDestination) -> Result<OwnedFd> {
    open(destination.parent(), DIRECTORY_FLAGS, Mode::empty()).map_err(|_| invalid_destination())
}

fn destination_segment(destination: &CloneDestination) -> Result<CString> {
    CString::new(destination.final_segment()).map_err(|_| invalid_destination())
}

fn create_staging_directory(parent: &OwnedFd) -> Result<(CString, OwnedFd)> {
    for _ in 0..STAGING_CREATE_ATTEMPTS {
        let mut random = [0_u8; STAGING_RANDOM_BYTES];
        getrandom::fill(&mut random).map_err(|error| spawn_refusal(error.to_string()))?;
        let suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let name = CString::new(format!("{STAGING_PREFIX}{suffix}"))
            .map_err(|_| cleanup_refusal(STAGING_INVALID_DETAIL))?;
        match mkdirat(parent, &name, STAGING_MODE) {
            Ok(()) => {
                let directory = match openat(parent, &name, DIRECTORY_FLAGS, Mode::empty()) {
                    Ok(directory) => directory,
                    Err(error) => return Err(cleanup_errno(error)),
                };
                let stat = fstat(&directory).map_err(cleanup_errno)?;
                if stat.st_uid != geteuid().as_raw() {
                    return Err(cleanup_refusal(STAGING_INVALID_DETAIL));
                }
                let validated = (|| {
                    fchmod(&directory, STAGING_MODE).map_err(cleanup_errno)?;
                    let stat = fstat(&directory).map_err(cleanup_errno)?;
                    if stat.st_mode & libc::S_IRWXU != libc::S_IRWXU
                        || stat.st_mode & libc::S_IRWXG != 0
                        || stat.st_mode & libc::S_IRWXO != 0
                        || !directory_children(&directory)?.is_empty()
                    {
                        return Err(cleanup_refusal(STAGING_INVALID_DETAIL));
                    }
                    Ok(())
                })();
                if let Err(error) = validated {
                    remove_staging_directory(parent, &name, &directory)?;
                    return Err(error);
                }
                return Ok((name, directory));
            }
            Err(Errno::EXIST) => {}
            Err(error) => return Err(cleanup_errno(error)),
        }
    }
    Err(cleanup_refusal(STAGING_EXHAUSTED_DETAIL))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn promote_staging(parent: &OwnedFd, staging: &CStr, destination: &CStr) -> rustix::io::Result<()> {
    renameat_with(parent, staging, parent, destination, RenameFlags::NOREPLACE)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn promote_staging(
    _parent: &OwnedFd,
    _staging: &CStr,
    _destination: &CStr,
) -> rustix::io::Result<()> {
    Err(Errno::NOSYS)
}

fn remove_staging_directory(parent: &OwnedFd, name: &CStr, staging: &OwnedFd) -> Result<()> {
    remove_directory_contents(staging, MAX_REMOVAL_DEPTH)?;
    let named = openat(parent, name, DIRECTORY_FLAGS, Mode::empty()).map_err(cleanup_errno)?;
    ensure_same_directory(&named, staging)?;
    unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(cleanup_errno)
}

fn ensure_same_directory(named: &OwnedFd, owned: &OwnedFd) -> Result<()> {
    let named_stat = fstat(named).map_err(cleanup_errno)?;
    let owned_stat = fstat(owned).map_err(cleanup_errno)?;
    if named_stat.st_dev != owned_stat.st_dev || named_stat.st_ino != owned_stat.st_ino {
        return Err(cleanup_refusal(STAGING_INVALID_DETAIL));
    }
    Ok(())
}

fn remove_directory_tree(parent: &OwnedFd, name: &CStr, depth: usize) -> Result<()> {
    let directory = match openat(parent, name, DIRECTORY_FLAGS, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(cleanup_errno(error)),
    };
    remove_directory_contents(&directory, depth)?;
    unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(cleanup_errno)
}

fn remove_directory_contents(directory: &OwnedFd, depth: usize) -> Result<()> {
    let Some(remaining) = depth.checked_sub(1) else {
        return Err(cleanup_refusal(REMOVAL_DEPTH_DETAIL));
    };
    for child in directory_children(directory)? {
        match unlinkat(directory, child.as_c_str(), AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => {}
            Err(Errno::ISDIR) | Err(Errno::PERM) => {
                remove_directory_tree(directory, child.as_c_str(), remaining)?;
            }
            Err(error) => return Err(cleanup_errno(error)),
        }
    }
    Ok(())
}

fn directory_children(directory: &OwnedFd) -> Result<Vec<CString>> {
    let listing = Dir::read_from(directory).map_err(cleanup_errno)?;
    let mut children = Vec::new();
    for entry in listing {
        let entry = entry.map_err(cleanup_errno)?;
        let name = entry.file_name();
        let raw = name.to_bytes();
        if raw == CURRENT_DIRECTORY || raw == PARENT_DIRECTORY {
            continue;
        }
        children.push(name.to_owned());
    }
    Ok(children)
}

enum ReaderEvent {
    Progress(CloneProgressUpdate),
    Excerpt(String),
}

enum Driven {
    Exited(ExitStatus),
    Cancelled,
}

#[derive(Debug)]
enum Termination {
    AlreadyExited(ExitStatus),
    Killed(ExitStatus),
}

impl std::fmt::Display for Termination {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyExited(status) => write!(formatter, "child already exited: {status}"),
            Self::Killed(status) => write!(formatter, "child killed: {status}"),
        }
    }
}

fn drive<F: FnMut(CloneProgressUpdate)>(
    child: &mut Child,
    receiver: &Receiver<ReaderEvent>,
    cancel: &CloneCancelHandle,
    on_progress: &mut F,
    excerpt: &mut String,
) -> std::io::Result<Driven> {
    let mut status: Option<ExitStatus> = None;
    let mut cancelled = false;
    let mut drained = false;
    let mut connected = true;
    let mut exited_at: Option<Instant> = None;
    loop {
        if status.is_none() && cancel.is_cancelled() {
            match terminate(child)? {
                Termination::AlreadyExited(exit) => status = Some(exit),
                Termination::Killed(exit) => {
                    cancelled = true;
                    status = Some(exit);
                }
            }
        }
        if connected {
            match receiver.recv_timeout(READER_POLL_INTERVAL) {
                Ok(ReaderEvent::Progress(update)) => on_progress(update),
                Ok(ReaderEvent::Excerpt(text)) => {
                    *excerpt = text;
                    drained = true;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    connected = false;
                    drained = true;
                }
            }
        } else {
            std::thread::sleep(READER_POLL_INTERVAL);
        }
        if status.is_none() {
            status = child.try_wait()?;
        }
        if status.is_some() {
            let exited_at = exited_at.get_or_insert_with(Instant::now);
            if !drained && exited_at.elapsed() >= STDERR_DRAIN_GRACE {
                drained = true;
            }
        }
        match (status, drained) {
            (Some(_), true) if cancelled => return Ok(Driven::Cancelled),
            (Some(exit), true) => return Ok(Driven::Exited(exit)),
            _ => {}
        }
    }
}

fn terminate(child: &mut Child) -> std::io::Result<Termination> {
    if let Some(status) = child.try_wait()? {
        return Ok(Termination::AlreadyExited(status));
    }
    if let Some(pid) = i32::try_from(child.id()).ok().and_then(Pid::from_raw) {
        match kill_process(pid, Signal::TERM) {
            Ok(()) | Err(Errno::SRCH) => {}
            Err(error) => return Err(std::io::Error::from(error)),
        }
    }
    let started = Instant::now();
    while started.elapsed() < CANCEL_GRACE {
        if let Some(status) = child.try_wait()? {
            return Ok(Termination::Killed(status));
        }
        std::thread::sleep(CANCEL_POLL_INTERVAL);
    }
    child.kill()?;
    Ok(Termination::Killed(child.wait()?))
}

fn read_progress(mut stderr: ChildStderr, events: &Sender<ReaderEvent>) {
    let mut chunk = [0_u8; READ_CHUNK_BYTES];
    let mut record = String::new();
    let mut excerpt = String::new();
    let mut overflowed = false;
    let mut last_stage: Option<CloneStage> = None;
    let mut last_emitted = Instant::now();
    loop {
        let read = match stderr.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) => {
                append_excerpt(&mut excerpt, &error.to_string());
                break;
            }
        };
        let text = String::from_utf8_lossy(&chunk[..read]);
        for character in text.chars() {
            if character != CARRIAGE_RETURN && character != LINE_FEED {
                if record.len() + character.len_utf8() > MAX_RECORD_BYTES {
                    append_excerpt(&mut excerpt, &record);
                    overflowed = true;
                    record.clear();
                }
                record.push(character);
                continue;
            }
            let finished = record.contains(STAGE_DONE_MARKER);
            let parsed = if overflowed { None } else { parse_clone_progress_record(&record) };
            if parsed.is_none() {
                record.push(character);
                append_excerpt(&mut excerpt, &record);
            }
            record.clear();
            overflowed = false;
            let Some(update) = parsed else {
                continue;
            };
            let now = Instant::now();
            if !should_emit(&update, finished, last_stage, last_emitted, now) {
                continue;
            }
            last_stage = Some(update.stage);
            last_emitted = now;
            if events.send(ReaderEvent::Progress(update)).is_err() {
                return;
            }
        }
    }
    append_excerpt(&mut excerpt, &record);
    let _undelivered = events.send(ReaderEvent::Excerpt(excerpt));
}

fn should_emit(
    update: &CloneProgressUpdate,
    finished: bool,
    last_stage: Option<CloneStage>,
    last_emitted: Instant,
    now: Instant,
) -> bool {
    last_stage != Some(update.stage)
        || finished
        || update.total_units == Some(update.completed_units)
        || now.duration_since(last_emitted) >= PROGRESS_EMIT_INTERVAL
}

fn append_excerpt(excerpt: &mut String, chunk: &str) {
    excerpt.push_str(chunk);
    if excerpt.len() <= STDERR_EXCERPT_BYTES {
        return;
    }
    let overflow = excerpt.len() - STDERR_EXCERPT_BYTES;
    let word_end =
        |(index, character): &(usize, char)| *index >= overflow && character.is_whitespace();
    let boundary = match excerpt.char_indices().find(word_end) {
        Some((index, _)) => index,
        None => excerpt.len(),
    };
    excerpt.drain(..boundary);
}

fn push_detail(detail: &mut String, addition: &str) {
    detail.push_str(DETAIL_SEPARATOR);
    detail.push_str(addition);
}

fn failure_detail(excerpt: &str) -> Option<ProtocolText> {
    let words: Vec<String> = excerpt.split_whitespace().map(redact_userinfo).collect();
    let joined = words.join(DETAIL_SEPARATOR);
    let bounded: String = joined
        .chars()
        .filter(|character| !character.is_control() && !is_bidi_control(*character))
        .take(MAX_DETAIL_CHARACTERS)
        .collect();
    ProtocolText::try_from(bounded).ok()
}

fn redact_userinfo(word: &str) -> String {
    let Some((scheme, rest)) = word.split_once(SCHEME_SEPARATOR) else {
        return word.to_owned();
    };
    let (authority, path) = match rest.find(PATH_SEPARATOR) {
        Some(index) => rest.split_at(index),
        None => (rest, ""),
    };
    match authority.rsplit_once(USERINFO_SEPARATOR) {
        Some((_, host)) => {
            format!("{scheme}{SCHEME_SEPARATOR}{REDACTED_USERINFO}{USERINFO_SEPARATOR}{host}{path}")
        }
        None => word.to_owned(),
    }
}
