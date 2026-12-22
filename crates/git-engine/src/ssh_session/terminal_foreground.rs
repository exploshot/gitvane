use std::fs::File;
use std::os::fd::AsRawFd;

use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
use shared_errors::Error;

use super::terminal_resume::{ChildResume, handoff_process_group};
use super::transport_failed;

const CONTROLLING_TERMINAL: &str = "/dev/tty";

pub(super) struct TerminalForeground {
    terminal: File,
    original_group: libc::pid_t,
}

impl TerminalForeground {
    pub(super) fn new(
        pid: Pid,
        resume: ChildResume,
        checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
    ) -> Result<Option<Self>, Error> {
        let terminal = match File::open(CONTROLLING_TERMINAL) {
            Ok(terminal) => terminal,
            Err(error) if error.raw_os_error() == Some(libc::ENXIO) => return Ok(None),
            Err(_) => return Err(transport_failed()),
        };
        let original_group = unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) };
        if original_group == -1 {
            return Err(transport_failed());
        }
        if original_group != unsafe { libc::getpgrp() } {
            return Ok(None);
        }
        if let Some(checkpoint) = checkpoint {
            checkpoint()?;
        }
        let mut changed = false;
        let handed_off = handoff_process_group(pid, resume, || {
            set_terminal_group(&terminal, pid.as_raw_nonzero().get())?;
            changed = true;
            Ok(())
        });
        if let Err(error) = handed_off {
            if changed {
                set_terminal_group(&terminal, original_group)?;
                return Err(error);
            }
            if child_exited(pid)? {
                return Ok(None);
            }
            return Err(error);
        }
        Ok(Some(Self { terminal, original_group }))
    }

    pub(super) fn restore(&self) -> Result<(), Error> {
        set_terminal_group(&self.terminal, self.original_group)
    }

    pub(super) fn set_child_foreground(&self, pid: Pid) -> Result<(), Error> {
        set_terminal_group(&self.terminal, pid.as_raw_nonzero().get())
    }

    pub(super) fn suspend_child(&self, pid: Pid, signal: i32) -> Result<(), Error> {
        suspend_until_foreground(&self.terminal)?;
        let resume = if signal == libc::SIGTTIN || signal == libc::SIGTTOU {
            ChildResume::ObservedStop(signal)
        } else {
            ChildResume::Always
        };
        handoff_process_group(pid, resume, || self.set_child_foreground(pid))
    }
}

fn suspend_until_foreground(terminal: &File) -> Result<(), Error> {
    loop {
        suspend_process_group()?;
        let group = unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) };
        if group == -1 {
            return Err(transport_failed());
        }
        if group == unsafe { libc::getpgrp() } {
            return Ok(());
        }
    }
}

fn suspend_process_group() -> Result<(), Error> {
    let mut blocked = unsafe { std::mem::zeroed::<libc::sigset_t>() };
    let mut previous = unsafe { std::mem::zeroed::<libc::sigset_t>() };
    if unsafe { libc::sigemptyset(&mut blocked) } == -1
        || unsafe { libc::sigaddset(&mut blocked, libc::SIGTSTP) } == -1
        || unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, &mut previous) } != 0
    {
        return Err(transport_failed());
    }
    let suspended = (|| {
        if unsafe { libc::pthread_kill(libc::pthread_self(), libc::SIGTSTP) } != 0
            || unsafe { libc::kill(0, libc::SIGTSTP) } == -1
            || unsafe { libc::pthread_sigmask(libc::SIG_UNBLOCK, &blocked, std::ptr::null_mut()) }
                != 0
        {
            return Err(transport_failed());
        }
        Ok(())
    })();
    if unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &previous, std::ptr::null_mut()) } != 0 {
        return Err(transport_failed());
    }
    suspended
}

pub(super) fn suspend_background_job() -> Result<(), Error> {
    let terminal = File::open(CONTROLLING_TERMINAL).map_err(|_| transport_failed())?;
    suspend_until_foreground(&terminal)
}

fn set_terminal_group(terminal: &File, group: libc::pid_t) -> Result<(), Error> {
    let mut blocked = unsafe { std::mem::zeroed::<libc::sigset_t>() };
    let mut previous = unsafe { std::mem::zeroed::<libc::sigset_t>() };
    if unsafe { libc::sigemptyset(&mut blocked) } == -1
        || unsafe { libc::sigaddset(&mut blocked, libc::SIGTTOU) } == -1
        || unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, &mut previous) } != 0
    {
        return Err(transport_failed());
    }
    let changed = unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), group) };
    let unblocked =
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &previous, std::ptr::null_mut()) };
    if changed == -1 || unblocked != 0 {
        return Err(transport_failed());
    }
    Ok(())
}

pub(super) fn child_exited(pid: Pid) -> Result<bool, Error> {
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    waitid(WaitId::Pid(pid), options).map(|status| status.is_some()).map_err(|_| transport_failed())
}
