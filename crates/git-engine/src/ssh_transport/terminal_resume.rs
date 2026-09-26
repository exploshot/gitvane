use rustix::io::Errno;
#[cfg(target_os = "macos")]
use rustix::process::kill_process;
use rustix::process::{kill_process_group, Pid, Signal};
#[cfg(not(target_os = "macos"))]
use rustix::process::{waitid, WaitId, WaitIdOptions};
use shared_errors::Error;

pub(super) const SSH_TRANSPORT_FAILED: &str = "SSH transport command failed";
#[cfg(not(target_os = "macos"))]
const PROC_DIRECTORY: &str = "/proc";
#[cfg(not(target_os = "macos"))]
const PROC_STAT_FILE: &str = "stat";
#[cfg(not(target_os = "macos"))]
const PROC_STOPPED_STATE: &str = "T";

#[derive(Clone, Copy)]
pub(super) enum ChildResume {
    Always,
    AfterTerminalAccessStop,
}

#[cfg(target_os = "macos")]
pub(super) type TerminalStops = Vec<Pid>;
#[cfg(not(target_os = "macos"))]
pub(super) type TerminalStops = bool;

pub(super) fn resume_process_group(pid: Pid, resume: ChildResume) -> Result<(), Error> {
    match resume {
        ChildResume::Always => continue_group(pid),
        ChildResume::AfterTerminalAccessStop => {
            let stops = terminal_stops(pid)?;
            resume_terminal_stops(pid, stops)
        }
    }
}

fn continue_group(pid: Pid) -> Result<(), Error> {
    match kill_process_group(pid, Signal::CONT) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(_) => Err(transport_failed()),
    }
}

pub(super) fn handoff_process_group(
    pid: Pid,
    resume: ChildResume,
    set_foreground: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    if matches!(resume, ChildResume::Always) {
        continue_group(pid)?;
    }
    let stops = terminal_stops(pid)?;
    set_foreground()?;
    resume_terminal_stops(pid, stops)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn terminal_stops(pid: Pid) -> Result<TerminalStops, Error> {
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let status = waitid(WaitId::Pid(pid), options).map_err(|_| transport_failed())?;
    if status
        .and_then(|status| status.stopping_signal())
        .is_some_and(|signal| signal != libc::SIGTTIN && signal != libc::SIGTTOU)
    {
        return Ok(false);
    }
    let group = pid.as_raw_nonzero().get();
    let members = std::fs::read_dir(PROC_DIRECTORY).map_err(|_| transport_failed())?;
    for member in members {
        let member = member.map_err(|_| transport_failed())?;
        if member.file_name().to_string_lossy().parse::<i32>().is_err() {
            continue;
        }
        let stat = match std::fs::read_to_string(member.path().join(PROC_STAT_FILE)) {
            Ok(stat) => stat,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(transport_failed()),
        };
        let (_, fields) = stat.rsplit_once(") ").ok_or_else(transport_failed)?;
        let mut fields = fields.split_whitespace();
        let state = fields.next().ok_or_else(transport_failed)?;
        let _parent = fields.next().ok_or_else(transport_failed)?;
        let process_group = fields
            .next()
            .ok_or_else(transport_failed)?
            .parse::<i32>()
            .map_err(|_| transport_failed())?;
        if process_group == group && state == PROC_STOPPED_STATE {
            return Ok(true);
        }
    }
    Ok(false)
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
                    (&mut info as *mut _).cast(),
                    info_bytes,
                )
            };
            if read == 0 && unsafe { libc::kill(raw_pid, 0) } == -1 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                    continue;
                }
            }
            if read != info_bytes || info.pbi_pid != raw_pid as u32 {
                return Err(transport_failed());
            }
            if info.pbi_pgid == group_id as u32
                && info.pbi_status == libc::SSTOP
                && (info.pbi_xstatus == libc::SIGTTIN as u32
                    || info.pbi_xstatus == libc::SIGTTOU as u32)
            {
                stopped.push(member);
            }
        }
        return Ok(stopped);
    }
}

#[cfg(target_os = "macos")]
pub(super) fn resume_terminal_stops(_group: Pid, stopped: TerminalStops) -> Result<(), Error> {
    for member in stopped {
        match kill_process(member, Signal::CONT) {
            Ok(()) | Err(Errno::SRCH) => {}
            Err(_) => return Err(transport_failed()),
        }
    }
    Ok(())
}

fn transport_failed() -> Error {
    Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED }
}
