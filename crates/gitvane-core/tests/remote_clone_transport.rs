use std::cell::Cell;
use std::future::{Ready, ready};

use gitvane_core::remote_connections::{
    RemoteCloneFailure, cancel_remote_clone_impl, start_remote_clone_impl,
};
use shared_errors::{Error, RemoteCloneRefusal, Result};
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneStartOutcome,
    CloneTransport, CloneUrl, RemoteCloneRequest,
};
use shared_types::remote_protocol::{
    JsonRpcVersion, REMOTE_PROTOCOL_VERSION, RemoteCloneJobId, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RequestId, RpcResponse, RpcSuccess,
};
use workspace_runtime::clone_operation::{CloneOperation, CloneResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const LOCAL_SOURCE: &str = "/srv/checkouts/source.git";
const NETWORK_SOURCE: &str = "https://fixture.example.test/srv/source.git";
const DESTINATION: &str = "/srv/checkouts/clone";
const HOST_UNREACHABLE: &str = "fixture host unreachable";
const JOB: &str = "clone-job-01234567";
const SESSION: &str = "session-01234567";
const INCARNATION: &str = "incarnation-01234567";
const GRANT: &str = "grant-0123456789";

fn clone_request(source: &str) -> RemoteCloneRequest {
    RemoteCloneRequest::new(
        CloneUrl::try_from(source.to_owned()).unwrap(),
        CloneDestination::try_from(DESTINATION.to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
    .unwrap()
}

fn success(result: CloneResult) -> RpcResponse<RepositoryResult> {
    RpcResponse::Success(RpcSuccess {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from(SESSION.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION.to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT.to_owned()).unwrap(),
        result: RepositoryResult::HostClone(result),
    })
}

#[tokio::test]
async fn remote_clone_start_and_cancel_use_typed_host_operations() {
    let request = clone_request(NETWORK_SOURCE);
    let destination = request.destination().clone();
    let job_id = RemoteCloneJobId::try_from(JOB.to_owned()).unwrap();
    let start = start_remote_clone_impl(request, |operation| {
        assert!(matches!(operation, RepositoryOperation::HostClone(CloneOperation::Start(_))));
        ready(Ok(success(CloneResult::Start(CloneStartOutcome {
            job_id: job_id.clone(),
            destination: destination.clone(),
        }))))
    })
    .await
    .unwrap();
    assert_eq!(start.job_id, job_id);

    let cancelled = cancel_remote_clone_impl(JOB.to_owned(), |operation| {
        assert!(matches!(operation, RepositoryOperation::HostClone(CloneOperation::Cancel(_))));
        ready(Ok(success(CloneResult::Cancel(CloneCancelOutcome {
            job_id: job_id.clone(),
            accepted: true,
        }))))
    })
    .await
    .unwrap();
    assert!(cancelled.accepted);
    assert_eq!(cancelled.job_id, job_id);
}

fn unreachable_host(
    contacted: &Cell<usize>,
) -> impl FnOnce(RepositoryOperation) -> Ready<Result<RpcResponse<RepositoryResult>>> + '_ {
    move |_operation| {
        contacted.set(contacted.get() + 1);
        ready(Err(Error::RemoteTransport { reason: HOST_UNREACHABLE }))
    }
}

#[tokio::test]
async fn start_remote_clone_refuses_a_local_source_before_contacting_the_host() {
    let contacted = Cell::new(0);
    let network =
        start_remote_clone_impl(clone_request(NETWORK_SOURCE), unreachable_host(&contacted)).await;
    assert!(matches!(
        network,
        Err(RemoteCloneFailure::Operation(Error::RemoteTransport { reason: HOST_UNREACHABLE }))
    ));
    assert_eq!(contacted.get(), 1);

    let request = clone_request(LOCAL_SOURCE);
    assert_eq!(request.url().transport(), CloneTransport::Local);
    let local = start_remote_clone_impl(request, unreachable_host(&contacted)).await;
    assert!(matches!(
        local,
        Err(RemoteCloneFailure::Operation(Error::RemoteClone {
            reason: RemoteCloneRefusal::UnsupportedTransport
        }))
    ));
    assert_eq!(contacted.get(), 1);
}
