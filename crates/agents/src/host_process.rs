use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr, ChildStdout, Command};
use tokio::sync::mpsc;

const HOST_PROCESS_READ_BYTES: usize = 2_048;
const HOST_PROCESS_OUTPUT_UPDATES: usize = 8;
const HOST_PROCESS_NEW_GROUP: i32 = 0;
const HOST_PROCESS_AGENT: &str = "host-process";
const HOST_PROCESS_GROUP_STOP_OPERATION: &str = "host_process_group_stop";
const HOST_GROUP_KILL_BOUND: Duration = Duration::from_secs(2);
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
    let HostProcessIo { child, stdout, stderr } =
        spawn_host_process(program, arguments, directory, environment, own_group)?;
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
    pub stdout: ChildStdout,
    pub stderr: ChildStderr,
}

pub fn start_bounded_host_process_io(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
) -> Result<HostProcessIo> {
    spawn_host_process(program, arguments, directory, environment, true)
}

fn spawn_host_process(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
    own_group: bool,
) -> Result<HostProcessIo> {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(directory)
        .env_clear()
        .envs(environment)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if own_group {
        command.process_group(HOST_PROCESS_NEW_GROUP);
    }
    let mut child =
        command.spawn().map_err(|_| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "spawn"))?;
    let stdout =
        child.stdout.take().ok_or_else(|| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "stdout"))?;
    let stderr =
        child.stderr.take().ok_or_else(|| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "stderr"))?;
    Ok(HostProcessIo { child, stdout, stderr })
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

fn signal_group(group: Pid, signal: Signal) -> Result<()> {
    match kill_process_group(group, signal) {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, error)),
    }
}

pub fn group_is_empty(group: Pid) -> Result<bool> {
    match test_kill_process_group(group) {
        Err(rustix::io::Errno::SRCH) => Ok(true),
        Ok(()) => group_has_no_live_members(group),
        Err(error) => Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, error)),
    }
}

#[cfg(target_os = "linux")]
fn group_has_no_live_members(group: Pid) -> Result<bool> {
    let entries = std::fs::read_dir("/proc")
        .map_err(|error| fault(HOST_PROCESS_GROUP_STOP_OPERATION, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| fault(HOST_PROCESS_GROUP_STOP_OPERATION, error))?;
        if entry.file_name().to_string_lossy().parse::<u32>().is_err() {
            continue;
        }
        let stat = match std::fs::read_to_string(entry.path().join("stat")) {
            Ok(stat) => stat,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, error)),
        };
        let fields: Vec<_> = stat
            .rsplit_once(')')
            .ok_or_else(|| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "stat format"))?
            .1
            .split_whitespace()
            .collect();
        let [state, _parent, process_group, ..] = fields.as_slice() else {
            return Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, "stat fields"));
        };
        let process_group: i32 = process_group
            .parse()
            .map_err(|error| fault(HOST_PROCESS_GROUP_STOP_OPERATION, error))?;
        if process_group == group.as_raw_pid() && !matches!(*state, "Z" | "X") {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(not(target_os = "linux"))]
fn group_has_no_live_members(_group: Pid) -> Result<bool> {
    Ok(false)
}

pub struct ProcessGroupGuard {
    group: Option<Pid>,
}

impl ProcessGroupGuard {
    pub fn new(child: &Child) -> Result<Self> {
        Ok(Self { group: group_of(child)? })
    }

    pub async fn kill_now(&mut self, child: &mut Child) -> Result<()> {
        if let Some(group) = self.group {
            signal_group(group, Signal::KILL)?;
        }
        child.kill().await.map_err(|_| Error::ModelProviderLoginFailed)?;
        self.group = None;
        Ok(())
    }

    pub async fn stop_group(&mut self, child: &mut Child, grace: Duration) -> Result<bool> {
        let Some(group) = self.group else {
            return Ok(true);
        };
        signal_group(group, Signal::TERM)?;
        let mut deadline = tokio::time::Instant::now() + grace;
        let mut killed = false;
        loop {
            let _ = child
                .try_wait()
                .map_err(|error| fault(HOST_PROCESS_GROUP_STOP_OPERATION, error))?;
            if group_is_empty(group)? {
                self.group = None;
                return Ok(true);
            }
            if tokio::time::Instant::now() >= deadline {
                if killed {
                    return Ok(false);
                }
                signal_group(group, Signal::KILL)?;
                killed = true;
                deadline = tokio::time::Instant::now() + HOST_GROUP_KILL_BOUND;
            }
            tokio::time::sleep(HOST_GROUP_POLL_INTERVAL).await;
        }
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        if let Some(group) = self.group
            && let Err(error) = signal_group(group, Signal::KILL)
        {
            eprintln!("host process group kill failed: {error}");
        }
    }
}

const PATH_ENVIRONMENT: &str = "PATH";
const LOGIN_SHELL_ENVIRONMENT: &str = "SHELL";
const HOME_ENVIRONMENT: &str = "HOME";
const LOGIN_SHELL_FLAG: &str = "-l";
const LOGIN_SHELL_COMMAND_FLAG: &str = "-c";
const LOGIN_SHELL_PATH_COMMAND: &str = "printf '\\0%s\\0' \"$PATH\"";
const LOGIN_SHELL_PATH_TIMEOUT: Duration = Duration::from_secs(2);
const LOGIN_SHELL_PATH_MAX_BYTES: usize = 16_384;
const WELL_KNOWN_CLI_DIRECTORIES: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];
const HOME_CLI_DIRECTORIES: [&str; 5] =
    [".local/bin", ".claude/local", ".npm-global/bin", ".bun/bin", ".volta/bin"];
const EXECUTABLE_PERMISSION_MASK: u32 = 0o111;
static LOGIN_SHELL_PATH: OnceLock<Vec<PathBuf>> = OnceLock::new();

fn executable_file(path: &Path) -> bool {
    path.is_absolute()
        && std::fs::metadata(path).is_ok_and(|metadata| {
            metadata.is_file() && metadata.permissions().mode() & EXECUTABLE_PERMISSION_MASK != 0
        })
}

fn path_directories(path: Option<&std::ffi::OsStr>) -> Vec<PathBuf> {
    path.map(std::env::split_paths)
        .into_iter()
        .flatten()
        .filter(|directory| directory.is_absolute())
        .collect()
}

fn login_shell_directories()
-> std::result::Result<Vec<PathBuf>, shared_errors::GuestImageProbeFailure> {
    let Some(shell) = std::env::var_os(LOGIN_SHELL_ENVIRONMENT).map(PathBuf::from) else {
        return Ok(Vec::new());
    };
    let directory = std::env::current_dir().map_err(|error| error.kind())?;
    login_shell_directories_in(shell, directory, std::env::vars_os().collect())
}

fn login_shell_directories_in(
    shell: PathBuf,
    directory: PathBuf,
    environment: Vec<(OsString, OsString)>,
) -> std::result::Result<Vec<PathBuf>, shared_errors::GuestImageProbeFailure> {
    if !executable_file(&shell) {
        return Err(shared_errors::GuestImageProbeFailure::InvalidInput);
    }
    let output = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.kind())?;
        runtime.block_on(async move {
            tokio::time::timeout(LOGIN_SHELL_PATH_TIMEOUT, async move {
                let process = crate::start_bounded_host_process_stdout(
                    &shell,
                    &[LOGIN_SHELL_FLAG, LOGIN_SHELL_COMMAND_FLAG, LOGIN_SHELL_PATH_COMMAND],
                    &directory,
                    environment,
                )
                .map_err(|_| std::io::ErrorKind::Other)?;
                let mut child = process.child;
                let mut output = process.output;
                let mut captured = Vec::new();
                let mut status = None;
                let mut output_open = true;
                while status.is_none() || output_open {
                    tokio::select! {
                        exit = child.wait(), if status.is_none() => status = Some(exit.map_err(|error| error.kind())?),
                        chunk = output.recv(), if output_open => match chunk {
                            Some(Ok(bytes)) if bytes.len() <= LOGIN_SHELL_PATH_MAX_BYTES - captured.len() => captured.extend(bytes),
                            Some(Ok(_)) => return Err(std::io::ErrorKind::InvalidData),
                            Some(Err(_)) => return Err(std::io::ErrorKind::Other),
                            None => output_open = false,
                        },
                    }
                }
                if !status.is_some_and(|exit| exit.success()) {
                    return Err(std::io::ErrorKind::Other);
                }
                Ok(captured)
            })
            .await
            .map_err(|_| std::io::ErrorKind::TimedOut)?
        })
    })
    .join()
    .map_err(|_| std::io::ErrorKind::Other)??;
    let end = output.iter().rposition(|byte| *byte == 0).ok_or(std::io::ErrorKind::InvalidData)?;
    let start =
        output[..end].iter().rposition(|byte| *byte == 0).ok_or(std::io::ErrorKind::InvalidData)?;
    Ok(path_directories(Some(std::ffi::OsStr::from_bytes(&output[start + 1..end]))))
}

pub fn cli_search_paths_in(
    process_path: Option<&std::ffi::OsStr>,
    shell: &[PathBuf],
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut directories = path_directories(process_path);
    directories.extend_from_slice(shell);
    directories.extend(WELL_KNOWN_CLI_DIRECTORIES.map(PathBuf::from));
    if let Some(home) = home.filter(|path| path.is_absolute()) {
        directories.extend(HOME_CLI_DIRECTORIES.map(|directory| home.join(directory)));
    }
    directories
}

pub fn cli_search_paths() -> Result<Vec<PathBuf>> {
    let shell = match LOGIN_SHELL_PATH.get() {
        Some(shell) => shell,
        None => {
            let discovered =
                login_shell_directories().map_err(|failure| Error::MicroVmRefused {
                    stage: MicroVmStage::Preflight,
                    reason: MicroVmRefusal::LaunchPathDiscoveryFailed(failure),
                })?;
            LOGIN_SHELL_PATH.get_or_init(|| discovered)
        }
    };
    let home = std::env::var_os(HOME_ENVIRONMENT).map(PathBuf::from);
    Ok(cli_search_paths_in(std::env::var_os(PATH_ENVIRONMENT).as_deref(), shell, home.as_deref()))
}

pub fn cli_search_paths_without_shell() -> Vec<PathBuf> {
    let home = std::env::var_os(HOME_ENVIRONMENT).map(PathBuf::from);
    cli_search_paths_in(std::env::var_os(PATH_ENVIRONMENT).as_deref(), &[], home.as_deref())
}
