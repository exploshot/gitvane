use git2::{Config, ErrorCode, Repository};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use shared_errors::Error;
use std::cell::{Cell, RefCell};
use std::io::{ErrorKind, PipeReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crate::capped_output::read_capped_output;

const GIT_PROGRAM: &str = "git";
const MAX_LIMITED_OUTPUT_BYTES: usize = 1024 * 1024;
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
const SUBPROCESS_DIRECTORY_FLAG: &str = "-C";
const GIT_EDITOR_VAR: &str = "GIT_EDITOR";
const NONINTERACTIVE_EDITOR_VALUE: &str = "true";
const GIT_COMMAND_REQUIRES_WORKTREE: &str = "git subprocess requires a repository worktree";
const FSMONITOR_DISABLED_ARGS: [&str; 2] = ["-c", "core.fsmonitor=false"];
const GIT_EXECUTABLE_MISSING: &str = "Git is not installed or not on the PATH. Install Git with your package manager, then try again.";
const FETCH_CONFIG_OPERATION: &str = "read_fetch_config";
const PROCESS_STDOUT_UNAVAILABLE: &str = "Git subprocess stdout pipe is unavailable";
const PROCESS_STDERR_UNAVAILABLE: &str = "Git subprocess stderr pipe is unavailable";
const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(10);
const PROCESS_STDOUT_READER_FAILED: &str = "Git subprocess stdout reader failed";
const PROCESS_STDERR_READER_FAILED: &str = "Git subprocess stderr reader failed";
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

pub(crate) fn worktree_git_command() -> Command {
    let mut command = Command::new(GIT_PROGRAM);
    command.args(FSMONITOR_DISABLED_ARGS);
    command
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

pub(crate) fn git_command(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Command, Error> {
    let mut command = worktree_git_command();
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: GIT_COMMAND_REQUIRES_WORKTREE.to_owned() })?;
    command.arg(SUBPROCESS_DIRECTORY_FLAG).arg(workdir);
    select_repository_location(&mut command, repo, environment)?;
    command.env(GIT_EDITOR_VAR, NONINTERACTIVE_EDITOR_VALUE);
    command.stdin(Stdio::null());
    Ok(command)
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

pub(crate) fn spawn_error(operation: &'static str, error: &std::io::Error) -> Error {
    match error.kind() {
        std::io::ErrorKind::NotFound => {
            Error::Git { operation, detail: GIT_EXECUTABLE_MISSING.to_owned() }
        }
        _ => Error::Git { operation, detail: error.to_string() },
    }
}

pub(crate) fn capture_capped_output(
    command: &mut Command,
    operation: &'static str,
    stdout_limit: Option<usize>,
    stderr_limit: usize,
) -> Result<Output, Error> {
    capture_output(command, operation, stdout_limit, stderr_limit, None)
}

pub(crate) fn capture_capped_output_cancellable(
    command: &mut Command,
    operation: &'static str,
    stdout_limit: Option<usize>,
    stderr_limit: usize,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Output, Error> {
    capture_output(command, operation, stdout_limit, stderr_limit, Some(checkpoint))
}

fn capture_output(
    command: &mut Command,
    operation: &'static str,
    stdout_limit: Option<usize>,
    stderr_limit: usize,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
) -> Result<Output, Error> {
    if checkpoint.is_none() && PROCESS_LIMIT.get().is_some() {
        command.stdin(Stdio::null());
        let captured = capture_drained_output(command, operation, stdout_limit, stderr_limit)?;
        if let (true, Some(limit)) = (captured.stdout_exceeded, stdout_limit) {
            return Err(Error::OutputLimitExceeded { operation, limit });
        }
        if captured.stderr_exceeded {
            return Err(Error::OutputLimitExceeded { operation, limit: stderr_limit });
        }
        return Ok(captured.output);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(if stdout_limit.is_some() { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| spawn_error(operation, &error))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| Error::Git { operation, detail: PROCESS_STDERR_UNAVAILABLE.to_owned() })?;
    let stderr_reader = thread::spawn(move || read_capped_output(stderr, stderr_limit));
    let stdout_reader = match (child.stdout.take(), stdout_limit) {
        (Some(stdout), Some(limit)) => {
            Some(thread::spawn(move || read_capped_output(stdout, limit)))
        }
        (None, Some(_)) => {
            return Err(Error::Git { operation, detail: PROCESS_STDOUT_UNAVAILABLE.to_owned() });
        }
        (_, None) => None,
    };
    let status = match checkpoint {
        Some(checkpoint) => wait_until_cancelled(&mut child, operation, checkpoint),
        None => child.wait().map_err(|error| Error::Git { operation, detail: error.to_string() }),
    }?;
    let stdout_result = match stdout_reader {
        Some(reader) => reader.join().map_err(|_| Error::Git {
            operation,
            detail: PROCESS_STDOUT_READER_FAILED.to_owned(),
        })?,
        None => Ok((Vec::new(), false)),
    };
    let stderr_result = stderr_reader
        .join()
        .map_err(|_| Error::Git { operation, detail: PROCESS_STDERR_READER_FAILED.to_owned() })?;
    let (stdout, stdout_exceeded) =
        stdout_result.map_err(|error| Error::Git { operation, detail: error.to_string() })?;
    let (stderr, stderr_exceeded) =
        stderr_result.map_err(|error| Error::Git { operation, detail: error.to_string() })?;
    if let (true, Some(limit)) = (stdout_exceeded, stdout_limit) {
        return Err(Error::OutputLimitExceeded { operation, limit });
    }
    if stderr_exceeded {
        return Err(Error::OutputLimitExceeded { operation, limit: stderr_limit });
    }
    Ok(Output { status, stdout, stderr })
}

thread_local! {
    static PROCESS_LIMIT: Cell<Option<Duration>> = const { Cell::new(None) };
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

pub(crate) fn output_within_limit(
    command: &mut Command,
    operation: &'static str,
) -> Result<Output, Error> {
    if PROCESS_LIMIT.get().is_none() {
        return command.output().map_err(|error| spawn_error(operation, &error));
    }
    let limit = Some(MAX_LIMITED_OUTPUT_BYTES);
    Ok(capture_drained_output(command, operation, limit, MAX_LIMITED_OUTPUT_BYTES)?.output)
}

pub(crate) struct CapturedOutput {
    pub(crate) output: Output,
    stdout_exceeded: bool,
    stderr_exceeded: bool,
}

pub(crate) fn capture_drained_output(
    command: &mut Command,
    operation: &'static str,
    stdout_limit: Option<usize>,
    stderr_limit: usize,
) -> Result<CapturedOutput, Error> {
    capture_drained_output_with_input(command, operation, stdout_limit, stderr_limit, None)
}

pub(crate) fn capture_drained_output_with_input(
    command: &mut Command,
    operation: &'static str,
    stdout_limit: Option<usize>,
    stderr_limit: usize,
    mut input: Option<&[u8]>,
) -> Result<CapturedOutput, Error> {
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
    let mut child = command.spawn().map_err(|error| spawn_error(operation, &error))?;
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
    let (stdout, stdout_exceeded) = match stdout {
        Some(output) => output.finish(),
        None => (Vec::new(), false),
    };
    let (stderr, stderr_exceeded) = stderr.finish();
    let output = Output { status, stdout, stderr };
    Ok(CapturedOutput { output, stdout_exceeded, stderr_exceeded })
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

    fn finish(mut self) -> (Vec<u8>, bool) {
        if self.keep_tail && self.exceeded {
            self.bytes.insert(self.limit / 2, b'\n');
        }
        (self.bytes, self.exceeded)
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

fn wait_until_cancelled(
    child: &mut Child,
    operation: &'static str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<ExitStatus, Error> {
    let git_error = |error: std::io::Error| Error::Git { operation, detail: error.to_string() };
    loop {
        if let Some(status) = child.try_wait().map_err(git_error)? {
            return Ok(status);
        }
        if let Err(cancelled) = checkpoint() {
            let killed = child.kill();
            let reaped = child.wait();
            killed.map_err(git_error)?;
            reaped.map_err(git_error)?;
            return Err(cancelled);
        }
        thread::sleep(CHILD_POLL_INTERVAL);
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
