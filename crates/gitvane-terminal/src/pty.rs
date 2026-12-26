use std::ffi::{CString, OsString};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

use rustix::fs::{Mode, OFlags, fchmod};
use rustix::process::{Resource, Rlimit, setrlimit, setsid};
#[cfg(target_os = "linux")]
use rustix::pty::{OpenptFlags, openpt};
use rustix::pty::{grantpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};
use shared_errors::{Error, TerminalError};

use crate::environment;
use crate::session::GridSize;
use crate::shell::ResolvedShell;

#[cfg(target_os = "macos")]
const MAX_DESCRIPTOR_SWEEP: libc::rlim_t = 65_536;
const OPEN_CONTROL: &str = "open_control";
const OPEN_USER: &str = "open_user";
const RESIZE: &str = "resize";
const SECONDARY_MODE: &str = "secondary_mode";
const SPAWN: &str = "spawn";
const PRE_EXEC_SIGNALS: [libc::c_int; 9] = [
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGALRM,
    libc::SIGCHLD,
    libc::SIGTSTP,
    libc::SIGTTIN,
    libc::SIGTTOU,
];

pub(crate) struct PtyPair {
    pub(crate) controller: OwnedFd,
    pub(crate) user_path: PathBuf,
}

fn pty_error(operation: &'static str, error: rustix::io::Errno) -> Error {
    Error::Terminal {
        reason: TerminalError::Pty { operation, kind: std::io::Error::from(error).kind() },
    }
}

#[cfg(target_os = "linux")]
fn open_control() -> Result<OwnedFd, Error> {
    openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)
        .map_err(|error| pty_error(OPEN_CONTROL, error))
}

#[cfg(target_os = "macos")]
fn open_control() -> Result<OwnedFd, Error> {
    rustix::fs::open("/dev/ptmx", OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC, Mode::empty())
        .map_err(|error| pty_error(OPEN_CONTROL, error))
}

pub(crate) fn open_pty() -> Result<PtyPair, Error> {
    let controller = open_control()?;
    grantpt(&controller).map_err(|error| pty_error(OPEN_CONTROL, error))?;
    unlockpt(&controller).map_err(|error| pty_error(OPEN_CONTROL, error))?;
    let name = ptsname(&controller, Vec::new()).map_err(|error| pty_error(OPEN_CONTROL, error))?;
    let user_path = PathBuf::from(cstring_to_os_string(name));
    let user_probe = open_user_side(&user_path)?;
    fchmod(&user_probe, Mode::RUSR | Mode::WUSR)
        .map_err(|error| pty_error(SECONDARY_MODE, error))?;
    drop(user_probe);
    Ok(PtyPair { controller, user_path })
}

fn cstring_to_os_string(name: CString) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(name.into_bytes())
}

pub(crate) fn open_user_side(path: &std::path::Path) -> Result<OwnedFd, Error> {
    rustix::fs::open(path, OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC, Mode::empty())
        .map_err(|error| pty_error(OPEN_USER, error))
}

pub(crate) fn resize_pty(controller: BorrowedFd<'_>, size: GridSize) -> Result<(), Error> {
    let winsize = Winsize {
        ws_row: size.rows,
        ws_col: size.columns,
        ws_xpixel: size.cell_width.saturating_mul(size.columns),
        ws_ypixel: size.cell_height.saturating_mul(size.rows),
    };
    tcsetwinsize(controller, winsize).map_err(|error| pty_error(RESIZE, error))
}

#[cfg(target_os = "linux")]
fn close_other_descriptors(_ceiling: libc::rlim_t) -> std::io::Result<()> {
    if unsafe { libc::close_range(3, libc::c_uint::MAX, libc::CLOSE_RANGE_CLOEXEC as libc::c_int) }
        != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn close_other_descriptors(ceiling: libc::rlim_t) -> std::io::Result<()> {
    let ceiling = ceiling.min(MAX_DESCRIPTOR_SWEEP);
    let ceiling = libc::c_int::try_from(ceiling).map_err(|_| std::io::ErrorKind::InvalidInput)?;
    for descriptor in 3..ceiling {
        if unsafe { libc::fcntl(descriptor, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EBADF) {
                return Err(error);
            }
        }
    }
    Ok(())
}

fn reset_inherited_signals() -> std::io::Result<()> {
    for signal in PRE_EXEC_SIGNALS {
        if unsafe { libc::signal(signal, libc::SIG_DFL) } == libc::SIG_ERR {
            return Err(std::io::Error::last_os_error());
        }
    }
    let mut mask = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
    if unsafe { libc::sigemptyset(mask.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    if unsafe { libc::sigprocmask(libc::SIG_SETMASK, mask.as_ptr(), std::ptr::null_mut()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn acquire_controlling_terminal() -> std::io::Result<()> {
    setsid().map_err(std::io::Error::from)?;
    if unsafe { libc::ioctl(0, libc::TIOCSCTTY as _, 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn restore_descriptor_limit(previous: u64) -> std::io::Result<()> {
    let limit = rustix::process::getrlimit(Resource::Nofile);
    setrlimit(Resource::Nofile, Rlimit { current: Some(previous), maximum: limit.maximum })
        .map_err(std::io::Error::from)
}

pub(crate) fn spawn_child(
    pty: &PtyPair,
    shell: &ResolvedShell,
    directory: &Path,
    inherited: impl Iterator<Item = (OsString, OsString)>,
    descriptor_limit: Option<u64>,
    size: GridSize,
) -> Result<Child, Error> {
    let environment = environment::build_environment(inherited);
    let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) } != 0 {
        return Err(Error::Terminal {
            reason: TerminalError::Spawn {
                operation: "getrlimit",
                kind: std::io::Error::last_os_error().kind(),
            },
        });
    }
    let descriptor_ceiling = unsafe { limit.assume_init() }.rlim_cur;
    let stdin_fd = open_user_side(&pty.user_path)?;
    let stdout_fd = open_user_side(&pty.user_path)?;
    let stderr_fd = open_user_side(&pty.user_path)?;
    resize_pty(pty.controller.as_fd(), size)?;

    let mut command = shared_types::child_environment::command(&shell.executable);
    command.arg0(&shell.arg0);
    command.current_dir(directory);
    command.env_clear();
    command.envs(environment);
    git_engine::remove_repository_location(&mut command);
    command.stdin(Stdio::from(stdin_fd));
    command.stdout(Stdio::from(stdout_fd));
    command.stderr(Stdio::from(stderr_fd));
    unsafe {
        command.pre_exec(move || {
            acquire_controlling_terminal()?;
            reset_inherited_signals()?;
            close_other_descriptors(descriptor_ceiling)?;
            if let Some(previous) = descriptor_limit {
                restore_descriptor_limit(previous)?;
            }
            Ok(())
        });
    }
    command.spawn().map_err(|error| Error::Terminal {
        reason: TerminalError::Spawn { operation: SPAWN, kind: error.kind() },
    })
}
