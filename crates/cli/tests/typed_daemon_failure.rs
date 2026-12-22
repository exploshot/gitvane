use gitvane_cli::reply::{EXIT_INVALID_INPUT, Failure, Reply};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure, RpcFailureCode, RpcTypedFailure,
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
fn unauthorized_grant_refusal_has_a_refused_cli_code() {
    let failure = Failure::from_rpc(RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("fixture-session-id".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from("fixture-grant-id".to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::Unauthorized,
            message: ProtocolText::try_from("grant revoked".to_owned()).unwrap(),
            data: None,
            typed: None,
            git_exit: None,
        },
    });
    assert_eq!(failure.code(), "remote_unauthorized");
    assert_eq!(failure.exit_code(), gitvane_cli::reply::EXIT_REFUSED);
}
