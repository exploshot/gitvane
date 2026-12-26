use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use shared_errors::Error;

use crate::limits::READ_BYTES;
use crate::session::{GridSize, SessionEndReason};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelEvent {
    Output(Vec<u8>),
    Exited { code: i32 },
    RunEnded,
}

pub trait ChannelOutput: Send {
    fn next_event(&mut self) -> Result<ChannelEvent, Error>;
}

pub trait ChannelInput: Send + Sync {
    fn send(&self, bytes: &[u8]) -> Result<(), Error>;
    fn resize(&self, size: GridSize) -> Result<(), Error>;
    fn close(&self) -> Result<(), Error>;
}

pub(crate) fn forward_output(
    mut output: Box<dyn ChannelOutput>,
    mut screen: UnixStream,
) -> SessionEndReason {
    loop {
        match output.next_event() {
            Ok(ChannelEvent::Output(bytes)) => {
                if let Err(error) = screen.write_all(&bytes) {
                    return SessionEndReason::Failed { kind: error.kind() };
                }
            }
            Ok(ChannelEvent::Exited { code }) => return SessionEndReason::Exited { code },
            Ok(ChannelEvent::RunEnded) => return SessionEndReason::RunEnded,
            Err(error) => {
                tracing::warn!(%error, "a terminal channel broke");
                return SessionEndReason::Failed { kind: ErrorKind::ConnectionAborted };
            }
        }
    }
}

pub(crate) fn forward_input(mut keys: UnixStream, input: Arc<dyn ChannelInput>) {
    let mut buffer = [0_u8; READ_BYTES];
    loop {
        let count = match keys.read(&mut buffer) {
            Ok(0) => return,
            Ok(count) => count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => {
                tracing::warn!(%error, "terminal input could not be read");
                return;
            }
        };
        if let Err(error) = input.send(&buffer[..count]) {
            tracing::warn!(%error, "terminal input could not be sent");
            return;
        }
    }
}

pub(crate) fn forward_sizes(sizes: Receiver<GridSize>, input: Arc<dyn ChannelInput>) {
    while let Ok(mut size) = sizes.recv() {
        for later in sizes.try_iter() {
            size = later;
        }
        if let Err(error) = input.resize(size) {
            tracing::warn!(%error, "a terminal size could not be sent");
            return;
        }
    }
}
