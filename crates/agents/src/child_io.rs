use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CAPTURE_READ_BYTES: usize = 8192;
const CAPTURE_READS_PER_TURN: usize = 64;

pub const PROCESS_CONTROL_INTERVAL: Duration = Duration::from_millis(50);

pub struct ChildIoWait {
    exit: Option<OwnedFd>,
    track_exit: bool,
}

impl ChildIoWait {
    // see NGG-4328: register before reaping; never reopen a reaped PID.
    pub fn new(child: &Child) -> io::Result<Self> {
        Ok(Self { exit: exit_descriptor(child.id())?, track_exit: true })
    }

    pub fn pipes_only() -> Self {
        Self { exit: None, track_exit: false }
    }

    pub fn exited(child: &Child) -> io::Result<bool> {
        use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
        waitid(
            WaitId::Pid(Pid::from_child(child)),
            WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
        )
        .map(|status| status.is_some())
        .map_err(Into::into)
    }

    pub fn wait(
        &self,
        readable: &[BorrowedFd<'_>],
        writable: &[BorrowedFd<'_>],
        timeout: Duration,
    ) -> io::Result<()> {
        let mut descriptors: Vec<_> = readable
            .iter()
            .map(|fd| (fd.as_raw_fd(), libc::POLLIN))
            .chain(writable.iter().map(|fd| (fd.as_raw_fd(), libc::POLLOUT)))
            .chain(self.exit.iter().map(|fd| (fd.as_raw_fd(), libc::POLLIN)))
            .map(|(fd, events)| libc::pollfd { fd, events, revents: 0 })
            .collect();
        let timeout = if self.track_exit && self.exit.is_none() {
            timeout.min(PROCESS_CONTROL_INTERVAL)
        } else {
            timeout
        };
        let millis = timeout.as_nanos().div_ceil(Duration::from_millis(1).as_nanos());
        let millis = millis.min(i32::MAX as u128) as i32;
        let count = descriptors.len().try_into().map_err(io::Error::other)?;
        let result = unsafe { libc::poll(descriptors.as_mut_ptr(), count, millis) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        if descriptors.iter().any(|fd| fd.revents & libc::POLLNVAL != 0) {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn exit_descriptor(pid: u32) -> io::Result<Option<OwnedFd>> {
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd >= 0 {
        return Ok(Some(unsafe { OwnedFd::from_raw_fd(fd as i32) }));
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENOSYS | libc::EINVAL | libc::EPERM | libc::EACCES | libc::ESRCH) => Ok(None),
        _ => Err(error),
    }
}

#[cfg(target_os = "macos")]
fn exit_descriptor(pid: u32) -> io::Result<Option<OwnedFd>> {
    let fd = unsafe { libc::kqueue() };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC)?;
    let event = libc::kevent {
        ident: pid as libc::uintptr_t,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    if unsafe { libc::kevent(fd.as_raw_fd(), &event, 1, std::ptr::null_mut(), 0, std::ptr::null()) }
        < 0
    {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(libc::ESRCH) { Ok(None) } else { Err(error) };
    }
    Ok(Some(fd))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn exit_descriptor(_pid: u32) -> io::Result<Option<OwnedFd>> {
    Ok(None)
}

#[derive(Debug, thiserror::Error)]
pub enum ChildCaptureError {
    #[error("child capture cancelled")]
    Cancelled,
    #[error("child capture timed out")]
    TimedOut,
    #[error("child capture output limit exceeded")]
    OutputLimit,
    #[error("child capture drain deadline expired")]
    DrainExpired,
    #[error(transparent)]
    Io(#[from] io::Error),
}

pub struct ChildCaptureOptions<'a> {
    pub input: Option<&'a [u8]>,
    pub max_output_bytes: usize,
    pub truncate: bool,
    pub timeout: Option<Duration>,
    pub drain_timeout: Duration,
    pub cancelled: Option<&'a AtomicBool>,
}

#[derive(Default)]
pub struct CapturedOutput {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

impl Drop for CapturedOutput {
    fn drop(&mut self) {
        self.bytes.fill(0);
        std::hint::black_box(&mut self.bytes);
    }
}

pub struct ChildCapture {
    pub status: std::process::ExitStatus,
    pub stdout: CapturedOutput,
    pub stderr: CapturedOutput,
}

pub fn capture_child(
    child: &mut Child,
    options: ChildCaptureOptions<'_>,
) -> Result<ChildCapture, ChildCaptureError> {
    let mut wait = ChildIoWait::new(child)?;
    let mut stdin = child.stdin.take();
    let mut input = match options.input {
        Some(input) if stdin.is_some() => input,
        Some(_) => return Err(io::Error::from(io::ErrorKind::BrokenPipe).into()),
        None => &[],
    };
    if input.is_empty() {
        stdin = None;
    }
    let mut readers = [
        child.stdout.take().map(OwnedFd::from).map(File::from),
        child.stderr.take().map(OwnedFd::from).map(File::from),
    ];
    for fd in stdin.iter().map(AsFd::as_fd).chain(readers.iter().flatten().map(AsFd::as_fd)) {
        let flags = fcntl_getfl(fd).map_err(io::Error::from)?;
        fcntl_setfl(fd, flags | OFlags::NONBLOCK).map_err(io::Error::from)?;
    }
    let mut outputs = [CapturedOutput::default(), CapturedOutput::default()];
    let started = Instant::now();
    let mut exited = None;
    loop {
        if options.cancelled.is_some_and(|cancelled| cancelled.load(Ordering::Acquire)) {
            return Err(ChildCaptureError::Cancelled);
        }
        if options.timeout.is_some_and(|timeout| started.elapsed() >= timeout) {
            return Err(ChildCaptureError::TimedOut);
        }
        if let Some(writer) = stdin.as_mut() {
            match writer.write(input) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero).into()),
                Ok(count) => input = &input[count..],
                Err(error) if transient(&error) => {}
                Err(error) => return Err(error.into()),
            }
            if input.is_empty() {
                stdin = None;
            }
        }
        for (reader, output) in readers.iter_mut().zip(&mut outputs) {
            capture_available(reader, output, &options)?;
        }
        if exited.is_none() && ChildIoWait::exited(child)? {
            exited = Some(Instant::now());
            wait = ChildIoWait::pipes_only();
        }
        if let Some(exited) = exited {
            if !input.is_empty() {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe).into());
            }
            if readers.iter().all(Option::is_none) {
                break;
            }
            if exited.elapsed() >= options.drain_timeout {
                if !options.truncate {
                    return Err(ChildCaptureError::DrainExpired);
                }
                for (reader, output) in readers.iter().zip(&mut outputs) {
                    output.truncated |= reader.is_some();
                }
                break;
            }
        }
        let remaining = options
            .timeout
            .map(|timeout| timeout.saturating_sub(started.elapsed()))
            .into_iter()
            .chain(exited.map(|exited| options.drain_timeout.saturating_sub(exited.elapsed())))
            .fold(
                if options.cancelled.is_some() { PROCESS_CONTROL_INTERVAL } else { Duration::MAX },
                Duration::min,
            );
        let readable: Vec<_> = readers.iter().flatten().map(AsFd::as_fd).collect();
        let writable: Vec<_> = stdin.iter().map(AsFd::as_fd).collect();
        wait.wait(&readable, &writable, remaining)?;
    }
    let [stdout, stderr] = outputs;
    Ok(ChildCapture { status: child.wait()?, stdout, stderr })
}

fn transient(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
}

fn capture_available(
    reader: &mut Option<File>,
    output: &mut CapturedOutput,
    options: &ChildCaptureOptions<'_>,
) -> Result<(), ChildCaptureError> {
    let mut buffer = [0; CAPTURE_READ_BYTES];
    for _ in 0..CAPTURE_READS_PER_TURN {
        let Some(pipe) = reader.as_mut() else { break };
        match pipe.read(&mut buffer) {
            Ok(0) => {
                *reader = None;
                break;
            }
            Ok(count) => {
                let retained =
                    count.min(options.max_output_bytes.saturating_sub(output.bytes.len()));
                output.bytes.extend_from_slice(&buffer[..retained]);
                buffer[..count].fill(0);
                output.truncated |= retained < count;
                if output.truncated && !options.truncate {
                    return Err(ChildCaptureError::OutputLimit);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/private/child_io.rs"]
mod tests;
