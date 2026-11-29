use crate::GlobalArgs;
use crate::output::write_output;
use crate::reply::{EXIT_SUCCESS, Failure, Output, Reply, to_value};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use serde::Serialize;
use serde_json::Value;
use shared_errors::Error;
use std::ffi::OsString;
use std::future::Future;
use std::io::Read;
use std::process::Command;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use workspace_runtime::repository_lease_admin::{
    RepositoryLeaseState, RepositoryLeaseView, break_repository_lease, hold_repository_lease,
    inspect_live_worktree_leases, inspect_repository_lease,
};
use workspace_runtime::repository_leases::{
    HANDOFF_COMMON_ENV, HANDOFF_FD_ENV, HANDOFF_FENCE_ENV, RepositoryLeaseHandoff,
};

const LIST_ABOUT: &str = "Show the lease held on this repository, if any";
const TAKE_ABOUT: &str = "Hold this repository's lease until stdin closes or a command exits";
const BREAK_ABOUT: &str = "Forcibly break a lease by id";
const LIST_COMMAND: &str = "lease.list";
const TAKE_COMMAND: &str = "lease.take";
const BREAK_COMMAND: &str = "lease.break";
const RELEASE_COMMAND: &str = "lease.release";
const STDIN_WAIT_OPERATION: &str = "cli_lease_take_stdin_wait";
const CHILD_OPERATION: &str = "cli_lease_take_child";
const CHILD_MISSING: &str = "lease child command is missing";
const CHILD_FAILED: &str = "lease child command failed";
const CHILD_STDOUT_PIPE_MISSING: &str = "child stdout pipe is missing";
const CHILD_STDERR_PIPE_MISSING: &str = "child stderr pipe is missing";
const CHILD_SETUP_OPERATION: &str = "cli_child_setup";
pub const STDIN_DRAIN_BUFFER_BYTES: usize = 8_192;
pub const MAX_CHILD_OUTPUT_BYTES: usize = 65_536;
const CHILD_OUTPUT_READ_BYTES: usize = 8_192;
const CHILD_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
#[cfg(unix)]
const SIGNAL_EXIT_BASE: i32 = 128;

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum LeaseCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = TAKE_ABOUT)]
    Take {
        #[arg(help = "Owner label for the lease", long, value_parser = crate::parse_text)]
        owner: String,
        #[arg(help = "Task label for the lease", long, value_parser = crate::parse_text)]
        task: String,
        #[arg(help = "Command to run while holding the lease", last = true, num_args = 1.., value_name = "COMMAND")]
        command: Vec<OsString>,
    },
    #[command(about = BREAK_ABOUT)]
    Break {
        #[arg(help = "Lease ID to break", value_parser = crate::parse_text)]
        lease_id: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LeaseRecord {
    #[serde(flatten)]
    lease: RepositoryLeaseView,
    #[serde(skip_serializing_if = "Option::is_none")]
    command_reply: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    child: Option<ChildRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_failure: Option<Value>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChildRecord {
    exit_code: u8,
    stdout: String,
    stderr: String,
    stdout_truncated: bool,
    stderr_truncated: bool,
}

#[derive(Clone, Default)]
struct ChildOutput {
    bytes: Vec<u8>,
    truncated: bool,
}

enum ChildStream {
    Stdout,
    Stderr,
}

#[derive(Debug, Serialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase")]
enum LeaseResult {
    Leases(Vec<RepositoryLeaseView>),
    Lease(Box<LeaseRecord>),
}

pub async fn run(
    command: LeaseCommand,
    target: &Target,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    match command {
        LeaseCommand::List => list(target).await,
        LeaseCommand::Take { owner, task, command } => {
            take(target, &owner, &task, command, global).await
        }
        LeaseCommand::Break { lease_id } => break_lease(target, &lease_id).await,
    }
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let local = target.local()?;
    let admission = local.admission()?;
    let mut leases: Vec<RepositoryLeaseView> =
        inspect_repository_lease(local.scope(), Arc::clone(&admission))?.into_iter().collect();
    leases.extend(inspect_live_worktree_leases(local.scope(), admission)?);
    let result = LeaseResult::Leases(leases.clone());
    Output::new(LIST_COMMAND, &result, views::leases(&leases))
}

async fn break_lease(target: &Target, lease_id: &str) -> Result<Output, Failure> {
    let local = target.local()?;
    let admission = local.admission()?;
    let view = break_repository_lease(local.scope(), admission, lease_id)?;
    let result = LeaseResult::Lease(Box::new(LeaseRecord {
        lease: view.clone(),
        command_reply: None,
        child: None,
        release_failure: None,
    }));
    Output::new(BREAK_COMMAND, &result, views::leases(std::slice::from_ref(&view)))
}

async fn take(
    target: &Target,
    owner: &str,
    task: &str,
    command: Vec<OsString>,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    let local = target.local()?;
    let admission = local.admission()?;
    let hold = hold_repository_lease(local.scope(), admission, owner, task)?;
    let view = hold.view().clone();
    if command.is_empty() {
        let result = LeaseResult::Lease(Box::new(LeaseRecord {
            lease: view.clone(),
            command_reply: None,
            child: None,
            release_failure: None,
        }));
        let output =
            Output::new(TAKE_COMMAND, &result, views::leases(std::slice::from_ref(&view)))?;
        let waited = match write_early(&output, global.json) {
            Ok(()) => wait_for_stdin_eof().await,
            Err(error) => Err(error),
        };
        Failure::settle(waited.map_err(Failure::from), hold.release())?;
        return released(view, None, None);
    }
    let outcome = match hold.handoff() {
        Ok(handoff) => run_child(command, &handoff, global.json),
        Err(error) => Err(error),
    };
    let release = hold.release();
    let child = outcome.map_err(Failure::from)?;
    let exit_code = child.exit_code;
    let release_failure = match &release {
        Ok(()) => None,
        Err(error) => Some(serde_json::json!({
            "status": "failure",
            "code": error.code(),
            "class": error.class().as_str(),
            "message": error.to_string()
        })),
    };
    let mut output = lease_output(view, None, Some(child), release_failure, release.is_ok())?;
    let child_failure = (exit_code != EXIT_SUCCESS).then(|| {
        Failure::from(Error::Repo {
            operation: CHILD_OPERATION,
            path: None,
            detail: format!("{CHILD_FAILED} with exit status {exit_code}"),
        })
    });
    let failure = match (child_failure, release) {
        (Some(primary), Err(cleanup)) => {
            Some(Failure::Settlement { primary: Box::new(primary), cleanup: Box::new(cleanup) })
        }
        (Some(primary), Ok(())) => Some(primary),
        (None, Err(cleanup)) => Some(cleanup.into()),
        (None, Ok(())) => None,
    };
    if let Some(failure) = failure {
        output = output.with_partial_failure(failure);
    }
    if exit_code == EXIT_SUCCESS { Ok(output) } else { Ok(output.with_exit_status(exit_code)) }
}

pub(crate) async fn take_in_process<F, Fut>(
    target: &Target,
    owner: &str,
    task: &str,
    nested: F,
) -> Result<Output, Failure>
where
    F: FnOnce(Arc<RepositoryLeaseHandoff>) -> Fut,
    Fut: Future<Output = Result<Output, Failure>>,
{
    let local = target.local()?;
    let admission = local.admission()?;
    let hold = hold_repository_lease(local.scope(), admission, owner, task)?;
    let view = hold.view().clone();
    let outcome = match hold.in_process_handoff() {
        Ok(handoff) => nested(Arc::new(handoff)).await,
        Err(error) => Err(error.into()),
    };
    let output = Failure::settle(outcome, hold.release())?;
    let reply = to_value(&Reply::from_output(&output))?;
    Ok(released(view, Some(reply), None)?.inherit_outcome(output))
}

fn released(
    view: RepositoryLeaseView,
    command_reply: Option<Value>,
    child: Option<ChildRecord>,
) -> Result<Output, Failure> {
    lease_output(view, command_reply, child, None, true)
}

fn lease_output(
    view: RepositoryLeaseView,
    command_reply: Option<Value>,
    child: Option<ChildRecord>,
    release_failure: Option<Value>,
    release_succeeded: bool,
) -> Result<Output, Failure> {
    let lease = if release_succeeded {
        RepositoryLeaseView { state: RepositoryLeaseState::Released, ..view }
    } else {
        view
    };
    let text = views::leases(std::slice::from_ref(&lease));
    Output::new(
        RELEASE_COMMAND,
        &LeaseResult::Lease(Box::new(LeaseRecord { lease, command_reply, child, release_failure })),
        text,
    )
}

fn run_child(
    command: Vec<OsString>,
    handoff: &RepositoryLeaseHandoff,
    json: bool,
) -> Result<ChildRecord, Error> {
    let mut arguments = command.into_iter();
    let program =
        arguments.next().ok_or_else(|| Error::Validation { reason: CHILD_MISSING.to_owned() })?;
    let mut child = Command::new(program);
    child
        .args(arguments)
        .env(HANDOFF_FD_ENV, handoff.descriptor().to_string())
        .env(HANDOFF_FENCE_ENV, handoff.fence().to_string())
        .env(HANDOFF_COMMON_ENV, handoff.common());
    if json {
        let mut process = child
            .stdin(Stdio::inherit())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| Error::Repo {
                operation: CHILD_OPERATION,
                path: None,
                detail: error.to_string(),
            })?;
        let (stdout, stderr) = with_child_setup(&mut process, |process| {
            let stdout = process.stdout.take().ok_or_else(|| Error::Repo {
                operation: CHILD_OPERATION,
                path: None,
                detail: CHILD_STDOUT_PIPE_MISSING.to_owned(),
            })?;
            let stderr = process.stderr.take().ok_or_else(|| Error::Repo {
                operation: CHILD_OPERATION,
                path: None,
                detail: CHILD_STDERR_PIPE_MISSING.to_owned(),
            })?;
            set_nonblocking(&stdout)?;
            set_nonblocking(&stderr)?;
            Ok((stdout, stderr))
        })?;
        let stdout_output = Arc::new(Mutex::new(ChildOutput::default()));
        let stderr_output = Arc::new(Mutex::new(ChildOutput::default()));
        let stop_readers = Arc::new(AtomicBool::new(false));
        let (completion, completed) = mpsc::channel();
        let stdout_capture = Arc::clone(&stdout_output);
        let stdout_stop = Arc::clone(&stop_readers);
        let stdout_completion = completion.clone();
        let stdout_reader = std::thread::spawn(move || {
            let result = read_child_output(stdout, stdout_capture, stdout_stop);
            let _ = stdout_completion.send((ChildStream::Stdout, result));
        });
        let stderr_capture = Arc::clone(&stderr_output);
        let stderr_stop = Arc::clone(&stop_readers);
        let stderr_reader = std::thread::spawn(move || {
            let result = read_child_output(stderr, stderr_capture, stderr_stop);
            let _ = completion.send((ChildStream::Stderr, result));
        });
        let status = process.wait().map_err(child_io_error)?;
        let deadline = Instant::now() + CHILD_DRAIN_TIMEOUT;
        let mut stdout_complete = false;
        let mut stderr_complete = false;
        let mut drain_timed_out = false;
        let mut completed_readers = 0;
        let mut reader_error = None;
        while completed_readers < 2 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match completed.recv_timeout(remaining) {
                Ok((stream, result)) => {
                    let complete = match result {
                        Ok(complete) => complete,
                        Err(error) => {
                            stop_readers.store(true, Ordering::Release);
                            reader_error = Some(child_io_error(error));
                            false
                        }
                    };
                    completed_readers += 1;
                    match stream {
                        ChildStream::Stdout => stdout_complete = complete,
                        ChildStream::Stderr => stderr_complete = complete,
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    drain_timed_out = true;
                    break;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(child_thread_error()),
            }
        }
        if drain_timed_out {
            stop_readers.store(true, Ordering::Release);
        }
        while completed_readers < 2 {
            match completed.recv() {
                Ok((stream, result)) => {
                    let complete = match result {
                        Ok(complete) => complete,
                        Err(error) => {
                            reader_error = Some(child_io_error(error));
                            false
                        }
                    };
                    completed_readers += 1;
                    match stream {
                        ChildStream::Stdout => stdout_complete = complete,
                        ChildStream::Stderr => stderr_complete = complete,
                    }
                }
                Err(_) => return Err(child_thread_error()),
            }
        }
        stdout_reader.join().map_err(|_| child_thread_error())?;
        stderr_reader.join().map_err(|_| child_thread_error())?;
        if let Some(error) = reader_error {
            return Err(error);
        }
        let stdout = stdout_output.lock().map_err(|_| child_thread_error())?.clone();
        let stderr = stderr_output.lock().map_err(|_| child_thread_error())?.clone();
        Ok(ChildRecord {
            exit_code: child_exit_code(status)?,
            stdout: String::from_utf8_lossy(&stdout.bytes).into_owned(),
            stderr: String::from_utf8_lossy(&stderr.bytes).into_owned(),
            stdout_truncated: stdout.truncated || !stdout_complete,
            stderr_truncated: stderr.truncated || !stderr_complete,
        })
    } else {
        let status = child.status().map_err(|error| Error::Repo {
            operation: CHILD_OPERATION,
            path: None,
            detail: error.to_string(),
        })?;
        Ok(ChildRecord {
            exit_code: child_exit_code(status)?,
            stdout: String::new(),
            stderr: String::new(),
            stdout_truncated: false,
            stderr_truncated: false,
        })
    }
}

#[doc(hidden)]
pub fn with_child_setup<T>(
    process: &mut std::process::Child,
    setup: impl FnOnce(&mut std::process::Child) -> Result<T, Error>,
) -> Result<T, Error> {
    match setup(process) {
        Ok(value) => Ok(value),
        Err(primary) => {
            let kill = process.kill().map_err(child_io_error);
            let wait = process.wait().map_err(child_io_error);
            match (kill, wait) {
                (_, Ok(_)) => Err(primary),
                (Ok(()), Err(cleanup)) => Err(Error::LeaseSettlement {
                    operation: CHILD_SETUP_OPERATION,
                    primary: Box::new(primary),
                    cleanup: Box::new(cleanup),
                }),
                (Err(kill), Err(wait)) => Err(Error::LeaseSettlement {
                    operation: CHILD_SETUP_OPERATION,
                    primary: Box::new(primary),
                    cleanup: Box::new(Error::LeaseSettlement {
                        operation: CHILD_SETUP_OPERATION,
                        primary: Box::new(kill),
                        cleanup: Box::new(wait),
                    }),
                }),
            }
        }
    }
}

const CHILD_OUTPUT_POLL_INTERVAL: Duration = Duration::from_millis(1);

#[cfg(unix)]
fn set_nonblocking(pipe: &impl std::os::fd::AsRawFd) -> Result<(), Error> {
    let descriptor = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(descriptor, libc::F_GETFL) };
    if flags < 0 {
        return Err(child_io_error(std::io::Error::last_os_error()));
    }
    if unsafe { libc::fcntl(descriptor, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(child_io_error(std::io::Error::last_os_error()));
    }
    Ok(())
}

fn read_child_output(
    mut pipe: impl Read,
    output: Arc<Mutex<ChildOutput>>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<bool> {
    let mut chunk = [0; CHILD_OUTPUT_READ_BYTES];
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        let count = match pipe.read(&mut chunk) {
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if stop.load(Ordering::Acquire) {
                    return Ok(false);
                }
                std::thread::sleep(CHILD_OUTPUT_POLL_INTERVAL);
                continue;
            }
            Err(error) => return Err(error),
        };
        if count == 0 {
            return Ok(true);
        }
        let mut capture = output.lock().map_err(|_| std::io::Error::other(CHILD_FAILED))?;
        let available = MAX_CHILD_OUTPUT_BYTES.saturating_sub(capture.bytes.len());
        let retained = count.min(available);
        capture.bytes.extend_from_slice(&chunk[..retained]);
        capture.truncated |= retained < count;
    }
}

fn child_io_error(error: std::io::Error) -> Error {
    Error::Repo { operation: CHILD_OPERATION, path: None, detail: error.to_string() }
}

fn child_thread_error() -> Error {
    Error::Repo {
        operation: CHILD_OPERATION,
        path: None,
        detail: "child output reader stopped unexpectedly".to_owned(),
    }
}

fn child_exit_code(status: ExitStatus) -> Result<u8, Error> {
    if let Some(code) = status.code() {
        return u8::try_from(code).map_err(|error| Error::Repo {
            operation: CHILD_OPERATION,
            path: None,
            detail: error.to_string(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return u8::try_from(SIGNAL_EXIT_BASE + signal).map_err(|error| Error::Repo {
                operation: CHILD_OPERATION,
                path: None,
                detail: error.to_string(),
            });
        }
    }
    Err(Error::Repo { operation: CHILD_OPERATION, path: None, detail: status.to_string() })
}

fn write_early(output: &Output, json: bool) -> Result<(), Error> {
    if json {
        let line = format!("{}\n", Reply::from_output(output).to_json()?);
        write_output(std::io::stdout().lock(), line)
    } else {
        write_output(std::io::stdout().lock(), &output.text)
    }
}

async fn wait_for_stdin_eof() -> Result<(), Error> {
    let mut stdin = tokio::io::stdin();
    let mut buffer = [0; STDIN_DRAIN_BUFFER_BYTES];
    loop {
        let bytes_read = stdin.read(&mut buffer).await.map_err(|error| Error::Repo {
            operation: STDIN_WAIT_OPERATION,
            path: None,
            detail: error.to_string(),
        })?;
        if bytes_read == 0 {
            return Ok(());
        }
    }
}
