use crate::owned_runtime::{Result, io};
use rustix::fs::{FileType, OFlags, fcntl_getfl, fcntl_setfl, fstat};
use std::os::fd::{AsFd, OwnedFd, RawFd};
use tokio::io::unix::AsyncFd;

const MIN_DUPLICATE_FD: RawFd = 0;

pub struct OwnerChannel(AsyncFd<OwnedFd>);
impl OwnerChannel {
    pub fn retain(input: impl AsFd) -> Result<OwnedFd> {
        let input = rustix::io::fcntl_dupfd_cloexec(input, MIN_DUPLICATE_FD)
            .map_err(|error| io("retain_owner", error.into()))?;
        let metadata = fstat(&input).map_err(|error| io("owner_type", error.into()))?;
        if !matches!(FileType::from_raw_mode(metadata.st_mode), FileType::Fifo | FileType::Socket) {
            return Err(io("owner_type", std::io::ErrorKind::InvalidInput.into()));
        }
        Ok(input)
    }
    pub fn open(input: OwnedFd) -> Result<Self> {
        let flags = fcntl_getfl(&input).map_err(|error| io("owner_flags", error.into()))?;
        fcntl_setfl(&input, flags | OFlags::NONBLOCK)
            .map_err(|error| io("owner_nonblocking", error.into()))?;
        let watched = unsafe { AsyncFd::register(input) };
        Ok(Self(watched.map_err(|error| io("watch_owner", error.into()))?))
    }
    pub fn ended_now(&self) -> Result<bool> {
        loop {
            match rustix::io::read(self.0.get_ref(), &mut [0; 1]) {
                Ok(0) => return Ok(true),
                Ok(_) => {
                    return Err(io(
                        "owner_unexpected_input",
                        std::io::ErrorKind::InvalidData.into(),
                    ));
                }
                Err(rustix::io::Errno::INTR) => {}
                Err(rustix::io::Errno::AGAIN) => return Ok(false),
                Err(error) => return Err(io("owner_read", error.into())),
            }
        }
    }
    pub async fn ended(&self) -> Result<()> {
        loop {
            let mut ready = self.0.readable().await.map_err(|error| io("owner_readable", error))?;
            match ready.try_io(|fd| {
                rustix::io::read(fd.get_ref(), &mut [0; 1]).map_err(std::io::Error::from)
            }) {
                Ok(Ok(0)) => return Ok(()),
                Ok(Ok(_)) => {
                    return Err(io(
                        "owner_unexpected_input",
                        std::io::ErrorKind::InvalidData.into(),
                    ));
                }
                Ok(Err(error)) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Ok(Err(error)) => return Err(io("owner_read", error)),
                Err(_) => {}
            }
        }
    }
}

pub struct Stop {
    owner: Option<OwnerChannel>,
    terminate: tokio::signal::unix::Signal,
    interrupt: tokio::signal::unix::Signal,
    hangup: tokio::signal::unix::Signal,
}
impl Stop {
    pub fn open(input: Option<OwnedFd>) -> Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        let terminate = signal(SignalKind::terminate()).map_err(|error| io("signal", error))?;
        let interrupt = signal(SignalKind::interrupt()).map_err(|error| io("signal", error))?;
        let hangup = signal(SignalKind::hangup()).map_err(|error| io("signal", error))?;
        let owner = input.map(OwnerChannel::open).transpose()?;
        Ok(Self { owner, terminate, interrupt, hangup })
    }
    pub async fn ended(&mut self) -> Result<()> {
        let owner = &self.owner;
        let owner_ended = async {
            match owner {
                Some(owner) => owner.ended().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            result = owner_ended => result,
            _ = self.terminate.recv() => Ok(()),
            _ = self.interrupt.recv() => Ok(()),
            _ = self.hangup.recv() => Ok(()),
        }
    }
    pub async fn checkpoint(&mut self) -> Result<bool> {
        if let Some(owner) = &self.owner
            && owner.ended_now()?
        {
            return Ok(true);
        }
        tokio::select! {
            biased;
            result = self.ended() => { result?; Ok(true) },
            _ = std::future::ready(()) => Ok(false),
        }
    }
}
