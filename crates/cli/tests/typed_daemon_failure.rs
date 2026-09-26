use gitvane_cli::reply::{Failure, Reply, EXIT_BUSY, EXIT_INVALID_INPUT};
use shared_errors::Error;
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RequestId,
    RpcErrorResponse, RpcFailure, RpcFailureCode, RpcTypedFailure, REMOTE_PROTOCOL_VERSION,
};

fn remote_validation() -> Failure {
    Failure::from_rpc(RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("fixture-session-id".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from("fixture-grant-id".to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::ExecutionFailed,
            message: ProtocolText::try_from("invalid remote input".to_owned()).unwrap(),
            data: None,
            typed: Some(Box::new(
                RpcTypedFailure::new("validation", shared_errors::ErrorClass::InvalidInput)
                    .unwrap(),
            )),
            git_exit: None,
        },
    })
}

#[test]
fn rpc_execution_failure_keeps_daemon_code_class_and_message() {
    let failure = remote_validation();
    assert_eq!(failure.code(), "validation");
    assert_eq!(failure.exit_code(), EXIT_INVALID_INPUT);
    let reply = Reply::failure(&failure).to_json().unwrap();
    let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["code"], "validation");
    assert_eq!(reply["class"], "invalid_input");
    assert_eq!(reply["message"], "invalid remote input");
}

#[test]
fn rpc_capacity_refusal_reports_busy_to_cli_consumers() {
    let failure = Failure::from_rpc(RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("fixture-session-id".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from("fixture-grant-id".to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::ExecutionFailed,
            message: ProtocolText::try_from("request was not started".to_owned()).unwrap(),
            data: None,
            typed: Some(Box::new(
                RpcTypedFailure::new(
                    "remote_request_capacity_busy",
                    shared_errors::ErrorClass::Busy,
                )
                .unwrap(),
            )),
            git_exit: None,
        },
    });
    assert_eq!(failure.code(), "remote_request_capacity_busy");
    assert_eq!(failure.exit_code(), EXIT_BUSY);
    let reply: serde_json::Value =
        serde_json::from_str(&Reply::failure(&failure).to_json().unwrap()).unwrap();
    assert_eq!(reply["class"], "busy");
}

#[test]
fn lease_settlement_keeps_remote_primary_and_cleanup_diagnostic() {
    let settled: Result<(), Failure> = Failure::settle(
        Err(remote_validation()),
        Err(Error::Repo {
            operation: "lease_release",
            path: None,
            detail: "cleanup failed".to_owned(),
        }),
    );
    let failure = settled.unwrap_err();
    assert_eq!(failure.code(), "validation");
    assert_eq!(failure.exit_code(), EXIT_INVALID_INPUT);
    assert!(failure.message().contains("invalid remote input"));
    assert!(failure.message().contains("cleanup failed"));
}
