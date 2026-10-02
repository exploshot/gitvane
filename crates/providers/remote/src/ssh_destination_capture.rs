use std::io::{self, Read};

use shared_errors::{RemoteConnectError, RemoteConnectPhase};

pub(crate) const OUTPUT_LIMIT: usize = 16 * 1024;
const READ_CHUNK_BYTES: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CaptureState {
    Pending,
    Complete,
    TooLarge,
}

pub(crate) fn read_available<R: Read>(
    reader: &mut R,
    bytes: &mut Vec<u8>,
) -> io::Result<CaptureState> {
    let mut chunk = [0; READ_CHUNK_BYTES];
    let remaining = OUTPUT_LIMIT.saturating_sub(bytes.len());
    let read_limit = chunk.len().min(remaining + 1);
    match reader.read(&mut chunk[..read_limit]) {
        Ok(0) => Ok(CaptureState::Complete),
        Ok(count) if count > remaining => Ok(CaptureState::TooLarge),
        Ok(count) => {
            bytes.extend_from_slice(&chunk[..count]);
            Ok(CaptureState::Pending)
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(CaptureState::Pending),
        Err(error) => Err(error),
    }
}

pub(crate) fn oversized_after_cleanup(
    cleanup: Result<(), RemoteConnectError>,
) -> RemoteConnectError {
    match cleanup {
        Ok(()) => RemoteConnectError::OutputTooLarge { phase: RemoteConnectPhase::Capability },
        Err(error) => error,
    }
}
