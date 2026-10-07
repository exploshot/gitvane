use gitvane_core::live_jobs::{clone_failure, connection_failure, worker_failure};
use gitvane_core::remote_connections::remote_code;
use gitvane_core::remote_connections::{RemoteCloneFailure, RemoteWorkerFailure};
use shared_errors::{
    Error, ErrorClass, RemoteConnectError, RemoteConnectPhase, error_class_for_code,
};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure, RpcFailureCode, RpcTypedFailure,
};

const REMOTE_MESSAGE: &str = "remote destination refused the clone";
const TRANSPORT_MESSAGE: &str = "remote host disconnected";

fn rpc_failure(code: &str, class: ErrorClass) -> RpcErrorResponse {
    RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("fixture-session-0001".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("fixture-incarnation-0001".to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from("fixture-grant-0001".to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::ExecutionFailed,
            message: ProtocolText::try_from(REMOTE_MESSAGE.to_owned()).unwrap(),
            data: None,
            git_exit: None,
            typed: Some(Box::new(RpcTypedFailure::new(code, class).unwrap())),
        },
    }
}

#[test]
fn live_connection_keeps_the_remote_consent_and_transport_message() {
    let failures = [
        RemoteConnectError::ConsentMissing,
        RemoteConnectError::HostUnreachable { phase: RemoteConnectPhase::Capability },
    ];
    assert_eq!(failures.len(), 2);
    for failure in failures {
        let message = failure.to_string();
        let mapped = connection_failure(failure);
        assert_eq!(mapped.code(), "remote_connect");
        assert_eq!(mapped.class(), ErrorClass::Transport);
        assert_eq!(mapped.to_string(), message);
    }
}

#[test]
fn live_clone_preserves_typed_rpc_and_transport_failures() {
    let typed = clone_failure(RemoteCloneFailure::Rpc(Box::new(rpc_failure(
        "remote_clone",
        ErrorClass::Transport,
    ))));
    assert_eq!(typed.code(), "remote_clone");
    assert_eq!(typed.class(), ErrorClass::Transport);
    assert_eq!(typed.to_string(), REMOTE_MESSAGE);
    let projected = RpcTypedFailure::from_error(&typed).unwrap();
    assert_eq!(projected.code().unwrap(), typed.code());
    assert_eq!(projected.class().unwrap(), typed.class());

    let transport = clone_failure(RemoteCloneFailure::Operation(Error::RemoteTransport {
        reason: TRANSPORT_MESSAGE,
    }));
    assert_eq!(transport.code(), "remote_transport");
    assert!(transport.to_string().contains(TRANSPORT_MESSAGE));
}

#[test]
fn live_worker_preserves_typed_rpc_and_transport_failures() {
    let typed = worker_failure(RemoteWorkerFailure::Rpc(Box::new(rpc_failure(
        "validation",
        ErrorClass::InvalidInput,
    ))));
    assert_eq!(typed.code(), "validation");
    assert_eq!(typed.class(), ErrorClass::InvalidInput);
    assert_eq!(typed.to_string(), REMOTE_MESSAGE);
    let projected = RpcTypedFailure::from_error(&typed).unwrap();
    assert_eq!(projected.code().unwrap(), typed.code());
    assert_eq!(projected.class().unwrap(), typed.class());

    let transport = worker_failure(RemoteWorkerFailure::Operation(Error::RemoteTransport {
        reason: TRANSPORT_MESSAGE,
    }));
    assert_eq!(transport.code(), "remote_transport");
    assert!(transport.to_string().contains(TRANSPORT_MESSAGE));
}

#[test]
fn live_worker_preserves_untyped_rpc_code_class_and_message() {
    let mut response = rpc_failure("validation", ErrorClass::InvalidInput);
    response.error.code = RpcFailureCode::Unauthorized;
    response.error.typed = None;
    let mapped = worker_failure(RemoteWorkerFailure::Rpc(Box::new(response)));
    assert_eq!(mapped.code(), "remote_unauthorized");
    assert_eq!(mapped.class(), ErrorClass::Refused);
    assert_eq!(mapped.to_string(), REMOTE_MESSAGE);
    let projected = RpcTypedFailure::from_error(&mapped).unwrap();
    assert_eq!(projected.code().unwrap(), mapped.code());
    assert_eq!(projected.class().unwrap(), mapped.class());
}

#[test]
fn every_remote_rpc_code_can_pass_through_the_live_daemon() {
    let codes = [
        RpcFailureCode::InvalidRequest,
        RpcFailureCode::MethodNotFound,
        RpcFailureCode::InvalidParameters,
        RpcFailureCode::ExecutionFailed,
        RpcFailureCode::Unauthorized,
        RpcFailureCode::OutcomeUnknown,
        RpcFailureCode::WorktreeOccupiedByAgent,
        RpcFailureCode::HostCredentialUnavailable,
        RpcFailureCode::RevertMainlineRequired,
        RpcFailureCode::RevertMainlineInvalid,
        RpcFailureCode::GitExit,
    ];
    assert_eq!(codes.len(), 11);
    for source in codes {
        let (code, class) = remote_code(source);
        assert_eq!(error_class_for_code(code), Some(class));
    }
}
