use std::io::ErrorKind;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::time::Instant;

use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};

pub(crate) fn wait_socket(
    fd: RawFd,
    wake: &UnixStream,
    events: i16,
    deadline: Option<Instant>,
) -> Result<bool> {
    let failure = || Error::MicroVmRefused {
        stage: MicroVmStage::Stream,
        reason: MicroVmRefusal::InvalidGuestProtocol,
    };
    let mut descriptors = [
        libc::pollfd { fd, events, revents: 0 },
        libc::pollfd { fd: wake.as_raw_fd(), events: libc::POLLIN, revents: 0 },
    ];
    loop {
        let timeout = match deadline {
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Ok(false);
                }
                remaining.as_millis().min(i32::MAX as u128).max(1) as i32
            }
            None => -1,
        };
        let ready =
            unsafe { libc::poll(descriptors.as_mut_ptr(), descriptors.len() as _, timeout) };
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(failure());
        }
        if descriptors.iter().any(|descriptor| descriptor.revents & libc::POLLNVAL != 0) {
            return Err(failure());
        }
        if descriptors[1].revents != 0 {
            return Ok(false);
        }
        if descriptors[0].revents & (events | libc::POLLHUP | libc::POLLERR) != 0 {
            return Ok(true);
        }
    }
}
