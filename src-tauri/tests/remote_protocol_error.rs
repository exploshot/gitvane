use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::{Error, RemoteProtocolRefusal};

#[test]
fn remote_protocol_refusal_has_a_stable_shell_code() {
    let error = IpcError::from(Error::RemoteProtocol {
        reason: RemoteProtocolRefusal::IncarnationMismatch,
    });
    assert_eq!(error.code, IpcErrorCode::RemoteProtocol);
    assert_eq!(error.message, "remote protocol refused: daemon incarnation does not match");
}
