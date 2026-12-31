use std::cell::RefCell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::num::NonZeroU16;
use std::os::fd::{AsRawFd, BorrowedFd, RawFd};
use std::os::unix::net::UnixStream;

use rustix::io::{FdFlags, fcntl_dupfd_cloexec, fcntl_setfd};
use rustix::stdio::{dup2_stdin, dup2_stdout};
use webview_wire::{
    AppToHelper, HelperToApp, MAX_MESSAGE_BYTES, PROTOCOL_VERSION, PageRoute, PageScript, PageSize,
    accept_hello, decode, encode,
};

use crate::error::{Result, engine_error, protocol_error, system_error};
use crate::frames::FrameMemory;

const FIRST_PRIVATE_DESCRIPTOR: RawFd = 3;
const DESCRIPTOR_DIRECTORY: &str = "/proc/self/fd";
const NULL_DEVICE: &str = "/dev/null";

pub struct Opening {
    pub port: NonZeroU16,
    pub route: PageRoute,
    pub size: PageSize,
    pub script: Option<PageScript>,
}

pub struct Channel {
    stream: UnixStream,
    pending: RefCell<Vec<u8>>,
}

pub fn keep_descriptors_from_children() -> Result<()> {
    let list = system_error::<io::Error>("listing the open descriptors");
    for entry in fs::read_dir(DESCRIPTOR_DIRECTORY).map_err(&list)? {
        let name = entry.map_err(&list)?.file_name();
        let descriptor = name
            .to_str()
            .and_then(|name| name.parse::<RawFd>().ok())
            .ok_or(engine_error("an open descriptor has no number"))?;
        if descriptor >= FIRST_PRIVATE_DESCRIPTOR {
            let descriptor = unsafe { BorrowedFd::borrow_raw(descriptor) };
            fcntl_setfd(descriptor, FdFlags::CLOEXEC).map_err(system_error("closing on exec"))?;
        }
    }
    Ok(())
}

pub fn take_standard_streams() -> Result<(Channel, FrameMemory)> {
    let duplicate = "taking a standard stream";
    let control = fcntl_dupfd_cloexec(io::stdin(), FIRST_PRIVATE_DESCRIPTOR)
        .map_err(system_error(duplicate))?;
    let memory = fcntl_dupfd_cloexec(io::stdout(), FIRST_PRIVATE_DESCRIPTOR)
        .map_err(system_error(duplicate))?;
    let null = OpenOptions::new()
        .read(true)
        .write(true)
        .open(NULL_DEVICE)
        .map_err(system_error("opening the null device"))?;
    dup2_stdin(&null).map_err(system_error(duplicate))?;
    dup2_stdout(&null).map_err(system_error(duplicate))?;
    let channel = Channel { stream: UnixStream::from(control), pending: RefCell::new(Vec::new()) };
    Ok((channel, FrameMemory::new(File::from(memory))?))
}

impl Channel {
    pub fn descriptor(&self) -> RawFd {
        self.stream.as_raw_fd()
    }

    pub fn send(&self, message: &HelperToApp) -> Result<()> {
        (&self.stream).write_all(&encode(message)?).map_err(system_error("writing to the app"))
    }

    pub fn fill(&self) -> Result<bool> {
        let mut chunk = [0; MAX_MESSAGE_BYTES];
        match (&self.stream).read(&mut chunk) {
            Ok(length) => {
                self.pending.borrow_mut().extend(chunk.iter().take(length));
                Ok(length > 0)
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => Ok(true),
            Err(error) => Err(system_error("reading from the app")(error)),
        }
    }

    pub fn queued(&self) -> Result<Option<AppToHelper>> {
        decode(&mut self.pending.borrow_mut())
    }

    pub fn opening(&self) -> Result<Opening> {
        self.send(&HelperToApp::Hello { version: PROTOCOL_VERSION })?;
        let AppToHelper::Hello { version } = self.wait()? else {
            return Err(protocol_error("the first message is not a greeting"));
        };
        accept_hello(version)?;
        let AppToHelper::Open { port, route, size, script } = self.wait()? else {
            return Err(protocol_error("the second message opens no page"));
        };
        Ok(Opening { port, route, size, script })
    }

    fn wait(&self) -> Result<AppToHelper> {
        loop {
            if let Some(message) = self.queued()? {
                return Ok(message);
            }
            if !self.fill()? {
                return Err(protocol_error("the app left before it opened a page"));
            }
        }
    }
}
