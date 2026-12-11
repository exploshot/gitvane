use std::cell::Cell;
use std::future::{Ready, ready};

use gitvane_core::remote_connections::{
    RemoteWorkerFailure, launch_worker_impl, list_worker_profiles_impl,
};
use gitvane_core::remote_workers::RemoteWorkerOrigin;
use shared_errors::{Error, Result};
use shared_types::remote_leases::RemoteLeaseId;
use shared_types::remote_protocol::{
    JsonRpcVersion, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
    RequestId, RpcResponse, RpcSuccess,
};
use shared_types::remote_workers::{WorkerControlResult, WorkerProfileId, WorkerTaskId};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const ENDPOINT: &str = "ngg-remote://host/repository";
const HOST_UNREACHABLE: &str = "fixture host unreachable";
const PROFILE: &str = "codex";
const TASK: &str = "task";
const INPUT: &str = "review repository";
const BLANK_INPUT: &str = "   ";
const MISMATCHED_TASK: &str = "other-task";
const RESULT_MISMATCH: &str = "remote result mismatch";
const LEASE: &str = "0123456789abcdef0123456789abcdef";
const SESSION: &str = "session-01234567";
const INCARNATION: &str = "incarnation-01234567";
const GRANT: &str = "grant-0123456789";

fn origin() -> RemoteWorkerOrigin {
    RemoteWorkerOrigin {
        endpoint: ENDPOINT.to_owned(),
        session_id: SESSION.to_owned(),
        incarnation: INCARNATION.to_owned(),
        grant_id: GRANT.to_owned(),
    }
}

#[tokio::test]
async fn worker_profile_transport_failure_remains_typed() {
    let contacted = Cell::new(0);
    let result = list_worker_profiles_impl(|_operation| {
        contacted.set(contacted.get() + 1);
        ready(Err(Error::RemoteTransport { reason: HOST_UNREACHABLE }))
    })
    .await;
    assert!(matches!(
        result,
        Err(RemoteWorkerFailure::Operation(Error::RemoteTransport { reason: HOST_UNREACHABLE }))
    ));
    assert_eq!(contacted.get(), 1);
}

#[tokio::test]
async fn invalid_worker_input_is_refused_before_host_contact() {
    let contacted = Cell::new(0);
    let host = |_operation: RepositoryOperation| -> Ready<
        Result<(RpcResponse<RepositoryResult>, RemoteWorkerOrigin)>,
    > {
        contacted.set(contacted.get() + 1);
        ready(Err(Error::RemoteTransport { reason: HOST_UNREACHABLE }))
    };
    let invalid =
        launch_worker_impl(PROFILE.to_owned(), TASK.to_owned(), BLANK_INPUT.to_owned(), host).await;
    assert!(matches!(invalid, Err(RemoteWorkerFailure::Operation(Error::Validation { .. }))));
    assert_eq!(contacted.get(), 0);

    let valid =
        launch_worker_impl(PROFILE.to_owned(), TASK.to_owned(), INPUT.to_owned(), |_operation| {
            contacted.set(contacted.get() + 1);
            ready(Err(Error::RemoteTransport { reason: HOST_UNREACHABLE }))
        })
        .await;
    assert!(matches!(
        valid,
        Err(RemoteWorkerFailure::Operation(Error::RemoteTransport { reason: HOST_UNREACHABLE }))
    ));
    assert_eq!(contacted.get(), 1);
}

#[tokio::test]
async fn mismatched_launch_acknowledgement_is_refused() {
    let result =
        launch_worker_impl(PROFILE.to_owned(), TASK.to_owned(), INPUT.to_owned(), |_operation| {
            ready(Ok((
                RpcResponse::Success(RpcSuccess {
                    jsonrpc: JsonRpcVersion::V2,
                    protocol_version: REMOTE_PROTOCOL_VERSION,
                    session_id: RemoteSessionId::try_from(SESSION.to_owned()).unwrap(),
                    incarnation: RemoteIncarnationId::try_from(INCARNATION.to_owned()).unwrap(),
                    id: RequestId::new(1).unwrap(),
                    grant_id: RemoteGrantId::try_from(GRANT.to_owned()).unwrap(),
                    result: RepositoryResult::WorkerControl(WorkerControlResult::Launched {
                        profile_id: WorkerProfileId::try_from(PROFILE.to_owned()).unwrap(),
                        task_id: WorkerTaskId::try_from(MISMATCHED_TASK.to_owned()).unwrap(),
                        lease_id: RemoteLeaseId::try_from(LEASE.to_owned()).unwrap(),
                    }),
                }),
                origin(),
            )))
        })
        .await;
    assert!(matches!(
        result,
        Err(RemoteWorkerFailure::Operation(Error::RemoteTransport { reason: RESULT_MISMATCH }))
    ));
}
