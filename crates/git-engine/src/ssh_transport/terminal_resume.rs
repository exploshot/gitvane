use rustix::io::Errno;
use rustix::process::{kill_process_group, waitid, Pid, Signal, WaitId, WaitIdOptions};
use shared_errors::Error;

pub(super) const SSH_TRANSPORT_FAILED: &str = "SSH transport command failed";

#[derive(Clone, Copy)]
pub(super) enum ChildResume {
    Always,
    AfterTerminalAccessStop,
}

pub(super) fn resume_process_group(pid: Pid, resume: ChildResume) -> Result<(), Error> {
    if matches!(resume, ChildResume::AfterTerminalAccessStop) {
        let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        let status = waitid(WaitId::Pid(pid), options).map_err(|_| transport_failed())?;
        if status
            .and_then(|status| status.stopping_signal())
            .is_some_and(|signal| signal != libc::SIGTTIN && signal != libc::SIGTTOU)
        {
            return Ok(());
        }
    }
    match kill_process_group(pid, Signal::CONT) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(_) => Err(transport_failed()),
    }
}

fn transport_failed() -> Error {
    Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED }
}
