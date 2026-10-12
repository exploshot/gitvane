use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::{Error, RemoteProtocolRefusal};
use shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION;

const CLIENT_PROTOCOL_VERSION: u16 = REMOTE_PROTOCOL_VERSION - 1;

#[test]
fn remote_protocol_refusal_has_a_stable_shell_code() {
    let error = IpcError::from(Error::RemoteProtocol {
        reason: RemoteProtocolRefusal::IncarnationMismatch,
    });
    assert_eq!(error.code, IpcErrorCode::RemoteProtocol);
    assert_eq!(error.message, "remote protocol refused: daemon incarnation does not match");
}

#[test]
fn remote_peer_closed_has_a_distinct_shell_code() {
    let error = IpcError::from(Error::RemotePeerClosed);
    assert_eq!(error.code, IpcErrorCode::RemotePeerClosed);
}

#[test]
fn remote_protocol_version_mismatch_keeps_both_versions_and_a_constant_message() {
    let error = Error::RemoteProtocolVersionMismatch {
        server_version: REMOTE_PROTOCOL_VERSION,
        client_version: CLIENT_PROTOCOL_VERSION,
    };
    assert_eq!(error.to_string(), "remote protocol version mismatch");
    assert_eq!(error.code(), "remote_protocol_version_mismatch");
    let shell = IpcError::from(error);
    assert_eq!(shell.code, IpcErrorCode::RemoteProtocolVersionMismatch);
    assert_eq!(shell.message, "remote protocol version mismatch");
}
