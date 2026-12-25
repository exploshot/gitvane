use git2::{Config, ErrorCode, Repository};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use shared_errors::Error;
use std::cell::RefCell;
use std::io::{ErrorKind, PipeReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

const OUTPUT_READ_BUFFER_BYTES: usize = 8 * 1024;
const OUTPUT_READS_PER_POLL: usize = 128;
const TERMINATION_GRACE: Duration = Duration::from_secs(3);
const NO_PROMPTS: [(&str, &str); 3] =
    [("GIT_TERMINAL_PROMPT", "0"), ("GIT_ASKPASS", ""), ("SSH_ASKPASS", "")];
const PROGRAM_CANCELLED: &str = "the program was stopped because its operation was cancelled";
const LOCAL_CONFIG_FILE: &str = "config";
const WORKTREE_CONFIG_FILE: &str = "config.worktree";

const REPOSITORY_LOCATION_VARIABLES: [&str; 11] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_GRAFT_FILE",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CEILING_DIRECTORIES",
    "GIT_SHALLOW_FILE",
];
pub(crate) const HOOKS_PATH_CONFIG: &str = "core.hooksPath";
const GIT_DIR_ENV: &str = "GIT_DIR";
const GIT_WORK_TREE_ENV: &str = "GIT_WORK_TREE";
const FETCH_CONFIG_OPERATION: &str = "read_fetch_config";
const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(10);
const COMMIT_IDENTITY_VARIABLES: [&str; 7] = [
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_DATE",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_DATE",
    "EMAIL",
];
const COMMAND_CONFIG_VARIABLES: [&str; 5] = [
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitEnvironmentPolicy {
    ScrubInherited,
    HonourCaller,
}

pub(crate) fn select_repository_location(
    command: &mut Command,
    repository: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    remove_repository_location(command);
    apply_environment_policy(command, environment);
    let workdir = repository.workdir().ok_or_else(|| Error::Validation {
        reason: "Git subprocess requires a repository worktree".to_owned(),
    })?;
    let git_dir = crate::repository::subprocess_git_directory(repository)?;
    command.env(GIT_DIR_ENV, git_dir).env(GIT_WORK_TREE_ENV, workdir);
    crate::repository::apply_subprocess_repository_selection(command);
    Ok(())
}

pub(crate) fn select_repository_location_with_optional_worktree(
    command: &mut Command,
    repository: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    remove_repository_location(command);
    apply_environment_policy(command, environment);
    let git_dir = crate::repository::subprocess_git_directory(repository)?;
    command.env(GIT_DIR_ENV, git_dir);
    if let Some(workdir) = repository.workdir() {
        command.env(GIT_WORK_TREE_ENV, workdir);
    }
    crate::repository::apply_subprocess_repository_selection(command);
    Ok(())
}

pub(crate) fn select_repository_location_without_selection(
    command: &mut Command,
    environment: GitEnvironmentPolicy,
) {
    remove_repository_location(command);
    apply_environment_policy(command, environment);
}

pub(crate) fn config_values(config: &git2::Config, key: &str) -> Result<Vec<String>, Error> {
    let Some(mut entries) = optional_config(config.multivar(key, None), FETCH_CONFIG_OPERATION)?
    else {
        return Ok(Vec::new());
    };
    let mut values = Vec::new();
    while let Some(entry) = entries.next() {
        let entry =
            entry.map_err(|error| crate::repository::git_err(FETCH_CONFIG_OPERATION, error))?;
        let value = if entry.has_value() {
            entry
                .value()
                .map_err(|error| crate::repository::git_err(FETCH_CONFIG_OPERATION, error))?
        } else {
            ""
        };
        values.push(value.to_owned());
    }
    Ok(values)
}

pub(crate) fn optional_config<T>(
    value: Result<T, git2::Error>,
    operation: &'static str,
) -> Result<Option<T>, Error> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(crate::repository::git_err(operation, error)),
    }
}

pub(crate) fn readable_repo_config(
    repo: &Repository,
    operation: &'static str,
) -> Result<Config, Error> {
    ensure_config_readable(&repo.commondir().join(LOCAL_CONFIG_FILE))?;
    ensure_discovered_config_readable(Config::find_global, operation)?;
    ensure_discovered_config_readable(Config::find_xdg, operation)?;
    ensure_discovered_config_readable(Config::find_system, operation)?;
    ensure_config_readable(&repo.path().join(WORKTREE_CONFIG_FILE))?;
    repo.config().map_err(|error| crate::repository::git_err(operation, error))
}

fn ensure_discovered_config_readable(
    find: fn() -> Result<std::path::PathBuf, git2::Error>,
    operation: &'static str,
) -> Result<(), Error> {
    match find() {
        Ok(path) => ensure_config_readable(&path),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(crate::repository::git_err(operation, error)),
    }
}

fn ensure_config_readable(path: &Path) -> Result<(), Error> {
    match std::fs::File::open(path) {
        Ok(_) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(())
        }
        Err(_) => Err(Error::GitConfigurationUnreadable { path: path.to_path_buf() }),
    }
}

use crate::programs::PROCESS_LIMIT;

thread_local! {
    static PROCESS_CANCEL: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

struct RestoreProcessLimit(Option<Duration>);

impl Drop for RestoreProcessLimit {
    fn drop(&mut self) {
        PROCESS_LIMIT.set(self.0);
    }
}

pub fn with_process_limit<T>(limit: Option<Duration>, run: impl FnOnce() -> T) -> T {
    let _restore = RestoreProcessLimit(PROCESS_LIMIT.replace(limit));
    run()
}

struct RestoreProcessCancel(Option<Arc<AtomicBool>>);

impl Drop for RestoreProcessCancel {
    fn drop(&mut self) {
        PROCESS_CANCEL.set(self.0.take());
    }
}

pub(crate) fn with_unattended_processes<T>(
    limit: Duration,
    cancelled: &Arc<AtomicBool>,
    run: impl FnOnce() -> T,
) -> T {
    let _restore = RestoreProcessCancel(PROCESS_CANCEL.replace(Some(Arc::clone(cancelled))));
    with_process_limit(Some(limit), run)
}

pub(crate) fn process_cancelled() -> bool {
    PROCESS_CANCEL.with_borrow(|flag| {
        flag.as_ref().is_some_and(|cancelled| cancelled.load(Ordering::Acquire))
    })
}

pub(crate) fn capture_drained_output(
    command: &mut Command,
    operation: &'static str,
    stdout_limit: Option<usize>,
    stderr_limit: usize,
) -> Result<Output, Error> {
    capture_drained_output_with_input(command, operation, stdout_limit, stderr_limit, None)
}

pub(crate) fn capture_drained_output_with_input(
    command: &mut Command,
    operation: &'static str,
    stdout_limit: Option<usize>,
    stderr_limit: usize,
    mut input: Option<&[u8]>,
) -> Result<Output, Error> {
    let failed = |error: std::io::Error| Error::Git { operation, detail: error.to_string() };
    let keep_tail = input.is_some();
    let mut stdout = stdout_limit
        .map(|limit| {
            let (output, writer) = DrainedOutput::new(limit, keep_tail)?;
            command.stdout(writer);
            Ok(output)
        })
        .transpose()
        .map_err(failed)?;
    let (mut stderr, stderr_writer) =
        DrainedOutput::new(stderr_limit, keep_tail).map_err(failed)?;
    command.stderr(stderr_writer);
    let mut stdin = input
        .map(|_| {
            let (reader, writer) = std::io::pipe()?;
            rustix::fs::fcntl_setfl(&writer, rustix::fs::OFlags::NONBLOCK)?;
            command.stdin(reader);
            Ok(writer)
        })
        .transpose()
        .map_err(failed)?;
    isolate_limited_process(command);
    let mut child = command.spawn().map_err(failed)?;
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut drain = || {
        while let (Some(writer), Some(bytes)) = (&mut stdin, &mut input) {
            if bytes.is_empty() {
                stdin = None;
                break;
            }
            match writer.write(bytes) {
                Ok(written) => *bytes = &bytes[written..],
                Err(error) if error.kind() == ErrorKind::BrokenPipe => *bytes = &[],
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        stdout.as_mut().map_or(Ok(()), DrainedOutput::drain)?;
        stderr.drain()
    };
    let deadline =
        PROCESS_LIMIT.get().map(|limit| crate::scan_checkpoint::deadline_only(limit, operation));
    let status = loop {
        if let Err(error) = drain() {
            child.kill().map_err(failed)?;
            child.wait().map_err(failed)?;
            return Err(failed(error));
        }
        if let Some(status) = child.try_wait().map_err(failed)? {
            drain().map_err(failed)?;
            break status;
        }
        if process_cancelled() {
            end_process_group(&mut child, operation)?;
            return Err(Error::Git { operation, detail: PROGRAM_CANCELLED.to_owned() });
        }
        if let Some(deadline) = &deadline
            && let Err(error) = deadline()
        {
            end_process_group(&mut child, operation)?;
            return Err(error);
        }
        thread::sleep(CHILD_POLL_INTERVAL);
    };
    let stdout = match stdout {
        Some(output) => output.finish(),
        None => Vec::new(),
    };
    Ok(Output { status, stdout, stderr: stderr.finish() })
}

struct DrainedOutput {
    reader: PipeReader,
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
    keep_tail: bool,
}

impl DrainedOutput {
    fn new(limit: usize, keep_tail: bool) -> std::io::Result<(Self, Stdio)> {
        let (reader, writer) = std::io::pipe()?;
        rustix::fs::fcntl_setfl(&reader, rustix::fs::OFlags::NONBLOCK)?;
        Ok((
            Self { reader, bytes: Vec::new(), limit, exceeded: false, keep_tail },
            Stdio::from(writer),
        ))
    }

    fn finish(mut self) -> Vec<u8> {
        if self.keep_tail && self.exceeded {
            self.bytes.insert(self.limit / 2, b'\n');
        }
        self.bytes
    }

    fn drain(&mut self) -> std::io::Result<()> {
        let mut buffer = [0; OUTPUT_READ_BUFFER_BYTES];
        for _ in 0..OUTPUT_READS_PER_POLL {
            match self.reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    let retained = if self.keep_tail {
                        read
                    } else {
                        read.min(self.limit.saturating_sub(self.bytes.len()))
                    };
                    self.bytes.extend_from_slice(&buffer[..retained]);
                    self.exceeded |= retained < read;
                    if self.bytes.len() > self.limit {
                        let half = self.limit / 2;
                        self.bytes.drain(half..self.bytes.len() - (self.limit - half));
                        self.exceeded = true;
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

pub(crate) fn isolate_limited_process(command: &mut Command) {
    if PROCESS_LIMIT.get().is_some() {
        command.process_group(0);
    }
    if PROCESS_CANCEL.with_borrow(Option::is_some) {
        command.envs(NO_PROMPTS);
    }
}

fn end_process_group(child: &mut Child, operation: &'static str) -> Result<(), Error> {
    let failed = |error: std::io::Error| Error::Git { operation, detail: error.to_string() };
    let group = Pid::from_child(child);
    signal_group(group, Signal::TERM);
    let grace = crate::scan_checkpoint::deadline_only(TERMINATION_GRACE, operation);
    while grace().is_ok()
        && (child.try_wait().map_err(failed)?.is_none() || test_kill_process_group(group).is_ok())
    {
        thread::sleep(CHILD_POLL_INTERVAL);
    }
    signal_group(group, Signal::KILL);
    child.wait().map_err(failed)?;
    Ok(())
}

fn signal_group(group: Pid, signal: Signal) {
    match kill_process_group(group, signal) {
        Ok(()) | Err(Errno::SRCH) => {}
        Err(error) => tracing::warn!(%error, "a timed out process group was not signalled"),
    }
}

pub fn remove_repository_location(command: &mut Command) {
    remove_variables(command, &REPOSITORY_LOCATION_VARIABLES);
}

pub(crate) fn inherited_config_variables(
    environment: GitEnvironmentPolicy,
) -> impl Iterator<Item = &'static str> {
    let scrubbed = environment == GitEnvironmentPolicy::ScrubInherited;
    COMMAND_CONFIG_VARIABLES.into_iter().chain(COMMIT_IDENTITY_VARIABLES).filter(move |_| scrubbed)
}

fn apply_environment_policy(command: &mut Command, environment: GitEnvironmentPolicy) {
    match environment {
        GitEnvironmentPolicy::ScrubInherited => {
            remove_variables(command, &COMMAND_CONFIG_VARIABLES);
            remove_variables(command, &COMMIT_IDENTITY_VARIABLES);
        }
        GitEnvironmentPolicy::HonourCaller => {}
    }
}

fn remove_variables(command: &mut Command, names: &[&str]) {
    for name in names {
        command.env_remove(name);
    }
}
