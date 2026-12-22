use std::cell::Cell;
use std::future::{Ready, ready};

use gitvane_core::remote_connections::{RemoteCloneFailure, start_remote_clone_impl};
use shared_errors::{Error, RemoteCloneRefusal, Result};
use shared_types::remote_clone::{
    CloneCredentialMode, CloneDepthMode, CloneDestination, CloneTransport, CloneUrl,
    RemoteCloneRequest,
};
use shared_types::remote_protocol::RpcResponse;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const LOCAL_SOURCE: &str = "/srv/checkouts/source.git";
const NETWORK_SOURCE: &str = "https://fixture.example.test/srv/source.git";
const DESTINATION: &str = "/srv/checkouts/clone";
const HOST_UNREACHABLE: &str = "fixture host unreachable";

fn clone_request(source: &str) -> RemoteCloneRequest {
    RemoteCloneRequest::new(
        CloneUrl::try_from(source.to_owned()).unwrap(),
        CloneDestination::try_from(DESTINATION.to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
    .unwrap()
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
