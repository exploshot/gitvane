#![cfg(unix)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use providers_remote::{
    AuthSecret, Cancellation, ReadHandler, RemoteClient, RemoteServer, TransportLimits,
};
use shared_errors::{Error, Result};
use shared_types::AgentWorktreeLease;
use shared_types::remote_leases::{
    LeaseControlOperation, LeaseControlResult, RemoteLeaseId, RemoteLeaseList,
};
use shared_types::remote_protocol::*;
use tokio::net::UnixStream;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::timeout;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;
type Fallible<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(5);
const GRANT: &str = "fixture-grant-one";
const LEASE: &str = "0123456789abcdef0123456789abcdef";
const CLOSED: &str = "remote connection closed";

#[derive(Default)]
struct State {
    executed: AtomicUsize,
    finished: AtomicUsize,
    release: Notify,
}

struct Fixture(Arc<State>);

impl ReadHandler for Fixture {
    type Operation = LeaseControlOperation;
    type Output = LeaseControlResult;

    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        Ok(())
    }
    fn session_closed(&self, _: &RemoteSessionId) {}
    fn resolve_grant(&self, request: &RpcRequest<LeaseControlOperation>) -> Result<RemoteGrantId> {
        Ok(request.grant_id.clone())
    }
    fn matches_result(
        &self,
        operation: &LeaseControlOperation,
        result: &LeaseControlResult,
    ) -> bool {
        result.matches(operation)
    }
    async fn execute(
        &self,
        request: RpcRequest<LeaseControlOperation>,
        _: Cancellation,
    ) -> Result<LeaseControlResult> {
        self.0.executed.fetch_add(1, Ordering::SeqCst);
        self.0.release.notified().await;
        let result = match request.params {
            LeaseControlOperation::List {} => Ok(LeaseControlResult::Listed {
                leases: RemoteLeaseList::try_from(Vec::<AgentWorktreeLease>::new())?,
            }),
            LeaseControlOperation::Break { lease_id } => {
                Ok(LeaseControlResult::BreakRequested { lease_id })
            }
        };
        self.0.finished.fetch_add(1, Ordering::SeqCst);
        result
    }
}

async fn connect(
    state: Arc<State>,
) -> Fallible<(RemoteClient<LeaseControlOperation, LeaseControlResult>, JoinHandle<Result<()>>)> {
    let server = RemoteServer::new(
        Fixture(state),
        AuthSecret::from_bytes([7; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned())?,
        ProtocolText::try_from("fixture".to_owned())?,
        TransportLimits::default(),
    )?;
    let (left, right) = UnixStream::pair()?;
    let serving = tokio::spawn(async move { server.serve_private_stream(left).await });
    let hello = ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("fixture-client-nonce".to_owned())?,
        client_version: ProtocolText::try_from("fixture".to_owned())?,
    };
    let client = RemoteClient::connect_private_stream(
        right,
        &AuthSecret::from_bytes([7; 32]),
        hello,
        TransportLimits::default(),
    )
    .await?;
    Ok((client, serving))
}

async fn executed(state: &State, expected: usize) -> TestResult {
    timeout(WAIT, async {
        while state.executed.load(Ordering::SeqCst) != expected {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    Ok(())
}

async fn interrupted(
    operation: LeaseControlOperation,
) -> Fallible<Result<RpcResponse<LeaseControlResult>>> {
    let state = Arc::new(State::default());
    let (client, serving) = connect(Arc::clone(&state)).await?;
    let is_read = matches!(operation, LeaseControlOperation::List {});
    let client = Arc::new(client);
    let caller = Arc::clone(&client);
    let grant = RemoteGrantId::try_from(GRANT.to_owned())?;
    let request = tokio::spawn(async move { caller.request(grant, operation).await });
    executed(&state, 1).await?;
    client.close().await?;
    let response = timeout(WAIT, request).await??;
    timeout(WAIT, serving).await???;
    assert_eq!(state.finished.load(Ordering::SeqCst), 0);
    state.release.notify_waiters();
    if !is_read {
        executed_finished(&state, 1).await?;
    }
    assert_eq!(state.executed.load(Ordering::SeqCst), 1, "no replay");
    Ok(response)
}

async fn executed_finished(state: &State, expected: usize) -> TestResult {
    timeout(WAIT, async {
        while state.finished.load(Ordering::SeqCst) != expected {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn break_with_a_lost_response_is_outcome_unknown() -> TestResult {
    let lease_id = RemoteLeaseId::try_from(LEASE.to_owned())?;
    let response = interrupted(LeaseControlOperation::Break { lease_id }).await??;
    let RpcResponse::Failure(failure) = response else {
        return Err("an unanswered break must not report success".into());
    };
    assert_eq!(failure.error.code, RpcFailureCode::OutcomeUnknown);
    assert!(failure.error.data.is_none());
    Ok(())
}

#[tokio::test]
async fn list_with_a_lost_response_stays_a_retryable_transport_failure() -> TestResult {
    let response = interrupted(LeaseControlOperation::List {}).await?;
    assert!(
        matches!(&response, Err(Error::RemoteTransport { reason }) if *reason == CLOSED),
        "a read-only list must stay retryable, got {response:?}"
    );
    Ok(())
}
