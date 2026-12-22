use shared_errors::{RemoteConnectError, RemoteConnectPhase};

pub(crate) const OUTPUT_LIMIT: usize = 16 * 1024;
pub(crate) fn oversized_after_cleanup(
    cleanup: Result<(), RemoteConnectError>,
) -> RemoteConnectError {
    match cleanup {
        Ok(()) => RemoteConnectError::OutputTooLarge { phase: RemoteConnectPhase::Capability },
        Err(error) => error,
    }
}
