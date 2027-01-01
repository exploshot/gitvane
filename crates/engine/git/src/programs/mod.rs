pub(crate) mod hooks;
pub(crate) mod merge_driver;
pub(crate) mod signer;

use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, PipeReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};

use git2::Repository;
use shared_errors::{Error, ProgramRole};

use crate::GitEnvironmentPolicy;
use crate::git_environment::{
    process_cancelled, select_program_location, silence_unattended_prompts,
};

const OUTPUT_READ_BUFFER_BYTES: usize = 8 * 1024;
const OUTPUT_READS_PER_POLL: usize = 128;
const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(10);
const TERMINATION_GRACE: Duration = Duration::from_secs(3);
const SHELL_PROGRAM: &str = "sh";
const SHELL_FLAG: &str = "-c";
const SHELL_ALL_ARGUMENTS: &str = "$@";
const SHELL_METACHARACTERS: &str = "|&;<>()$`\\\"'*?[]#~=%{}!^\n\t";
const PROGRAM_RUN_OPERATION: &str = "run_program";
const PROGRAM_CANCELLED: &str = "the program was stopped because its operation was cancelled";

pub(crate) struct ProgramLimits {
    pub(crate) stdout: usize,
    pub(crate) stderr: usize,
    pub(crate) time: Option<Duration>,
}

pub(crate) struct ProgramOutput {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

pub(crate) enum Invocation<'a> {
    Direct { program: &'a OsStr, arguments: Vec<OsString> },
    Shell { script: &'a str, arguments: Vec<OsString> },
}

pub(crate) struct Program<'a> {
    pub(crate) role: ProgramRole,
    pub(crate) configured_by: String,
    pub(crate) invocation: Invocation<'a>,
    pub(crate) directory: &'a Path,
    pub(crate) environment: Vec<(&'static str, OsString)>,
    pub(crate) input: Option<&'a [u8]>,
    pub(crate) limits: ProgramLimits,
    pub(crate) force_index_file: bool,
    pub(crate) merge_stdout_into_stderr: bool,
}

thread_local! {
    pub(crate) static PROCESS_LIMIT: Cell<Option<Duration>> = const { Cell::new(None) };
}

fn needs_shell(script: &str) -> bool {
    script
        .chars()
        .any(|character| character.is_whitespace() || SHELL_METACHARACTERS.contains(character))
}

impl Invocation<'_> {
    fn label(&self) -> String {
        match self {
            Self::Direct { program, .. } => program.to_string_lossy().into_owned(),
            Self::Shell { script, .. } => (*script).to_owned(),
        }
    }

    fn words(self) -> (OsString, Vec<OsString>) {
        match self {
            Self::Direct { program, arguments } => (program.to_owned(), arguments),
            Self::Shell { script, arguments } if needs_shell(script) => {
                let mut words: Vec<OsString> = vec![SHELL_FLAG.into()];
                if arguments.is_empty() {
                    words.push(script.into());
                } else {
                    words.push(format!("{script} \"{SHELL_ALL_ARGUMENTS}\"").into());
                    words.push(script.into());
                    words.extend(arguments);
                }
                (SHELL_PROGRAM.into(), words)
            }
            Self::Shell { script, arguments } => (script.into(), arguments),
        }
    }
}

fn spawn_failure(
    role: ProgramRole,
    configured_by: &str,
    label: &str,
    error: &std::io::Error,
) -> Error {
    match error.kind() {
        ErrorKind::NotFound => Error::ProgramMissing {
            role,
            program: label.to_owned(),
            configured_by: configured_by.to_owned(),
        },
        _ => Error::Git { operation: PROGRAM_RUN_OPERATION, detail: error.to_string() },
    }
}

fn is_exec_format_error(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(libc::ENOEXEC)
}

struct PreparedSpawn {
    command: Command,
    stdout: DrainedOutput,
    stderr: DrainedOutput,
}

struct SpawnConfig<'a> {
    role: ProgramRole,
    force_index_file: bool,
    directory: &'a Path,
    environment: &'a [(&'static str, OsString)],
    has_input: bool,
    isolate: bool,
    stdout_limit: usize,
    stderr_limit: usize,
    merge_stdout_into_stderr: bool,
}

fn prepare_command(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    config: &SpawnConfig<'_>,
    mut command: Command,
) -> Result<PreparedSpawn, Error> {
    let failed = |error: std::io::Error| Error::Git {
        operation: PROGRAM_RUN_OPERATION,
        detail: error.to_string(),
    };
    if matches!(config.role, ProgramRole::RebaseExec) {
        crate::git_environment::scrub_repository_location_for_exec(&mut command, policy);
    } else {
        select_program_location(&mut command, repo, policy, config.force_index_file)?;
    }
    command.envs(config.environment.iter().map(|(key, value)| (*key, value.as_os_str())));
    command.current_dir(config.directory);
    let (stdout, stdout_stdio, stderr, stderr_stdio) = if config.merge_stdout_into_stderr {
        let (stderr, stderr_stdio, stdout_stdio) =
            DrainedOutput::new_merged(config.stderr_limit, true).map_err(failed)?;
        let (stdout, unused_stdio) = DrainedOutput::new(0, false).map_err(failed)?;
        drop(unused_stdio);
        (stdout, stdout_stdio, stderr, stderr_stdio)
    } else {
        let (stdout, stdout_stdio) =
            DrainedOutput::new(config.stdout_limit, true).map_err(failed)?;
        let (stderr, stderr_stdio) =
            DrainedOutput::new(config.stderr_limit, true).map_err(failed)?;
        (stdout, stdout_stdio, stderr, stderr_stdio)
    };
    command.stdout(stdout_stdio);
    command.stderr(stderr_stdio);
    command.stdin(if config.has_input { Stdio::piped() } else { Stdio::null() });
    if config.isolate {
        command.process_group(0);
    }
    silence_unattended_prompts(&mut command);
    Ok(PreparedSpawn { command, stdout, stderr })
}

pub(crate) fn run(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    program: Program<'_>,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
) -> Result<ProgramOutput, Error> {
    let Program {
        role,
        configured_by,
        invocation,
        directory,
        environment,
        input,
        limits,
        force_index_file,
        merge_stdout_into_stderr,
    } = program;
    let deadline_limit = limits.time.or_else(|| PROCESS_LIMIT.get());
    let stoppable = matches!(role, ProgramRole::Hook | ProgramRole::Signer);
    let stop_request = crate::git_environment::process_stop().filter(|_| stoppable);
    let isolate = checkpoint.is_some() || deadline_limit.is_some() || stop_request.is_some();
    let failed = |error: std::io::Error| Error::Git {
        operation: PROGRAM_RUN_OPERATION,
        detail: error.to_string(),
    };
    let label = invocation.label();
    if label.is_empty() {
        return Err(spawn_failure(role, &configured_by, &label, &ErrorKind::NotFound.into()));
    }
    let (executable, words) = invocation.words();
    let config = SpawnConfig {
        role,
        force_index_file,
        directory,
        environment: &environment,
        has_input: input.is_some(),
        isolate,
        stdout_limit: limits.stdout,
        stderr_limit: limits.stderr,
        merge_stdout_into_stderr,
    };
    let mut command = shared_types::child_environment::command(&executable);
    command.args(&words);
    let prepared = prepare_command(repo, policy, &config, command)?;
    let PreparedSpawn { mut command, mut stdout, mut stderr } = prepared;
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if is_exec_format_error(&error) => {
            let mut command = shared_types::child_environment::command(SHELL_PROGRAM);
            command.arg(&executable).args(&words);
            let retried = prepare_command(repo, policy, &config, command)?;
            let PreparedSpawn { mut command, stdout: retried_stdout, stderr: retried_stderr } =
                retried;
            stdout = retried_stdout;
            stderr = retried_stderr;
            command
                .spawn()
                .map_err(|retry_error| spawn_failure(role, &configured_by, &label, &retry_error))?
        }
        Err(error) => return Err(spawn_failure(role, &configured_by, &label, &error)),
    };
    let mut stdin = child.stdin.take();
    if let Some(pipe) = &stdin {
        rustix::fs::fcntl_setfl(pipe, rustix::fs::OFlags::NONBLOCK)
            .map_err(std::io::Error::from)
            .map_err(failed)?;
    }
    let mut input = input;
    let deadline = deadline_limit
        .map(|limit| crate::scan_checkpoint::deadline_only(limit, PROGRAM_RUN_OPERATION));
    let mut advance = || -> Result<Option<ExitStatus>, Error> {
        write_stdin(&mut stdin, &mut input).map_err(failed)?;
        let exited = child.try_wait().map_err(failed)?;
        stdout.drain().and_then(|()| stderr.drain()).map_err(failed)?;
        if exited.is_some() {
            return Ok(exited);
        }
        let stop_asked = stop_request.as_ref().is_some_and(|stop| stop.load(Ordering::Acquire));
        if stop_asked || process_cancelled() {
            return Err(Error::Git {
                operation: PROGRAM_RUN_OPERATION,
                detail: PROGRAM_CANCELLED.to_owned(),
            });
        }
        if matches!(role, ProgramRole::Signer) {
            crate::external_filter::cancellation()?;
        }
        if let Some(checkpoint) = checkpoint {
            checkpoint()?;
        }
        if let Some(deadline) = &deadline {
            deadline()?;
        }
        Ok(None)
    };
    let status = loop {
        match advance() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(CHILD_POLL_INTERVAL),
            Err(error) => {
                stop(&mut child, isolate);
                return Err(error);
            }
        }
    };
    let (stdout_bytes, stdout_exceeded) = stdout.finish();
    let (stderr_bytes, stderr_exceeded) = stderr.finish();
    if stdout_exceeded && matches!(role, ProgramRole::Signer | ProgramRole::MergeDriver) {
        return Err(Error::OutputLimitExceeded {
            operation: PROGRAM_RUN_OPERATION,
            limit: limits.stdout,
        });
    }
    if stderr_exceeded && matches!(role, ProgramRole::Signer | ProgramRole::MergeDriver) {
        return Err(Error::OutputLimitExceeded {
            operation: PROGRAM_RUN_OPERATION,
            limit: limits.stderr,
        });
    }
    Ok(ProgramOutput { status, stdout: stdout_bytes, stderr: stderr_bytes })
}

fn write_stdin(
    stdin: &mut Option<std::process::ChildStdin>,
    input: &mut Option<&[u8]>,
) -> std::io::Result<()> {
    while let (Some(writer), Some(bytes)) = (stdin.as_mut(), input.as_mut()) {
        if bytes.is_empty() {
            *stdin = None;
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
    Ok(())
}

fn stop(child: &mut Child, isolated: bool) {
    let stopped = if isolated {
        end_process_group(child)
    } else {
        child.kill().and_then(|()| child.wait()).map(drop)
    };
    if let Err(error) = stopped {
        tracing::warn!(%error, "a stopped program did not end cleanly");
    }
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
        rustix::fs::fcntl_setfl(&reader, rustix::fs::OFlags::NONBLOCK)
            .map_err(std::io::Error::from)?;
        Ok((
            Self { reader, bytes: Vec::new(), limit, exceeded: false, keep_tail },
            Stdio::from(writer),
        ))
    }

    fn new_merged(limit: usize, keep_tail: bool) -> std::io::Result<(Self, Stdio, Stdio)> {
        let (reader, writer) = std::io::pipe()?;
        rustix::fs::fcntl_setfl(&reader, rustix::fs::OFlags::NONBLOCK)
            .map_err(std::io::Error::from)?;
        let other_writer = writer.try_clone()?;
        Ok((
            Self { reader, bytes: Vec::new(), limit, exceeded: false, keep_tail },
            Stdio::from(writer),
            Stdio::from(other_writer),
        ))
    }

    fn content_budget(&self) -> usize {
        if self.keep_tail { self.limit.saturating_sub(1) } else { self.limit }
    }

    fn finish(mut self) -> (Vec<u8>, bool) {
        if self.keep_tail && self.exceeded {
            self.bytes.insert(self.content_budget() / 2, b'\n');
        }
        (self.bytes, self.exceeded)
    }

    fn drain(&mut self) -> std::io::Result<()> {
        let mut buffer = [0; OUTPUT_READ_BUFFER_BYTES];
        for _ in 0..OUTPUT_READS_PER_POLL {
            match self.reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    let budget = self.content_budget();
                    let retained = if self.keep_tail {
                        read
                    } else {
                        read.min(budget.saturating_sub(self.bytes.len()))
                    };
                    self.bytes.extend_from_slice(&buffer[..retained]);
                    self.exceeded |= retained < read;
                    if self.bytes.len() > budget {
                        let half = budget / 2;
                        self.bytes.drain(half..self.bytes.len() - (budget - half));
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

fn end_process_group(child: &mut Child) -> std::io::Result<()> {
    let group = Pid::from_child(child);
    signal_group(group, Signal::TERM);
    let grace = crate::scan_checkpoint::deadline_only(TERMINATION_GRACE, PROGRAM_RUN_OPERATION);
    while grace().is_ok() && (child.try_wait()?.is_none() || test_kill_process_group(group).is_ok())
    {
        thread::sleep(CHILD_POLL_INTERVAL);
    }
    signal_group(group, Signal::KILL);
    child.wait().map(drop)
}

fn signal_group(group: Pid, signal: Signal) {
    match kill_process_group(group, signal) {
        Ok(()) | Err(Errno::SRCH) => {}
        Err(error) => tracing::warn!(%error, "a timed out program group was not signalled"),
    }
}
