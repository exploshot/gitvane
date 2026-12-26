use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock, mpsc as std_mpsc};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc;

const HOST_PROCESS_READ_BYTES: usize = 2_048;
const HOST_PROCESS_OUTPUT_UPDATES: usize = 8;
const HOST_PROCESS_NEW_GROUP: i32 = 0;
const HOST_PROCESS_AGENT: &str = "host-process";
const HOST_PROCESS_GROUP_STOP_OPERATION: &str = "host_process_group_stop";
const HOST_GROUP_KILL_BOUND: Duration = Duration::from_secs(2);
#[cfg(target_os = "linux")]
const HOST_STAT_THREAD_COUNT_INDEX: usize = 17;
#[cfg(target_os = "macos")]
const HOST_GROUP_MEMBERS_MAX: usize = 4_096;
#[cfg(target_os = "macos")]
const HOST_PROCESS_ARGUMENTS_MAX_BYTES: usize = 1_048_576;
const HOST_GROUP_POLL_INTERVAL: Duration = Duration::from_millis(200);
const HOST_RUN_SPAWNER_NAME: &str = "gitvane-host-run-spawner";

type HostRunSpawn = Box<dyn FnOnce() + Send>;

static HOST_RUN_SPAWNER: Mutex<Option<std_mpsc::Sender<HostRunSpawn>>> = Mutex::new(None);

pub struct HostProcess {
    pub child: Child,
    pub output: mpsc::Receiver<Result<Vec<u8>>>,
}

pub fn start_bounded_host_process(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
    own_group: bool,
) -> Result<HostProcess> {
    let command = host_command(program, arguments, directory, environment, own_group);
    let HostProcessIo { child, stdout, stderr, .. } = start_host_command(command, Vec::new())?;
    let (sender, output) = mpsc::channel(HOST_PROCESS_OUTPUT_UPDATES);
    let readers: Vec<Box<dyn tokio::io::AsyncRead + Unpin + Send>> = if own_group {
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
                        drop(sender.send(Err(Error::ModelProviderLoginFailed)).await);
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
    pub input: Option<(ChildStdin, Vec<u8>)>,
    pub stdout: ChildStdout,
    pub stderr: ChildStderr,
}

pub(crate) fn spawn_host_run(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
    input: Vec<u8>,
) -> Result<HostProcessIo> {
    let mut command = host_command(program, arguments, directory, environment, true);
    if !input.is_empty() {
        command.stdin(Stdio::piped());
    }
    #[cfg(target_os = "linux")]
    let command = end_with_this_program(command);
    let runtime =
        tokio::runtime::Handle::try_current().map_err(|_| Error::ModelProviderLoginUnavailable)?;
    let (reply, started) = std_mpsc::channel();
    host_run_spawner()?
        .send(Box::new(move || {
            let _runtime = runtime.enter();
            drop(reply.send(start_host_command(command, input)));
        }))
        .map_err(|_| Error::ModelProviderLoginUnavailable)?;
    started.recv().map_err(|_| Error::ModelProviderLoginUnavailable)?
}

fn host_run_spawner() -> Result<std_mpsc::Sender<HostRunSpawn>> {
    let mut spawner = HOST_RUN_SPAWNER.lock().map_err(|_| Error::ModelProviderLoginUnavailable)?;
    if let Some(sender) = spawner.as_ref() {
        return Ok(sender.clone());
    }
    let (sender, spawns) = std_mpsc::channel::<HostRunSpawn>();
    std::thread::Builder::new()
        .name(HOST_RUN_SPAWNER_NAME.to_owned())
        .spawn(move || {
            for spawn in spawns {
                spawn();
            }
        })
        .map_err(|_| Error::ModelProviderLoginUnavailable)?;
    *spawner = Some(sender.clone());
    Ok(sender)
}

#[cfg(target_os = "linux")]
fn end_with_this_program(mut command: Command) -> Command {
    let parent = unsafe { libc::getpid() };
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
            }
            Ok(())
        });
    }
    command
}

fn host_command(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
    own_group: bool,
) -> Command {
    let mut command = Command::from(shared_types::child_environment::command(program));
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
    command
}

fn start_host_command(mut command: Command, input: Vec<u8>) -> Result<HostProcessIo> {
    let mut child = command.spawn().map_err(|_| Error::ModelProviderLoginUnavailable)?;
    let input = child.stdin.take().map(|stdin| (stdin, input));
    let stdout = child.stdout.take().ok_or(Error::ModelProviderLoginFailed)?;
    let stderr = child.stderr.take().ok_or(Error::ModelProviderLoginFailed)?;
    Ok(HostProcessIo { child, input, stdout, stderr })
}

fn fault(operation: &'static str, detail: impl std::fmt::Display) -> Error {
    Error::Agent { agent: HOST_PROCESS_AGENT.to_owned(), operation, detail: detail.to_string() }
}

fn signal_group(group: Pid, signal: Signal) -> Result<()> {
    match kill_process_group(group, signal) {
        Ok(()) | Err(rustix::io::Errno::SRCH | rustix::io::Errno::PERM) => Ok(()),
        Err(error) => Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, error)),
    }
}

pub fn group_is_empty(group: Pid) -> Result<bool> {
    match test_kill_process_group(group) {
        Err(rustix::io::Errno::SRCH) => Ok(true),
        Err(rustix::io::Errno::PERM) => Ok(false),
        Ok(()) => group_has_no_live_members(group),
        Err(error) => Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, error)),
    }
}

#[cfg(target_os = "linux")]
fn group_has_no_live_members(group: Pid) -> Result<bool> {
    let members = group_members(group)?;
    for process in &members {
        let stat = match std::fs::read_to_string(format!("/proc/{process}/stat")) {
            Ok(stat) => stat,
            Err(error) if matches!(error.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => {
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return Ok(false),
            Err(error) => return Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, error)),
        };
        let fields: Vec<_> = stat
            .rsplit_once(')')
            .ok_or_else(|| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "stat format"))?
            .1
            .split_whitespace()
            .collect();
        let [state, ..] = fields.as_slice() else {
            return Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, "stat fields"));
        };
        let threads: u32 = fields
            .get(HOST_STAT_THREAD_COUNT_INDEX)
            .ok_or_else(|| fault(HOST_PROCESS_GROUP_STOP_OPERATION, "stat threads"))?
            .parse()
            .map_err(|error| fault(HOST_PROCESS_GROUP_STOP_OPERATION, error))?;
        if !matches!(*state, "Z" | "X") || threads > 1 {
            return Ok(false);
        }
    }
    Ok(!members.is_empty())
}

#[cfg(target_os = "linux")]
fn group_members(group: Pid) -> Result<Vec<i32>> {
    let entries = std::fs::read_dir("/proc")
        .map_err(|error| fault(HOST_PROCESS_GROUP_STOP_OPERATION, error))?;
    let mut members = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| fault(HOST_PROCESS_GROUP_STOP_OPERATION, error))?;
        let Ok(process) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        match rustix::process::getpgid(Pid::from_raw(process)) {
            Ok(member) if member == group => members.push(process),
            Ok(_) | Err(rustix::io::Errno::SRCH | rustix::io::Errno::PERM) => {}
            Err(error) => return Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, error)),
        }
    }
    Ok(members)
}

#[cfg(target_os = "macos")]
fn group_members(group: Pid) -> Result<Vec<i32>> {
    let mut members = vec![0_i32; HOST_GROUP_MEMBERS_MAX];
    let size = std::mem::size_of_val(members.as_slice()) as libc::c_int;
    let listed = unsafe {
        libc::proc_listpgrppids(group.as_raw_nonzero().get(), members.as_mut_ptr().cast(), size)
    };
    let listed = usize::try_from(listed)
        .map_err(|_| fault(HOST_PROCESS_GROUP_STOP_OPERATION, std::io::Error::last_os_error()))?;
    members.truncate(listed);
    Ok(members)
}

#[cfg(target_os = "linux")]
fn process_environment(process: i32) -> std::io::Result<Vec<u8>> {
    std::fs::read(format!("/proc/{process}/environ"))
}

#[cfg(target_os = "macos")]
fn process_environment(process: i32) -> std::io::Result<Vec<u8>> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, process];
    let mut arguments = vec![0_u8; HOST_PROCESS_ARGUMENTS_MAX_BYTES];
    let mut size = arguments.len();
    let status = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            name.len() as libc::c_uint,
            arguments.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return Err(std::io::Error::last_os_error());
    }
    arguments.truncate(size);
    Ok(arguments)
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
        let group = child
            .id()
            .map(|raw| {
                i32::try_from(raw)
                    .ok()
                    .and_then(Pid::from_raw)
                    .ok_or(Error::ModelProviderLoginFailed)
            })
            .transpose()?;
        Ok(Self { group })
    }

    pub async fn kill_now(&mut self, child: &mut Child) -> Result<()> {
        if let Some(group) = self.group {
            match kill_process_group(group, Signal::KILL) {
                Ok(()) | Err(rustix::io::Errno::SRCH | rustix::io::Errno::PERM) => {}
                Err(_) => return Err(Error::ModelProviderLoginFailed),
            }
        }
        child.kill().await.map_err(|_| Error::ModelProviderLoginFailed)?;
        self.group = None;
        Ok(())
    }

    pub async fn stop_group(&mut self, child: &mut Child, grace: Duration) -> Result<bool> {
        let Some(group) = self.group else {
            return Ok(true);
        };
        let stopped = terminate_group(group, Some(child), grace).await?;
        if stopped {
            self.group = None;
        }
        Ok(stopped)
    }
}

pub(crate) async fn group_settled(group: Pid) -> Result<bool> {
    tokio::task::spawn_blocking(move || group_is_empty(group))
        .await
        .map_err(|error| fault(HOST_PROCESS_GROUP_STOP_OPERATION, error))?
}

pub(crate) async fn end_leftover_group(
    group: Pid,
    marker: String,
    grace: Duration,
) -> Result<Option<bool>> {
    if group_settled(group).await? {
        return Ok(Some(false));
    }
    let members = group_members(group)?;
    if members.is_empty() && group_settled(group).await? {
        return Ok(Some(false));
    }
    let ours = group != rustix::process::getpgrp()
        && members.iter().any(|member| {
            process_environment(*member).is_ok_and(|environment| {
                environment.split(|byte| *byte == 0).any(|entry| entry == marker.as_bytes())
            })
        });
    if !ours {
        let detail = format!("processes {members:?} still run and may not belong to the run");
        return Err(fault(HOST_PROCESS_GROUP_STOP_OPERATION, detail));
    }
    Ok(terminate_group(group, None, grace).await?.then_some(true))
}

pub(crate) async fn stop_orphaned_process_group(group: Pid, grace: Duration) -> Result<bool> {
    if group_settled(group).await? {
        return Ok(true);
    }
    terminate_group(group, None, grace).await
}

async fn terminate_group(
    group: Pid,
    mut leader: Option<&mut Child>,
    grace: Duration,
) -> Result<bool> {
    signal_group(group, Signal::TERM)?;
    let mut deadline = tokio::time::Instant::now() + grace;
    let mut killed = false;
    loop {
        let leader_reaped = match leader.as_deref_mut() {
            Some(child) => child
                .try_wait()
                .map_err(|error| fault(HOST_PROCESS_GROUP_STOP_OPERATION, error))?
                .is_some(),
            None => true,
        };
        if leader_reaped && group_settled(group).await? {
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

pub(crate) fn process_group_from_pid(pid: u32) -> Result<Pid> {
    i32::try_from(pid).ok().and_then(Pid::from_raw).ok_or(Error::ModelProviderLoginFailed)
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

pub fn executable_file(path: &Path) -> bool {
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
    let environment = shared_types::child_environment::inherited();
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
                let process = start_bounded_host_process(
                    &shell,
                    &[LOGIN_SHELL_FLAG, LOGIN_SHELL_COMMAND_FLAG, LOGIN_SHELL_PATH_COMMAND],
                    &directory,
                    environment,
                    false,
                )
                .map_err(|_| std::io::ErrorKind::Other)?;
                let mut child = process.child;
                let mut output = process.output;
                let mut captured = Vec::new();
                while let Some(chunk) = output.recv().await {
                    let bytes = chunk.map_err(|_| std::io::ErrorKind::Other)?;
                    if bytes.len() > LOGIN_SHELL_PATH_MAX_BYTES - captured.len() {
                        return Err(std::io::ErrorKind::InvalidData);
                    }
                    captured.extend(bytes);
                }
                if !child.wait().await.map_err(|error| error.kind())?.success() {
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

pub fn cli_launch_paths() -> Result<Vec<PathBuf>> {
    match cli_search_paths() {
        Err(Error::MicroVmRefused {
            reason: MicroVmRefusal::LaunchPathDiscoveryFailed(failure),
            ..
        }) => {
            eprintln!("agent programs start without the login shell PATH: {failure}");
            Ok(cli_search_paths_without_shell())
        }
        paths => paths,
    }
}

pub fn cli_search_paths_without_shell() -> Vec<PathBuf> {
    let home = std::env::var_os(HOME_ENVIRONMENT).map(PathBuf::from);
    cli_search_paths_in(std::env::var_os(PATH_ENVIRONMENT).as_deref(), &[], home.as_deref())
}
