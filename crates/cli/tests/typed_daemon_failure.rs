use gitvane_cli::reply::{
    EXIT_BUSY, EXIT_INVALID_INPUT, EXIT_REFUSED, Failure, Output, Reply, settle_live,
};
use gitvane_core::live_jobs::connection_failure;
use shared_errors::{AgentRunError, Error, MicroVmRefusal, RemoteCloneRefusal, RemoteConnectError};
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

#[test]
fn live_remote_and_consent_failures_keep_code_class_and_message_in_json() {
    let failures = [
        (
            Error::RemoteCall {
                code: "remote_clone",
                class: shared_errors::ErrorClass::Transport,
                message: "remote destination refused the clone".to_owned(),
            },
            "remote_clone",
            "transport",
            "remote destination refused the clone",
        ),
        // see NGG-1970
        (
            Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination },
            "remote_clone_invalid_destination",
            "refused",
            "remote clone refused: clone destination is malformed or unsafe",
        ),
        (
            connection_failure(RemoteConnectError::ConsentMissing),
            "remote_connect_consent_missing",
            "refused",
            "remote host has no recorded deployment consent",
        ),
    ];
    assert_eq!(failures.len(), 3);
    for (original, code, class, message) in failures {
        let failure = Failure::from_rpc(RpcErrorResponse {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: RemoteSessionId::try_from("fixture-session-id".to_owned()).unwrap(),
            incarnation: RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),
            id: RequestId::new(1).unwrap(),
            grant_id: RemoteGrantId::try_from("fixture-grant-id".to_owned()).unwrap(),
            error: RpcFailure {
                code: RpcFailureCode::ExecutionFailed,
                message: ProtocolText::try_from(original.to_string()).unwrap(),
                data: None,
                typed: Some(Box::new(RpcTypedFailure::from_error(&original).unwrap())),
                git_exit: None,
            },
        });
        let reply: serde_json::Value =
            serde_json::from_str(&Reply::failure(&failure).to_json().unwrap()).unwrap();
        assert_eq!(reply["code"], code);
        assert_eq!(reply["class"], class);
        assert_eq!(reply["message"], message);
    }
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

#[test]
fn live_start_and_launch_keep_job_ids_when_shutdown_fails() {
    for (command, job_id) in
        [("clone.local", "local-clone-fixture-job"), ("remote.worker.launch", "worker-fixture-job")]
    {
        let (returned, warning) = settle_live(
            Ok(job_id),
            Err(Failure::from(Error::Ipc { detail: "shutdown failed".to_owned() })),
        )
        .unwrap();
        let output = Output::new(command, &returned, format!("Job {returned}\n"))
            .unwrap()
            .with_warning(warning);
        assert_eq!(output.exit_code(), 0);
        let reply: serde_json::Value =
            serde_json::from_str(&Reply::from_output(&output).to_json().unwrap()).unwrap();
        assert_eq!(reply["result"], job_id);
        assert!(reply["warning"].as_str().unwrap().contains("shutdown failed"));
    }
}

fn micro_vm_isolation_error(reason: MicroVmRefusal) -> Error {
    Error::AgentRun {
        reason: AgentRunError::IsolationUnavailable {
            required: "microVM".to_owned(),
            micro_vm_refusal: Some(reason),
        },
    }
}

#[test]
fn daemon_micro_vm_isolation_refusal_shows_its_reason_in_text_and_json() {
    let reasons = [
        MicroVmRefusal::MissingGuestImage,
        MicroVmRefusal::InvalidGuestDigest,
        MicroVmRefusal::MissingKvm,
    ];
    let mut shown = 0;
    for reason in reasons {
        let original = micro_vm_isolation_error(reason);
        let failure = Failure::from_rpc(RpcErrorResponse {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: RemoteSessionId::try_from("fixture-session-id".to_owned()).unwrap(),
            incarnation: RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),
            id: RequestId::new(1).unwrap(),
            grant_id: RemoteGrantId::try_from("fixture-grant-id".to_owned()).unwrap(),
            error: RpcFailure {
                code: RpcFailureCode::ExecutionFailed,
                message: ProtocolText::try_from(original.to_string()).unwrap(),
                data: None,
                typed: Some(Box::new(RpcTypedFailure::from_error(&original).unwrap())),
                git_exit: None,
            },
        });
        assert_eq!(failure.code(), "agent_run_isolation_unavailable");
        assert_eq!(failure.exit_code(), EXIT_REFUSED);
        assert_eq!(failure.micro_vm_refusal(), Some(reason));
        assert!(failure.message().ends_with(&reason.to_string()));
        let reply: serde_json::Value =
            serde_json::from_str(&Reply::failure(&failure).to_json().unwrap()).unwrap();
        assert_eq!(reply["microVmRefusal"], serde_json::to_value(reason).unwrap());
        assert_eq!(reply["message"], original.to_string());
        shown += 1;
    }
    assert!(shown > 0);
    assert_eq!(shown, reasons.len());
}

#[test]
fn local_micro_vm_isolation_refusal_shows_its_reason_in_json() {
    let failure = Failure::from(micro_vm_isolation_error(MicroVmRefusal::MissingGuestImage));
    let reply: serde_json::Value =
        serde_json::from_str(&Reply::failure(&failure).to_json().unwrap()).unwrap();
    assert_eq!(reply["microVmRefusal"], "missingGuestImage");
    assert!(failure.message().ends_with(&MicroVmRefusal::MissingGuestImage.to_string()));
}

#[test]
fn failures_without_a_micro_vm_reason_omit_the_field() {
    let reply: serde_json::Value =
        serde_json::from_str(&Reply::failure(&remote_validation()).to_json().unwrap()).unwrap();
    assert!(reply.get("microVmRefusal").is_none());
}
