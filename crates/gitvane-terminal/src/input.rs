use std::collections::VecDeque;
use std::os::fd::BorrowedFd;

use rustix::io::{Errno, retry_on_intr};
use shared_errors::{Error, TerminalError};

use crate::limits::{INPUT_QUEUE_BYTES, READ_BYTES, REPLY_QUEUE_BYTES};

#[derive(Default)]
pub(crate) struct InputQueue {
    chunks: VecDeque<(Vec<u8>, bool)>,
    offset: usize,
    input_bytes: usize,
    reply_bytes: usize,
}

impl InputQueue {
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() > INPUT_QUEUE_BYTES.saturating_sub(self.input_bytes) {
            return Err(Error::Terminal { reason: TerminalError::InputQueueFull });
        }
        if !bytes.is_empty() {
            self.input_bytes += bytes.len();
            if let Some((last, false)) = self.chunks.back_mut() {
                if last.len().saturating_add(bytes.len()) <= READ_BYTES {
                    last.extend_from_slice(bytes);
                    return Ok(());
                }
            }
            self.chunks.push_back((bytes.to_vec(), false));
        }
        Ok(())
    }

    pub(crate) fn reply(&mut self, bytes: Vec<u8>) {
        if !bytes.is_empty() && bytes.len() <= REPLY_QUEUE_BYTES.saturating_sub(self.reply_bytes) {
            self.reply_bytes += bytes.len();
            self.chunks.push_back((bytes, true));
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    pub(crate) fn write(&mut self, controller: BorrowedFd<'_>) -> std::io::Result<()> {
        let Some((bytes, reply)) = self.chunks.front() else {
            return Ok(());
        };
        let end = bytes.len().min(self.offset + READ_BYTES);
        let written =
            match retry_on_intr(|| rustix::io::write(controller, &bytes[self.offset..end])) {
                Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
                Ok(written) => written,
                Err(Errno::AGAIN) => return Ok(()),
                Err(error) => return Err(error.into()),
            };
        if *reply {
            self.reply_bytes -= written;
        } else {
            self.input_bytes -= written;
        }
        self.offset += written;
        if self.offset == bytes.len() {
            self.chunks.pop_front();
            self.offset = 0;
        }
        Ok(())
    }
}
