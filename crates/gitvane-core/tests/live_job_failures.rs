use gitvane_core::live_jobs::{
    LiveConnectionCleanup, clone_failure, connection_failure, finish_failed_connection,
    worker_failure,
};
use gitvane_core::remote_connections::remote_code;
use gitvane_core::remote_connections::{RemoteCloneFailure, RemoteWorkerFailure};
use shared_errors::{
    Error, ErrorClass, RemoteConnectError, RemoteConnectPhase, error_class_for_code,
};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure, RpcFailureCode, RpcTypedFailure,
};
use std::future::{Future, poll_fn};
use std::task::Poll;
use tokio::sync::oneshot;
use workspace_runtime::live_control::{LiveCapacity, MAX_LIVE_JOBS};

#[test]
fn live_connect_forwards_its_resource_directory() {
    let source = include_str!("../src/live_jobs.rs");
    let connect = source
        .split("async fn connect(")
        .nth(1)
        .unwrap()
        .split("pub fn clone_failure(")
        .next()
        .unwrap();
    let compact = connect.split_whitespace().collect::<String>();
    assert!(compact.contains("resource_dir:connection.resource_dir,"));
    assert!(compact.contains("connect_headless_staged(&transport.config,connection.intent)"));
}

const TIMEOUT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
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
fn live_connection_keeps_typed_refusals_through_the_daemon_reply() {
    let failures = [
        (RemoteConnectError::ConsentMissing, "remote_connect_consent_missing", ErrorClass::Refused),
        (
            RemoteConnectError::HostUnreachable { phase: RemoteConnectPhase::Capability },
            "remote_connect_host_unreachable",
            ErrorClass::Transport,
        ),
        (
            RemoteConnectError::AuthenticationRefused { phase: RemoteConnectPhase::Authentication },
            "remote_connect_authentication_refused",
            ErrorClass::Credential,
        ),
        (
            RemoteConnectError::HostKeyChanged { phase: RemoteConnectPhase::Capability },
            "remote_connect_host_key_changed",
            ErrorClass::Credential,
        ),
        (RemoteConnectError::InvalidCatalog, "remote_connect_invalid_catalog", ErrorClass::Refused),
    ];
    assert_eq!(failures.len(), 5);
    for (failure, code, class) in failures {
        let message = failure.to_string();
        let mapped = connection_failure(failure);
        assert_eq!(mapped.code(), code);
        assert_eq!(mapped.class(), class);
        assert_eq!(mapped.to_string(), message);
        let projected = RpcTypedFailure::from_error(&mapped).unwrap();
        assert_eq!(projected.code().unwrap(), code);
        assert_eq!(projected.class().unwrap(), class);
    }
}

#[test]
fn live_connection_preserves_embedded_protocol_code_and_class() {
    let source = Error::RemoteCall {
        code: "remote_unauthorized",
        class: ErrorClass::Refused,
        message: REMOTE_MESSAGE.to_owned(),
    };
    let mapped = connection_failure(RemoteConnectError::Protocol(source));
    assert_eq!(mapped.code(), "remote_unauthorized");
    assert_eq!(mapped.class(), ErrorClass::Refused);
    assert_eq!(mapped.to_string(), REMOTE_MESSAGE);
    let projected = RpcTypedFailure::from_error(&mapped).unwrap();
    assert_eq!(projected.code().unwrap(), mapped.code());
    assert_eq!(projected.class().unwrap(), mapped.class());
}

#[test]
fn live_connection_cleanup_wrapper_keeps_primary_refusal() {
    let failure = RemoteConnectError::CleanupFailed {
        primary: Box::new(RemoteConnectError::ConsentMissing),
        cleanup: Box::new(RemoteConnectError::Timeout {
            phase: RemoteConnectPhase::Shutdown,
            budget: TIMEOUT_BUDGET,
        }),
    };
    let message = failure.to_string();
    let mapped = connection_failure(failure);
    assert_eq!(mapped.code(), "remote_connect_consent_missing");
    assert_eq!(mapped.class(), ErrorClass::Refused);
    assert_eq!(mapped.to_string(), message);
    assert!(RpcTypedFailure::from_error(&mapped).is_ok());
}

async fn assert_failed_setup_holds_capacity_during_cleanup(
    failure: Error,
    cleanup_result: std::result::Result<(), RemoteConnectError>,
) {
    let expected_code = failure.code();
    let expected_class = failure.class();
    let expected_message = failure.to_string();
    let capacity = LiveCapacity::default();
    let reservation = capacity.reserve(MAX_LIVE_JOBS - 1).unwrap();
    let (release, cleanup) = oneshot::channel::<()>();
    let mut settling = Box::pin(finish_failed_connection(
        reservation,
        async {
            cleanup.await.map_err(|_| RemoteConnectError::Cancelled)?;
            cleanup_result
        },
        failure,
    ));
    poll_fn(|context| {
        assert!(settling.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert_eq!(capacity.reserved(), 1);
    assert!(capacity.reserve(MAX_LIVE_JOBS - 1).is_err());
    release.send(()).unwrap();
    let original = settling.await;
    assert_eq!(original.code(), expected_code);
    assert_eq!(original.class(), expected_class);
    assert_eq!(original.to_string(), expected_message);
    assert_eq!(capacity.reserved(), 0);
    assert!(capacity.reserve(MAX_LIVE_JOBS - 1).is_ok());
}

#[tokio::test]
async fn failed_clone_setup_holds_capacity_until_connection_cleanup_finishes() {
    assert_failed_setup_holds_capacity_during_cleanup(
        clone_failure(RemoteCloneFailure::Rpc(Box::new(rpc_failure(
            "remote_clone",
            ErrorClass::Transport,
        )))),
        Ok(()),
    )
    .await;
}

#[tokio::test]
async fn failed_worker_setup_holds_capacity_until_connection_cleanup_finishes() {
    assert_failed_setup_holds_capacity_during_cleanup(
        worker_failure(RemoteWorkerFailure::Rpc(Box::new(rpc_failure(
            "validation",
            ErrorClass::InvalidInput,
        )))),
        Err(RemoteConnectError::Timeout {
            phase: RemoteConnectPhase::Shutdown,
            budget: TIMEOUT_BUDGET,
        }),
    )
    .await;
}

async fn assert_terminal_job_waits_for_connection_cleanup(
    cleanup_result: std::result::Result<(), RemoteConnectError>,
) {
    let succeeded = cleanup_result.is_ok();
    let cleanup = LiveConnectionCleanup::default();
    let (release, pending) = oneshot::channel::<()>();
    let mut closing = Box::pin(cleanup.finish(async {
        pending.await.map_err(|_| RemoteConnectError::Cancelled)?;
        cleanup_result
    }));
    poll_fn(|context| {
        assert!(closing.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(!cleanup.can_retire(true));
    release.send(()).unwrap();
    assert_eq!(closing.await.is_ok(), succeeded);
    assert!(cleanup.can_retire(true));
    assert!(!cleanup.can_retire(false));
}

#[tokio::test]
async fn terminal_clone_cannot_retire_while_connection_cleanup_is_pending() {
    assert_terminal_job_waits_for_connection_cleanup(Ok(())).await;
}

#[tokio::test]
async fn terminal_worker_cannot_retire_while_connection_cleanup_is_pending() {
    assert_terminal_job_waits_for_connection_cleanup(Err(RemoteConnectError::Timeout {
        phase: RemoteConnectPhase::Shutdown,
        budget: TIMEOUT_BUDGET,
    }))
    .await;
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
