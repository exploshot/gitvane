use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use shared_errors::{Error, Result};
use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc;

const HOST_PROCESS_READ_BYTES: usize = 2_048;
const HOST_PROCESS_OUTPUT_UPDATES: usize = 8;
const HOST_PROCESS_NEW_GROUP: i32 = 0;
const HOST_PROCESS_AGENT: &str = "host-process";
const HOST_PROCESS_GROUP_STOP_OPERATION: &str = "host_process_group_stop";
const HOST_GROUP_POLL_INTERVAL: Duration = Duration::from_millis(20);

pub struct HostProcess {
    pub child: Child,
    pub output: mpsc::Receiver<Result<Vec<u8>>>,
}

pub fn start_bounded_host_process(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
) -> Result<HostProcess> {
    start_bounded_host_process_with_output(program, arguments, directory, environment, true, true)
}

pub fn start_bounded_host_process_stdout(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
) -> Result<HostProcess> {
    start_bounded_host_process_with_output(program, arguments, directory, environment, false, false)
}

fn start_bounded_host_process_with_output(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
    include_stderr: bool,
    own_group: bool,
) -> Result<HostProcess> {
    let mut command = Command::new(program);
    command.args(arguments).current_dir(directory).env_clear().envs(environment);
    if own_group {
        command.process_group(HOST_PROCESS_NEW_GROUP);
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = command.spawn().map_err(|_| Error::ModelProviderLoginUnavailable)?;
    let stdout = child.stdout.take().ok_or(Error::ModelProviderLoginFailed)?;
    let stderr = child.stderr.take().ok_or(Error::ModelProviderLoginFailed)?;
    let (sender, output) = mpsc::channel(HOST_PROCESS_OUTPUT_UPDATES);
    let readers: Vec<Box<dyn tokio::io::AsyncRead + Unpin + Send>> = if include_stderr {
        vec![Box::new(stdout), Box::new(stderr)]
    } else {
        tokio::spawn(async move {
            let mut stderr = stderr;
            if let Err(error) = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await {
                eprintln!("host process stderr drain failed: {error}");
            }
        });
        vec![Box::new(stdout)]
    };
    for mut reader in readers {
        let sender = sender.clone();
        tokio::spawn(async move {
            let mut buffer = [0_u8; HOST_PROCESS_READ_BYTES];
            loop {
                match reader.read(&mut buffer).await {
                    Ok(0) => break,
                    Ok(count) => {
                        if sender.send(Ok(buffer[..count].to_vec())).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => {
                        if sender.send(Err(Error::ModelProviderLoginFailed)).await.is_err() {
                            break;
                        }
                        break;
                    }
                }
            }
        });
    }
    drop(sender);
    Ok(HostProcess { child, output })
}

pub struct HostProcessIo {
    pub child: Child,
    pub stdin: Option<ChildStdin>,
    pub stdout: ChildStdout,
    pub stderr: ChildStderr,
}

pub fn start_bounded_host_process_io(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
    with_stdin: bool,
) -> Result<HostProcessIo> {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(directory)
        .env_clear()
        .envs(environment)
        .process_group(HOST_PROCESS_NEW_GROUP)
        .stdin(if with_stdin { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child =
        command.spawn().map_err(|_| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "spawn"))?;
    let stdin = child.stdin.take();
    let stdout =
        child.stdout.take().ok_or_else(|| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "stdout"))?;
    let stderr =
        child.stderr.take().ok_or_else(|| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "stderr"))?;
    Ok(HostProcessIo { child, stdin, stdout, stderr })
}

pub async fn deliver_stdin(stdin: Option<ChildStdin>, bytes: Vec<u8>) -> Result<()> {
    let Some(mut stdin) = stdin else {
        return Ok(());
    };
    if !bytes.is_empty() {
        stdin
            .write_all(&bytes)
            .await
            .map_err(|_| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "stdin write"))?;
    }
    stdin.shutdown().await.map_err(|_| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "stdin close"))
}

fn fault(operation: &'static str, detail: impl std::fmt::Display) -> Error {
    Error::Agent { agent: HOST_PROCESS_AGENT.to_owned(), operation, detail: detail.to_string() }
}

fn group_of(child: &Child) -> Result<Option<Pid>> {
    child
        .id()
        .map(|raw| {
            i32::try_from(raw).ok().and_then(Pid::from_raw).ok_or(Error::ModelProviderLoginFailed)
        })
        .transpose()
}

fn kill_group(group: Pid) -> Result<()> {
    match kill_process_group(group, Signal::KILL) {
        Ok(()) | Err(rustix::io::Errno::SRCH | rustix::io::Errno::PERM) => Ok(()),
        Err(_) => Err(Error::ModelProviderLoginFailed),
    }
}

fn request_group_term(group: Pid) -> Result<()> {
    match kill_process_group(group, Signal::TERM) {
        Ok(()) | Err(rustix::io::Errno::SRCH | rustix::io::Errno::PERM) => Ok(()),
        Err(_) => Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, "term")),
    }
}

pub fn group_is_empty(group: Pid) -> Result<bool> {
    match test_kill_process_group(group) {
        Err(rustix::io::Errno::SRCH) => Ok(true),
        Ok(()) => Ok(false),
        Err(_) => Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, "test")),
    }
}

pub fn stop_group_blocking(group: Pid, grace: Duration) -> Result<bool> {
    request_group_term(group)?;
    let deadline = std::time::Instant::now() + grace;
    loop {
        if group_is_empty(group)? {
            return Ok(true);
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(HOST_GROUP_POLL_INTERVAL);
    }
    kill_group(group)?;
    std::thread::sleep(HOST_GROUP_POLL_INTERVAL);
    group_is_empty(group)
}

pub struct ProcessGroupGuard {
    group: Option<Pid>,
}

impl ProcessGroupGuard {
    pub fn new(child: &Child) -> Result<Self> {
        Ok(Self { group: group_of(child)? })
    }

    pub fn group(&self) -> Option<Pid> {
        self.group
    }

    pub fn mark_confirmed_empty(&mut self) {
        self.group = None;
    }

    pub async fn kill_now(&mut self, child: &mut Child) -> Result<()> {
        if let Some(group) = self.group {
            kill_group(group)?;
        }
        child.kill().await.map_err(|_| Error::ModelProviderLoginFailed)?;
        self.group = None;
        Ok(())
    }

    pub async fn stop_group(&mut self, child: &mut Child, grace: Duration) -> Result<bool> {
        let Some(group) = self.group else {
            return Ok(true);
        };
        request_group_term(group)?;
        let deadline = tokio::time::Instant::now() + grace;
        loop {
            let _ =
                child.try_wait().map_err(|_| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "wait"))?;
            if group_is_empty(group)? {
                self.group = None;
                return Ok(true);
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(HOST_GROUP_POLL_INTERVAL).await;
        }
        kill_group(group)?;
        match child.wait().await {
            Ok(_) | Err(_) => {}
        }
        let empty = group_is_empty(group)?;
        if empty {
            self.group = None;
        }
        Ok(empty)
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        if let Some(group) = self.group
            && let Err(error) = kill_group(group)
        {
            eprintln!("host process group kill failed: {error}");
        }
    }
}
