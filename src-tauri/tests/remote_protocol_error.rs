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

#[test]
fn remote_peer_closed_maps_to_a_distinct_shell_code() {
    let error = IpcError::from(Error::RemotePeerClosed);
    assert_eq!(error.code, IpcErrorCode::RemotePeerClosed);
}
