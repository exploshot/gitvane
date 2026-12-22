use rustix::io::Errno;
use rustix::process::kill_process_group;
use rustix::process::{Pid, Signal};
use rustix::process::{WaitId, WaitIdOptions, waitid};
use shared_errors::Error;

use super::transport_failed;

#[cfg(target_os = "linux")]
const PROC_ROOT: &str = "/proc";
#[cfg(target_os = "linux")]
const PROC_STAT: &str = "stat";
#[cfg(target_os = "linux")]
const PROC_STOPPED: &str = "T";
#[cfg(target_os = "linux")]
const PROC_EXIT_CODE_INDEX: usize = 49;
#[derive(Clone, Copy)]
pub(super) enum ChildResume {
    Always,
    ObservedStop(i32),
    AfterTerminalAccessStop,
}

#[cfg(target_os = "macos")]
pub(super) type TerminalStops = Vec<Pid>;
#[cfg(not(target_os = "macos"))]
pub(super) type TerminalStops = bool;

fn continue_group(pid: Pid) -> Result<(), Error> {
    match kill_process_group(pid, Signal::CONT) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(_) => Err(transport_failed()),
    }
}

pub(super) fn resume_terminal_access_stop(
    pid: Pid,
    signal: i32,
    set_foreground: impl FnOnce() -> Result<(), Error>,
) -> Result<bool, Error> {
    if signal != libc::SIGTTIN && signal != libc::SIGTTOU {
        return Ok(false);
    }
    #[cfg(target_os = "linux")]
    if stopped_group_member(pid)?.is_none() {
        return Ok(false);
    }
    #[cfg(target_os = "macos")]
    if scan_terminal_stops(pid)?.is_none() {
        return Ok(false);
    }
    set_foreground()?;
    continue_group(pid)?;
    Ok(true)
}

pub(super) fn resume_late_terminal_stops(
    pid: Pid,
    set_foreground: impl FnOnce() -> Result<(), Error>,
) -> Result<bool, Error> {
    let stops = terminal_stops(pid)?;
    if !has_terminal_stops(&stops) {
        return Ok(false);
    }
    set_foreground()?;
    resume_terminal_stops(pid, stops)?;
    Ok(true)
}

pub(super) fn handoff_process_group(
    pid: Pid,
    resume: ChildResume,
    set_foreground: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    if matches!(resume, ChildResume::ObservedStop(libc::SIGTTIN | libc::SIGTTOU)) {
        set_foreground()?;
        return continue_group(pid);
    }
    if matches!(resume, ChildResume::Always | ChildResume::ObservedStop(_)) {
        let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        let status = waitid(WaitId::Pid(pid), options).map_err(|_| transport_failed())?;
        let terminal_stop = matches!(
            status.and_then(|status| status.stopping_signal()),
            Some(libc::SIGTTIN | libc::SIGTTOU)
        );
        if terminal_stop || has_terminal_stops(&terminal_stops(pid)?) {
            set_foreground()?;
            return continue_group(pid);
        }
        continue_group(pid)?;
    }
    set_foreground()?;
    resume_terminal_stops(pid, terminal_stops(pid)?)
}

#[cfg(not(target_os = "macos"))]
fn has_terminal_stops(stops: &TerminalStops) -> bool {
    *stops
}

#[cfg(target_os = "macos")]
fn has_terminal_stops(stops: &TerminalStops) -> bool {
    !stops.is_empty()
}

#[cfg(not(target_os = "macos"))]
pub(super) fn terminal_stops(pid: Pid) -> Result<TerminalStops, Error> {
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let status = waitid(WaitId::Pid(pid), options).map_err(|_| transport_failed())?;
    match status.and_then(|status| status.stopping_signal()) {
        Some(libc::SIGTTIN | libc::SIGTTOU) => Ok(stopped_group_member(pid)?.is_some()),
        Some(_) => Ok(false),
        None => Ok(stopped_group_member(pid)? == Some(true)),
    }
}

#[cfg(target_os = "linux")]
fn stopped_group_member(group: Pid) -> Result<Option<bool>, Error> {
    let group_id = group.as_raw_nonzero().get();
    let mut terminal_stop = false;
    for entry in std::fs::read_dir(PROC_ROOT).map_err(|_| transport_failed())? {
        let entry = entry.map_err(|_| transport_failed())?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Err(transport_failed());
        };
        if !name.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let member_id = name.parse::<i32>().map_err(|_| transport_failed())?;
        if member_id == group_id {
            continue;
        }
        let stat = match std::fs::read_to_string(entry.path().join(PROC_STAT)) {
            Ok(stat) => stat,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => continue,
            Err(_) => return Err(transport_failed()),
        };
        let (_, fields) = stat.rsplit_once(") ").ok_or_else(transport_failed)?;
        let fields: Vec<_> = fields.split_whitespace().collect();
        let state = fields.first().ok_or_else(transport_failed)?;
        let member_group = fields
            .get(2)
            .ok_or_else(transport_failed)?
            .parse::<i32>()
            .map_err(|_| transport_failed())?;
        if member_group != group_id || *state != PROC_STOPPED {
            continue;
        }
        let stop_signal = fields
            .get(PROC_EXIT_CODE_INDEX)
            .ok_or_else(transport_failed)?
            .parse::<i32>()
            .map_err(|_| transport_failed())?;
        if stop_signal == libc::SIGTTIN || stop_signal == libc::SIGTTOU {
            terminal_stop = true;
        } else {
            return Ok(None);
        }
    }
    Ok(Some(terminal_stop))
}

#[cfg(not(target_os = "macos"))]
pub(super) fn resume_terminal_stops(pid: Pid, stopped: TerminalStops) -> Result<(), Error> {
    if stopped {
        continue_group(pid)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) fn terminal_stops(group: Pid) -> Result<TerminalStops, Error> {
    match scan_terminal_stops(group)? {
        Some(stops) => Ok(stops),
        None => Ok(Vec::new()),
    }
}

#[cfg(target_os = "macos")]
fn scan_terminal_stops(group: Pid) -> Result<Option<TerminalStops>, Error> {
    let group_id = group.as_raw_nonzero().get();
    let mut capacity = 0;
    loop {
        let required = unsafe { libc::proc_listpgrppids(group_id, std::ptr::null_mut(), 0) };
        if required <= 0 {
            return Err(transport_failed());
        }
        let member_count = usize::try_from(required).map_err(|_| transport_failed())?;
        capacity = capacity.max(member_count.checked_add(1).ok_or_else(transport_failed)?);
        let mut members = vec![0; capacity];
        let buffer_bytes = i32::try_from(std::mem::size_of_val(members.as_slice()))
            .map_err(|_| transport_failed())?;
        let actual =
            unsafe { libc::proc_listpgrppids(group_id, members.as_mut_ptr().cast(), buffer_bytes) };
        if actual <= 0 {
            return Err(transport_failed());
        }
        if usize::try_from(actual).map_err(|_| transport_failed())? == capacity {
            capacity = capacity.checked_mul(2).ok_or_else(transport_failed)?;
            continue;
        }
        members.truncate(usize::try_from(actual).map_err(|_| transport_failed())?);
        let mut stopped = Vec::new();
        for raw_pid in members {
            let member = Pid::from_raw(raw_pid).ok_or_else(transport_failed)?;
            let mut info = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };
            let info_bytes = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>())
                .map_err(|_| transport_failed())?;
            let read = unsafe {
                libc::proc_pidinfo(
                    raw_pid,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    (&mut info as *mut libc::proc_bsdinfo).cast(),
                    info_bytes,
                )
            };
            if read == 0
                && unsafe { libc::kill(raw_pid, 0) } == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                continue;
            }
            if read != info_bytes || info.pbi_pid != raw_pid as u32 {
                return Err(transport_failed());
            }
            if info.pbi_pgid == group_id as u32 && info.pbi_status == libc::SSTOP {
                if info.pbi_xstatus == libc::SIGTTIN as u32
                    || info.pbi_xstatus == libc::SIGTTOU as u32
                {
                    stopped.push(member);
                } else {
                    return Ok(None);
                }
            }
        }
        return Ok(Some(stopped));
    }
}

#[cfg(target_os = "macos")]
pub(super) fn resume_terminal_stops(group: Pid, stopped: TerminalStops) -> Result<(), Error> {
    if !stopped.is_empty() {
        continue_group(group)?;
    }
    Ok(())
}

pub(super) fn child_stopped(pid: Pid) -> Result<Option<i32>, Error> {
    let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            pid.as_raw_nonzero().get() as libc::id_t,
            &mut info,
            libc::WSTOPPED | libc::WNOHANG,
        )
    };
    if result == -1 {
        // an exited child that is not reaped yet counts as "no child" here, see NGG-3720
        return match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ECHILD) => Ok(None),
            _ => Err(transport_failed()),
        };
    }
    if info.si_signo == 0 {
        return Ok(None);
    }
    Ok(Some(unsafe { info.si_status() }))
}
